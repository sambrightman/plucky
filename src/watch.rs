//! `plucky watch`: run a command on a pseudo-terminal, pass every byte
//! through untouched, and keep a model of what the terminal shows.
//!
//! The thread that copies output does nothing else: read, write, hand the
//! buffer to the thread that owns the model. Parsing never delays what the
//! user sees, unless the model falls so far behind that its queue is full.

use crate::term::Watcher;
use std::ffi::CString;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixListener;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicUsize, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::Duration;

const CHUNK: usize = 64 * 1024;
/// Bytes the model may be behind before output waits for it.
const BACKLOG: usize = 16 << 20;
/// Output the model is not woken for until there is this much of it.
const BATCH: usize = 64 * 1024;
/// Output read from the command and not yet taken by the terminal. Small, so
/// that an interrupt takes effect at once: this much is still shown after
/// the command has been stopped.
const PENDING: usize = 128 * 1024;

pub struct Options {
    pub cmd: Vec<String>,
    pub login: bool,
    pub socket: Option<PathBuf>,
    pub history: usize,
}

enum Msg {
    Data(Vec<u8>),
    Resize(usize, usize),
    Snapshot(Option<usize>, Sender<String>),
}

/// What the model has still to take in, in order. Output is appended to the
/// last item when that is output too, so the thread copying it only pays for
/// a lock and a copy. The model is left asleep until a batch has built up:
/// in ordinary use it never runs until the picker asks for a snapshot, and
/// in a flood it is woken a few thousand times a second, not for every read.
struct Queue {
    /// Buffers the model has finished with, to fill again.
    spare: Mutex<Vec<Vec<u8>>>,
    items: Mutex<(Vec<Msg>, usize, bool)>,
    ready: Condvar,
    room: Condvar,
}

impl Queue {
    fn push_data(&self, new: &[u8]) {
        let mut q = self.items.lock().unwrap();
        q.1 += new.len();
        if let Some(Msg::Data(old)) = q.0.last_mut() {
            old.extend_from_slice(new);
        } else {
            let mut v = self.spare.lock().unwrap().pop().unwrap_or_else(|| Vec::with_capacity(BATCH * 2));
            v.extend_from_slice(new);
            q.0.push(Msg::Data(v));
        }
        if q.1 >= BATCH {
            self.wake(&mut q);
        }
        // The model is far behind: wait for it, so that memory is bounded.
        while q.1 > BACKLOG {
            q = self.room.wait(q).unwrap();
        }
    }

    fn push(&self, msg: Msg) {
        let mut q = self.items.lock().unwrap();
        q.0.push(msg);
        self.wake(&mut q);
    }

    fn wake(&self, q: &mut (Vec<Msg>, usize, bool)) {
        if q.2 {
            q.2 = false;
            self.ready.notify_one();
        }
    }

    fn take(&self) -> Vec<Msg> {
        let mut q = self.items.lock().unwrap();
        while q.0.is_empty() {
            q.2 = true;
            q = self.ready.wait(q).unwrap();
        }
        q.1 = 0;
        self.room.notify_all();
        std::mem::take(&mut q.0)
    }
}

static SIGNAL_PIPE: AtomicI32 = AtomicI32::new(-1);
static EXIT_STATUS: AtomicI32 = AtomicI32::new(-1);
static FINISHED: AtomicBool = AtomicBool::new(false);
/// The terminal's input, once it has been moved off descriptor 0.
static INPUT: AtomicI32 = AtomicI32::new(0);
/// Bytes read from the command that the terminal has not taken yet.
static UNWRITTEN: AtomicUsize = AtomicUsize::new(0);
static SAVED_TERMIOS: OnceLock<libc::termios> = OnceLock::new();
static SOCKET_PATH: Mutex<Option<PathBuf>> = Mutex::new(None);

extern "C" fn on_signal(sig: libc::c_int) {
    let fd = SIGNAL_PIPE.load(Ordering::Relaxed);
    let byte = sig as u8;
    unsafe {
        libc::write(fd, &byte as *const u8 as *const libc::c_void, 1);
    }
}

