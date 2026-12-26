//! A pseudo-terminal to run programs on, playing the part of the terminal.
#![allow(dead_code)]

use std::ffi::CString;
use std::time::{Duration, Instant};

pub const PLUCKY: &str = env!("CARGO_BIN_EXE_plucky");

pub struct Pty {
    pub master: i32,
    pub pid: i32,
    pub out: Vec<u8>,
    /// Everything ever read, which `clear` does not touch.
    pub log: Vec<u8>,
    status: Option<i32>,
}

impl Pty {
    /// Run `cmd` on a new pseudo-terminal with a small, fixed environment.
    pub fn spawn(cmd: &[&str], env: &[(&str, &str)], rows: u16, cols: u16) -> Pty {
        let mut argv: Vec<CString> = vec![CString::new("/usr/bin/env").unwrap(), CString::new("-i").unwrap()];
        let path = std::env::var("PATH").unwrap_or_default();
        let tmp = std::env::temp_dir();
        let mut vars = vec![("PATH", path.as_str()), ("TERM", "xterm-256color"), ("TMPDIR", tmp.to_str().unwrap())];
        vars.extend_from_slice(env);
        for (k, v) in vars {
            argv.push(CString::new(format!("{k}={v}")).unwrap());
        }
        for a in cmd {
            argv.push(CString::new(*a).unwrap());
        }
        let mut ptrs: Vec<*const libc::c_char> = argv.iter().map(|a| a.as_ptr()).collect();
        ptrs.push(std::ptr::null());
        let ws = libc::winsize { ws_row: rows, ws_col: cols, ws_xpixel: 0, ws_ypixel: 0 };
        let mut master = -1;
        let pid = unsafe { libc::forkpty(&mut master, std::ptr::null_mut(), std::ptr::null_mut(), &ws as *const _ as *mut _) };
        assert!(pid >= 0, "forkpty failed");
        if pid == 0 {
            unsafe {
                libc::execv(ptrs[0], ptrs.as_ptr());
                libc::_exit(127);
            }
        }
        unsafe {
            let flags = libc::fcntl(master, libc::F_GETFL);
            libc::fcntl(master, libc::F_SETFL, flags | libc::O_NONBLOCK);
        }
        Pty { master, pid, out: Vec::new(), log: Vec::new(), status: None }
    }

    pub fn send(&self, s: &str) {
        self.send_bytes(s.as_bytes());
    }

    pub fn send_bytes(&self, mut b: &[u8]) {
        while !b.is_empty() {
            let n = unsafe { libc::write(self.master, b.as_ptr() as *const libc::c_void, b.len()) };
            if n > 0 {
                b = &b[n as usize..];
            } else {
                std::thread::sleep(Duration::from_millis(1));
            }
        }
    }

    /// Wait up to `ms` for output. False at end of output or on timeout.
    fn wait_readable(&self, ms: u64) -> bool {
        unsafe {
            let mut set: libc::fd_set = std::mem::zeroed();
            libc::FD_SET(self.master, &mut set);
            let mut tv = libc::timeval { tv_sec: (ms / 1000) as _, tv_usec: ((ms % 1000) * 1000) as _ };
            libc::select(self.master + 1, &mut set, std::ptr::null_mut(), std::ptr::null_mut(), &mut tv) > 0
        }
    }

    /// Read what is available. None at the end of output.
    pub fn read_some(&mut self, ms: u64) -> Option<usize> {
        if !self.wait_readable(ms) {
            return Some(0);
        }
        let mut buf = [0u8; 65536];
        let n = unsafe { libc::read(self.master, buf.as_mut_ptr() as *mut libc::c_void, buf.len()) };
        if n > 0 {
            self.out.extend_from_slice(&buf[..n as usize]);
            self.log.extend_from_slice(&buf[..n as usize]);
            return Some(n as usize);
        }
        if n < 0 {
            let e = std::io::Error::last_os_error().raw_os_error();
            if e == Some(libc::EAGAIN) || e == Some(libc::EINTR) {
                return Some(0);
            }
        }
        None
    }

    /// Read until the output contains `pat`; panics after ten seconds.
    pub fn expect(&mut self, pat: &str) {
        let start = Instant::now();
        let mut from = 0;
        loop {
            if let Some(i) = find(&self.out[from..], pat.as_bytes()) {
                let _ = i;
                return;
            }
            from = self.out.len().saturating_sub(pat.len());
            if self.read_some(50).is_none() || start.elapsed() > Duration::from_secs(10) {
                if find(&self.out, pat.as_bytes()).is_some() {
                    return;
                }
                panic!("did not see {pat:?} in {:?}", String::from_utf8_lossy(&self.out));
            }
        }
    }

    /// Forget the output so far, so that `expect` only sees what comes next.
    pub fn clear(&mut self) {
        self.out.clear();
    }