/// Put the terminal back, remove the socket and exit. Only the first caller
/// does it; any other waits to be killed by the exit.
fn finish(status: i32) -> ! {
    if FINISHED.swap(true, Ordering::SeqCst) {
        loop {
            std::thread::sleep(Duration::from_secs(1));
        }
    }
    if let Some(t) = SAVED_TERMIOS.get() {
        unsafe {
            libc::tcsetattr(INPUT.load(Ordering::SeqCst), libc::TCSANOW, t);
        }
    }
    if let Some(p) = SOCKET_PATH.lock().unwrap().take() {
        let _ = std::fs::remove_file(p);
    }
    std::process::exit(status);
}

fn write_all(fd: i32, mut buf: &[u8]) -> bool {
    while !buf.is_empty() {
        let n = unsafe { libc::write(fd, buf.as_ptr() as *const libc::c_void, buf.len()) };
        if n > 0 {
            buf = &buf[n as usize..];
            continue;
        }
        match std::io::Error::last_os_error().raw_os_error() {
            Some(libc::EINTR) => {}
            Some(libc::EAGAIN) => unsafe {
                let mut set: libc::fd_set = std::mem::zeroed();
                libc::FD_SET(fd, &mut set);
                libc::select(fd + 1, std::ptr::null_mut(), &mut set, std::ptr::null_mut(), std::ptr::null_mut());
            },
            _ => return false,
        }
    }
    true
}

fn window_size(fd: i32) -> Option<libc::winsize> {
    let mut ws: libc::winsize = unsafe { std::mem::zeroed() };
    let ok = unsafe { libc::ioctl(fd, libc::TIOCGWINSZ, &mut ws) } == 0;
    (ok && ws.ws_row > 0 && ws.ws_col > 0).then_some(ws)
}

pub fn default_socket() -> PathBuf {
    let dir = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join(format!("plucky-{}", unsafe { libc::getuid() }));
    dir.join(format!("{}.sock", std::process::id()))
}

fn exec(cmd: &[String], login: bool) -> ! {
    let prog = CString::new(cmd[0].as_str()).unwrap();
    let mut args: Vec<CString> = cmd.iter().map(|a| CString::new(a.as_str()).unwrap()).collect();
    if login {
        let name = cmd[0].rsplit('/').next().unwrap_or(&cmd[0]);
        args[0] = CString::new(format!("-{name}")).unwrap();
    }
    let mut ptrs: Vec<*const libc::c_char> = args.iter().map(|a| a.as_ptr()).collect();
    ptrs.push(std::ptr::null());
    unsafe {
        libc::execvp(prog.as_ptr(), ptrs.as_ptr());
        let msg = b"plucky: cannot run the command\n";
        libc::write(2, msg.as_ptr() as *const libc::c_void, msg.len());
        libc::_exit(127);
    }
}

/// Where to write the output. For a terminal, a description of our own that
/// does not block: the flag must not reach the description this process
/// shares with whatever started it. Anything else is written to as it is,
/// and each write waits.
fn output_fd() -> i32 {
    unsafe {
        let name = libc::ttyname(1);
        if !name.is_null() {
            let fd = libc::open(name, libc::O_WRONLY | libc::O_NONBLOCK | libc::O_NOCTTY | libc::O_CLOEXEC);
            if fd >= 0 {
                return fd;
            }
        }
    }
    1
}

/// Move the terminal off descriptors 0 and 1, and return where its input and
/// output now are.
///
/// A terminal emulator that names its tab after the program in the
/// foreground finds that program among those whose input or output is the
/// tab's terminal. That would always be the watcher, and never the shell or
/// editor the user is looking at, which are on the watcher's terminal and not
/// the tab's. With the watcher's own input and output elsewhere, iTerm2 for
/// one falls back to the innermost foreground program, which is the right
/// answer. Standard error stays, for messages.
fn step_aside() -> (i32, i32) {
    let output = output_fd();
    unsafe {
        let null = libc::open(c"/dev/null".as_ptr(), libc::O_RDWR | libc::O_CLOEXEC);
        let mut input = 0;
        if null >= 0 && libc::isatty(0) == 1 {
            let moved = libc::fcntl(0, libc::F_DUPFD_CLOEXEC, 10);
            if moved >= 0 {
                input = moved;
                INPUT.store(moved, Ordering::SeqCst);
                libc::dup2(null, 0);
            }
        }
        // Only if the output has a descriptor of its own already.
        if null >= 0 && output != 1 {
            libc::dup2(null, 1);
        }
        if null > 2 {
            libc::close(null);
        }
        (input, output)
    }
}