    /// Read to the end of output, then return the exit status.
    pub fn finish(&mut self) -> i32 {
        let start = Instant::now();
        while self.read_some(100).is_some() {
            if self.try_wait().is_some() && !self.wait_readable(50) {
                break;
            }
            assert!(start.elapsed() < Duration::from_secs(60), "the program did not finish");
        }
        loop {
            if let Some(s) = self.try_wait() {
                return s;
            }
            assert!(start.elapsed() < Duration::from_secs(60), "the program did not exit");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    pub fn try_wait(&mut self) -> Option<i32> {
        if self.status.is_none() {
            let mut st = 0;
            if unsafe { libc::waitpid(self.pid, &mut st, libc::WNOHANG) } == self.pid {
                self.status = Some(if libc::WIFEXITED(st) { libc::WEXITSTATUS(st) } else { 128 + libc::WTERMSIG(st) });
            }
        }
        self.status
    }

    pub fn resize(&self, rows: u16, cols: u16) {
        let ws = libc::winsize { ws_row: rows, ws_col: cols, ws_xpixel: 0, ws_ypixel: 0 };
        unsafe { libc::ioctl(self.master, libc::TIOCSWINSZ, &ws) };
    }

    /// What a terminal of this size would be showing now, row by row.
    pub fn screen(&self, rows: u16, cols: u16) -> Vec<String> {
        let n = |v: u16| std::num::NonZeroU16::new(v).unwrap();
        let mut p = vt100::Parser::new(n(rows), n(cols), 0);
        p.process(&self.log);
        p.screen().rows(0, cols).map(|r| r.trim_end().to_string()).collect()
    }

    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.out).into_owned()
    }
}

impl Drop for Pty {
    fn drop(&mut self) {
        if self.try_wait().is_none() {
            unsafe {
                libc::kill(self.pid, libc::SIGHUP);
                libc::kill(self.pid, libc::SIGKILL);
                libc::waitpid(self.pid, std::ptr::null_mut(), 0);
            }
        }
        unsafe { libc::close(self.master) };
    }
}

pub fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() {
        return Some(0);
    }
    hay.windows(needle.len()).position(|w| w == needle)
}

/// A directory of our own under the temporary directory.
pub fn scratch(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("plucky-test-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir.canonicalize().unwrap()
}

/// An interactive bash being watched, with the integration loaded and a
/// prompt that is easy to wait for.
pub struct Shell {
    pub pty: Pty,
    pub socket: std::path::PathBuf,
    pub dir: std::path::PathBuf,
    count: usize,
}

impl Shell {
    pub fn start(name: &str, rows: u16, cols: u16) -> Shell {
        Shell::start_with(name, rows, cols, &[])
    }

    pub fn start_with(name: &str, rows: u16, cols: u16, env: &[(&str, &str)]) -> Shell {
        let dir = scratch(name);
        let socket = dir.join("sock");
        let home = dir.to_str().unwrap().to_string();
        let mut vars = vec![("HOME", home.as_str()), ("PS1", "ready$ "), ("HISTFILE", "/dev/null")];
        vars.extend_from_slice(env);
        let mut pty =
            Pty::spawn(&[PLUCKY, "watch", "--socket", socket.to_str().unwrap(), "--", "bash", "--norc", "--noprofile", "-i"], &vars, rows, cols);
        pty.expect("ready$ ");
        let mut sh = Shell { pty, socket, dir, count: 0 };
        sh.run(&format!("cd {home}; eval \"$({PLUCKY} init bash)\""));
        sh
    }

    /// Type a command and wait until the prompt after it has been drawn.
    pub fn run(&mut self, cmd: &str) {
        self.pty.clear();
        self.pty.send(&format!("{cmd}\r"));
        // The prompt is printed once as the echo of nothing: wait for the
        // one that follows the command's own echo.
        self.count += 1;
        let start = Instant::now();
        // Only what is new is searched each time round: the output can be
        // megabytes, arriving a kilobyte at a time.
        let mut from = 0;
        loop {
            let out = &self.pty.out;
            if from == 0 {
                from = out.iter().position(|&b| b == b'\n').unwrap_or(0);
            }
            if from > 0 {
                if find(&out[from..], b"ready$ ").is_some() {
                    break;
                }
                from = from.max(out.len().saturating_sub(7));
            }
            assert!(self.pty.read_some(50).is_some(), "the shell exited: {:?}", self.pty.text());
            assert!(start.elapsed() < Duration::from_secs(60), "no prompt after {cmd:?}: {:?}", tail(&self.pty.text()));
        }
        // Let the marks that follow the prompt text arrive too.
        while self.pty.read_some(20) != Some(0) {}
    }

    pub fn snapshot(&self) -> plucky::term::Snapshot {
        plucky::watch::fetch(&self.socket, None).unwrap()
    }
}

/// The end of a long text, for a message.
fn tail(text: &str) -> &str {
    let mut i = text.len().saturating_sub(400);
    while !text.is_char_boundary(i) {
        i += 1;
    }
    &text[i..]
}