/// Copy the command's output to the terminal and to the model, until the
/// command's end of the pseudo-terminal closes. False if the terminal went.
///
/// One loop reads and writes without waiting on either while the other can
/// make progress: the command is read from while the terminal is busy, and
/// the terminal written to while the command is quiet. Taking them in turn,
/// each waiting, costs a tenth of the throughput; a thread for each costs
/// more than that in waking one another.
fn copy(master: i32, tty: i32, queue: &Queue) -> bool {
    unsafe {
        let fl = libc::fcntl(master, libc::F_GETFL);
        libc::fcntl(master, libc::F_SETFL, fl | libc::O_NONBLOCK);
    }
    let mut chunk = vec![0u8; CHUNK];
    let mut pending: Vec<u8> = Vec::with_capacity(PENDING + CHUNK);
    let mut off = 0;
    let mut eof = false;
    loop {
        let mut progressed = false;
        if !eof && pending.len() - off < PENDING {
            let n = unsafe { libc::read(master, chunk.as_mut_ptr() as *mut libc::c_void, CHUNK) };
            if n > 0 {
                let data = &chunk[..n as usize];
                // Queued before it is shown: a snapshot asked for by someone
                // who has seen this output must include it.
                queue.push_data(data);
                pending.extend_from_slice(data);
                progressed = true;
            } else {
                let e = std::io::Error::last_os_error().raw_os_error();
                if n == 0 || (e != Some(libc::EAGAIN) && e != Some(libc::EINTR)) {
                    eof = true;
                }
            }
        }
        if off < pending.len() {
            let n = unsafe { libc::write(tty, pending[off..].as_ptr() as *const libc::c_void, pending.len() - off) };
            if n > 0 {
                off += n as usize;
                progressed = true;
                if off == pending.len() {
                    pending.clear();
                    off = 0;
                }
            } else {
                let e = std::io::Error::last_os_error().raw_os_error();
                if e != Some(libc::EAGAIN) && e != Some(libc::EINTR) {
                    UNWRITTEN.store(0, Ordering::SeqCst);
                    return false;
                }
            }
        }
        UNWRITTEN.store(pending.len() - off, Ordering::Relaxed);
        if eof && off == pending.len() {
            return true;
        }
        if !progressed {
            unsafe {
                let mut r: libc::fd_set = std::mem::zeroed();
                let mut w: libc::fd_set = std::mem::zeroed();
                if !eof && pending.len() - off < PENDING {
                    libc::FD_SET(master, &mut r);
                }
                if off < pending.len() {
                    libc::FD_SET(tty, &mut w);
                }
                libc::select(master.max(tty) + 1, &mut r, &mut w, std::ptr::null_mut(), std::ptr::null_mut());
            }
        }
    }
}

/// Run the command with no watcher. `PLUCKY_OFF` tells a shell profile that
/// starts the watcher not to try again, which would never end.
fn unwatched(opts: &Options) -> ! {
    unsafe { std::env::set_var("PLUCKY_OFF", "1") };
    exec(&opts.cmd, opts.login);
}

pub fn run(mut opts: Options) -> ! {
    if opts.cmd.is_empty() {
        opts.cmd.push(std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".into()));
    }
    // Already being watched: a second watcher would only add cost.
    if std::env::var_os("PLUCKY_SOCK").is_some() {
        exec(&opts.cmd, opts.login);
    }

    let socket = opts.socket.clone().unwrap_or_else(default_socket);
    let listener = {
        if let Some(dir) = socket.parent() {
            use std::os::unix::fs::DirBuilderExt;
            let _ = std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir);
        }
        let _ = std::fs::remove_file(&socket);
        let old = unsafe { libc::umask(0o177) };
        let l = UnixListener::bind(&socket);
        unsafe { libc::umask(old) };
        l
    };
    let listener = match listener {
        Ok(l) => l,
        Err(e) => {
            // Never stand between the user and their shell.
            eprintln!("plucky: cannot listen on {}: {e}; not watching", socket.display());
            unwatched(&opts);
        }
    };
    *SOCKET_PATH.lock().unwrap() = Some(socket.clone());
    unsafe { std::env::set_var("PLUCKY_SOCK", &socket) };

    let tty = unsafe { libc::isatty(0) } == 1;
    let ws = window_size(0).unwrap_or(libc::winsize { ws_row: 24, ws_col: 80, ws_xpixel: 0, ws_ypixel: 0 });
    let mut termios: libc::termios = unsafe { std::mem::zeroed() };
    let have_termios = tty && unsafe { libc::tcgetattr(0, &mut termios) } == 0;

    let mut pipe = [0i32; 2];
    unsafe {
        libc::pipe(pipe.as_mut_ptr());
        libc::fcntl(pipe[0], libc::F_SETFD, libc::FD_CLOEXEC);
        libc::fcntl(pipe[1], libc::F_SETFD, libc::FD_CLOEXEC);
    }
    SIGNAL_PIPE.store(pipe[1], Ordering::SeqCst);
    // Before the command starts: one that ends at once must not have done so
    // before anything is listening for that, or its exit is never seen.
    unsafe {
        for sig in [libc::SIGWINCH, libc::SIGCHLD, libc::SIGTERM, libc::SIGHUP] {
            let mut sa: libc::sigaction = std::mem::zeroed();
            sa.sa_sigaction = on_signal as extern "C" fn(libc::c_int) as usize;
            sa.sa_flags = libc::SA_RESTART;
            libc::sigaction(sig, &sa, std::ptr::null_mut());
        }
    }

    let mut master: libc::c_int = -1;
    let pid = unsafe {
        libc::forkpty(&mut master, std::ptr::null_mut(), if have_termios { &mut termios } else { std::ptr::null_mut() }, &ws as *const _ as *mut _)
    };
    if pid < 0 {
        eprintln!("plucky: cannot create a pseudo-terminal; not watching");
        unsafe { std::env::remove_var("PLUCKY_SOCK") };
        unwatched(&opts);
    }
    if pid == 0 {
        exec(&opts.cmd, opts.login);
    }
    unsafe {
        libc::fcntl(master, libc::F_SETFD, libc::FD_CLOEXEC);
    }
    let (input, output) = step_aside();
    if have_termios {
        let _ = SAVED_TERMIOS.set(termios);
        let mut raw = termios;
        unsafe {
            libc::cfmakeraw(&mut raw);
            libc::tcsetattr(input, libc::TCSANOW, &raw);
        }
    }

    let queue =
        Arc::new(Queue { spare: Mutex::new(Vec::new()), items: Mutex::new((Vec::new(), 0, false)), ready: Condvar::new(), room: Condvar::new() });

    // The model.
    let history = opts.history;
    let q = queue.clone();
    std::thread::spawn(move || model(&q, ws.ws_row as usize, ws.ws_col as usize, history));

    // Requests from the picker.
    let q = queue.clone();
    std::thread::spawn(move || serve(listener, &q));

    // Signals.
    let q = queue.clone();
    std::thread::spawn(move || signals(pipe[0], master, pid, &q));

    // Keyboard to the command.
    std::thread::spawn(move || {
        let mut buf = [0u8; 4096];
        loop {
            let n = unsafe { libc::read(input, buf.as_mut_ptr() as *mut libc::c_void, buf.len()) };
            if n > 0 {
                if !write_all(master, &buf[..n as usize]) {
                    return;
                }
            } else if n == 0 || std::io::Error::last_os_error().raw_os_error() != Some(libc::EINTR) {
                return;
            }
        }
    });

    // The command's output to the terminal.
    if !copy(master, output, &queue) {
        unsafe { libc::kill(pid, libc::SIGHUP) };
    }
    // Nothing more to copy. The signal thread reports the exit status.
    for _ in 0..5000 {
        let status = EXIT_STATUS.load(Ordering::SeqCst);
        if status >= 0 {
            finish(status);
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    finish(1);
}

fn model(queue: &Queue, rows: usize, cols: usize, history: usize) {
    let mut rec = Watcher::new(rows, cols, history);
    loop {
        for msg in queue.take() {
            match msg {
                Msg::Data(mut buf) => {
                    rec.feed(&buf);
                    // Kept to be filled again, unless a flood made it huge.
                    if buf.capacity() <= 1 << 20 {
                        buf.clear();
                        let mut spare = queue.spare.lock().unwrap();
                        if spare.len() < 2 {
                            spare.push(buf);
                        }
                    }
                }
                Msg::Resize(rows, cols) => rec.term.resize(rows, cols),
                Msg::Snapshot(max, reply) => {
                    let snap = rec.term.snapshot(max);
                    let _ = reply.send(serde_json::to_string(&snap).unwrap_or_default());
                }
            }
        }
    }
}

fn serve(listener: UnixListener, queue: &Queue) {
    for stream in listener.incoming() {
        let Ok(mut stream) = stream else { continue };
        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
        let mut line = String::new();
        if BufReader::new(&stream).read_line(&mut line).is_err() {
            continue;
        }
        let mut words = line.split_whitespace();
        if words.next() != Some("snapshot") {
            continue;
        }
        let max = words.next().and_then(|w| w.parse().ok());
        let (reply_tx, reply_rx) = channel();
        queue.push(Msg::Snapshot(max, reply_tx));
        if let Ok(json) = reply_rx.recv() {
            let _ = stream.write_all(json.as_bytes());
        }
    }
}

fn signals(pipe: i32, master: i32, pid: i32, queue: &Queue) {
    loop {
        let mut byte = 0u8;
        let n = unsafe { libc::read(pipe, &mut byte as *mut u8 as *mut libc::c_void, 1) };
        if n != 1 {
            continue;
        }
        match byte as i32 {
            libc::SIGWINCH => {
                if let Some(ws) = window_size(INPUT.load(Ordering::SeqCst)) {
                    unsafe { libc::ioctl(master, libc::TIOCSWINSZ, &ws) };
                    queue.push(Msg::Resize(ws.ws_row as usize, ws.ws_col as usize));
                }
            }
            libc::SIGCHLD => {
                let mut status = 0;
                if unsafe { libc::waitpid(pid, &mut status, libc::WNOHANG) } == pid {
                    let code = if libc::WIFEXITED(status) { libc::WEXITSTATUS(status) } else { 128 + libc::WTERMSIG(status) };
                    EXIT_STATUS.store(code, Ordering::SeqCst);
                    // Let the copying thread read what is left and the terminal
                    // take it, then leave even if something still holds the
                    // pseudo-terminal open or the terminal takes nothing.
                    std::thread::sleep(Duration::from_millis(100));
                    for _ in 0..2000 {
                        if UNWRITTEN.load(Ordering::SeqCst) == 0 {
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(1));
                    }
                    finish(code);
                }
            }
            sig => {
                unsafe { libc::kill(pid, libc::SIGHUP) };
                finish(128 + sig);
            }
        }
    }
}

/// Ask the watcher for its snapshot.
pub fn fetch(socket: &std::path::Path, max_rows: Option<usize>) -> std::io::Result<crate::term::Snapshot> {
    use std::io::Read;
    let mut stream = std::os::unix::net::UnixStream::connect(socket)?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    match max_rows {
        Some(n) => writeln!(stream, "snapshot {n}")?,
        None => writeln!(stream, "snapshot")?,
    }
    let mut json = String::new();
    stream.read_to_string(&mut json)?;
    serde_json::from_str(&json).map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
}
