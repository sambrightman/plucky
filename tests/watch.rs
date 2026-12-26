//! The watcher on a real pseudo-terminal: it must be invisible to the
//! program and to the terminal, and what it keeps must be right.

mod common;
use common::*;
use std::time::{Duration, Instant};

fn sh(script: &str) -> Vec<&str> {
    vec!["sh", "-c", script]
}

fn watched<'a>(cmd: &[&'a str]) -> Vec<&'a str> {
    let mut v = vec![PLUCKY, "watch", "--"];
    v.extend_from_slice(cmd);
    v
}

/// Every byte value, runs of escape sequences, long lines and no final newline.
fn awkward_bytes() -> Vec<u8> {
    let mut data = Vec::new();
    let mut x: u32 = 12345;
    while data.len() < 300_000 {
        x = x.wrapping_mul(1664525).wrapping_add(1013904223);
        match (x >> 24) % 8 {
            0 => data.extend_from_slice(b"\x1b[1;31mred\x1b[0m "),
            1 => data.extend_from_slice("日本語 été 🙂 ".as_bytes()),
            2 => data.push(b'\n'),
            3 => data.extend_from_slice(b"\x1b]133;A\x07\x1b[?1049h\x1b[2J\x1b[?1049l"),
            4 => data.push((x >> 16) as u8),
            _ => data.extend_from_slice(b"plain text goes here "),
        }
    }
    // Bytes the terminal driver itself acts on would make the comparison
    // depend on timing, not on us.
    data.retain(|&b| b != 0x04 && b != 0x11 && b != 0x13);
    data
}

/// When a program writes faster than the terminal reads, the macOS kernel
/// now and then sends the carriage return of a line ending twice (it writes
/// `\r`, finds no room for `\n`, and starts the pair again). That happens
/// with or without the watcher and no terminal shows it, so it is removed
/// before comparing.
fn settle(out: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(out.len());
    for (i, &b) in out.iter().enumerate() {
        if b == b'\r' && out.get(i + 1) == Some(&b'\r') {
            continue;
        }
        v.push(b);
    }
    v
}

#[test]
fn output_passes_through_byte_for_byte() {
    let dir = scratch("bytes");
    let file = dir.join("data");
    std::fs::write(&file, awkward_bytes()).unwrap();
    let cat = format!("cat {}", file.display());

    let mut direct = Pty::spawn(&sh(&cat), &[], 24, 80);
    assert_eq!(direct.finish(), 0);
    let mut through = Pty::spawn(&watched(&sh(&cat)), &[], 24, 80);
    assert_eq!(through.finish(), 0);

    let (direct, through) = (settle(&direct.out), settle(&through.out));
    assert!(direct.len() >= 300_000);
    assert_eq!(direct.len(), through.len());
    assert!(direct == through, "the bytes differ");
}

#[test]
fn a_flood_of_output_arrives_complete_and_in_order() {
    let script = "i=0; while [ $i -lt 20 ]; do seq 1 20000; i=$((i+1)); done";
    let mut direct = Pty::spawn(&sh(script), &[], 24, 80);
    direct.finish();
    let mut through = Pty::spawn(&watched(&sh(script)), &[], 24, 80);
    through.finish();
    let (direct, through) = (settle(&direct.out), settle(&through.out));
    assert_eq!(direct.len(), 20 * 128_894);
    assert!(direct == through);
}

#[test]
fn the_exit_status_is_passed_on() {
    for code in [0, 1, 7, 255] {
        let mut p = Pty::spawn(&watched(&sh(&format!("exit {code}"))), &[], 24, 80);
        assert_eq!(p.finish(), code);
    }
    // Killed by a signal: reported the way a shell would.
    let mut p = Pty::spawn(&watched(&sh("kill -TERM $$")), &[], 24, 80);
    assert_eq!(p.finish(), 128 + 15);
}

#[test]
fn a_command_that_cannot_be_run_fails_cleanly() {
    let mut p = Pty::spawn(&watched(&["/no/such/program"]), &[], 24, 80);
    assert_eq!(p.finish(), 127);
}

#[test]
fn terminal_settings_are_restored() {
    let script = format!("stty -g; {PLUCKY} watch -- true; stty -g; {PLUCKY} watch -- sh -c 'kill -9 $$'; stty -g");
    let mut p = Pty::spawn(&sh(&script), &[], 24, 80);
    assert_eq!(p.finish(), 0);
    let text = p.text();
    // PENDIN (0x20000000 in lflag on macOS) is not a setting but a note the
    // kernel leaves itself when input is waiting as the mode changes.
    let lines: Vec<String> = text.lines().map(str::trim).filter(|l| !l.is_empty()).map(|l| l.replace("lflag=200005cb", "lflag=5cb")).collect();
    assert_eq!(lines.len(), 3, "{text:?}");
    assert_eq!(lines[0], lines[1]);
    assert_eq!(lines[0], lines[2]);
}

#[test]
fn the_program_sees_the_terminal_settings_it_would_have_seen() {
    let mut direct = Pty::spawn(&sh("stty -a"), &[], 24, 80);
    direct.finish();
    let mut through = Pty::spawn(&watched(&sh("stty -a")), &[], 24, 80);
    through.finish();
    assert_eq!(direct.text(), through.text());
}

#[test]
fn the_window_size_is_passed_on_and_follows_changes() {
    let mut p = Pty::spawn(&watched(&sh("stty size; read x; stty size; read x; stty size")), &[], 31, 97);
    p.expect("31 97");
    p.resize(12, 40);
    std::thread::sleep(Duration::from_millis(100));
    p.send("\r");
    p.expect("12 40");
    p.resize(50, 200);
    std::thread::sleep(Duration::from_millis(100));
    p.send("\r");
    p.expect("50 200");
    assert_eq!(p.finish(), 0);
}

#[test]
fn the_program_is_told_when_the_window_changes() {
    let mut p = Pty::spawn(&watched(&sh("trap 'echo changed; exit 0' WINCH; echo set; while :; do sleep 0.05; done")), &[], 24, 80);
    p.expect("set");
    p.resize(30, 90);
    p.expect("changed");
    assert_eq!(p.finish(), 0);
}

#[test]
fn keys_reach_the_program_untouched() {
    // Control characters must arrive as bytes, not act on the watcher.
    let mut p = Pty::spawn(&watched(&sh("stty raw -echo; echo go; dd bs=1 count=9 2>/dev/null | od -An -tx1")), &[], 24, 80);
    p.expect("go");
    p.send_bytes(&[0x03, 0x1a, 0x1c, 0x11, 0x13, 0x00, 0x1b, 0xff, 0x7f]);
    assert_eq!(p.finish(), 0);
    let seen: Vec<String> = p.text().split_whitespace().map(str::to_string).collect();
    assert_eq!(seen.join(" "), "go 03 1a 1c 11 13 00 1b ff 7f");
}

#[test]
fn ctrl_c_interrupts_the_program_not_the_watcher() {
    let mut p = Pty::spawn(&watched(&sh("trap 'echo caught; exit 3' INT; echo go; sleep 30 & wait")), &[], 24, 80);
    p.expect("go");
    // Under load /bin/sh sometimes loses an interrupt that arrives while it
    // is starting the background job, watcher or no watcher: ask again.
    for _ in 0..20 {
        p.send_bytes(&[0x03]);
        let start = Instant::now();
        while !p.text().contains("caught") && start.elapsed() < Duration::from_millis(500) {
            if p.read_some(50).is_none() {
                break;
            }
        }
        if p.text().contains("caught") {
            break;
        }
    }
    p.expect("caught");
    assert_eq!(p.finish(), 3);
}

#[test]
fn it_leaves_when_the_shell_does_even_if_a_job_keeps_the_terminal() {
    let start = Instant::now();
    let mut p = Pty::spawn(&watched(&sh("sleep 20 & echo bye")), &[], 24, 80);
    p.expect("bye");
    assert_eq!(p.finish(), 0);
    assert!(start.elapsed() < Duration::from_secs(5));
}

#[test]
fn the_last_output_is_not_lost_when_the_program_exits_at_once() {
    for _ in 0..30 {
        let mut p = Pty::spawn(&watched(&sh("printf '%05000d' 0; echo the-end")), &[], 24, 80);
        p.finish();
        assert!(p.text().ends_with("the-end\r\n"), "{:?}", &p.text()[p.text().len().saturating_sub(40)..]);
    }
}

#[test]
fn a_watcher_inside_a_watcher_steps_aside() {
    let dir = scratch("nested");
    let sock = dir.join("outer");
    let script = format!("{PLUCKY} watch --socket /nonexistent/inner -- sh -c 'echo sock=$PLUCKY_SOCK'");
    let mut p = Pty::spawn(&[PLUCKY, "watch", "--socket", sock.to_str().unwrap(), "--", "sh", "-c", &script], &[], 24, 80);
    p.expect(&format!("sock={}", sock.display()));
    assert_eq!(p.finish(), 0);
}

#[test]
fn the_shell_still_starts_if_the_socket_cannot_be_made() {
    let mut p = Pty::spawn(
        &[PLUCKY, "watch", "--socket", "/nonexistent/dir/sock", "--", "sh", "-c", "echo ran off=$PLUCKY_OFF sock=$PLUCKY_SOCK.; exit 4"],
        &[],
        24,
        80,
    );
    p.expect("not watching");
    p.expect("ran off=1 sock=.");
    assert_eq!(p.finish(), 4);
}

#[test]
fn the_socket_is_private_and_removed_afterwards() {
    use std::os::unix::fs::PermissionsExt;
    let dir = scratch("socket");
    let sock = dir.join("s");
    let mut p = Pty::spawn(&[PLUCKY, "watch", "--socket", sock.to_str().unwrap(), "--", "sh", "-c", "echo up; read x"], &[], 24, 80);
    p.expect("up");
    let mode = std::fs::metadata(&sock).unwrap().permissions().mode();
    assert_eq!(mode & 0o077, 0, "mode {mode:o}");
    p.send("\r");
    assert_eq!(p.finish(), 0);
    assert!(!sock.exists());
}

#[test]
fn login_shells_are_started_as_login_shells() {
    let mut p =
        Pty::spawn(&[PLUCKY, "watch", "--login", "--", "bash", "--norc", "--noprofile", "-c", "shopt -q login_shell && echo is-login"], &[], 24, 80);
    p.expect("is-login");
    p.finish();
}

// ---- what is watched ---------------------------------------------------------

#[test]
fn a_shell_session_is_watched_command_by_command() {
    let mut s = Shell::start("session", 24, 80);
    let home = s.dir.to_str().unwrap().to_string();
    std::fs::create_dir(s.dir.join("sub dir")).unwrap();
    s.run("echo hello world");
    s.run("printf 'a\\nb\\nc\\n'");
    s.run("false");
    s.run("cd 'sub dir'");
    s.run("pwd");
    s.run("");
    s.run("printf 'no newline'");
    let snap = s.snapshot();
    let got: Vec<(&str, Vec<&str>, Option<i32>, &str)> = snap
        .commands
        .iter()
        .map(|c| (c.text.as_str(), snap.lines[c.output..c.end].iter().map(String::as_str).collect(), c.exit, c.cwd.as_deref().unwrap_or("")))
        .collect();
    let sub = format!("{home}/sub dir");
    assert_eq!(
        got,
        [
            ("echo hello world", vec!["hello world"], Some(0), home.as_str()),
            ("printf 'a\\nb\\nc\\n'", vec!["a", "b", "c"], Some(0), home.as_str()),
            ("false", vec![], Some(1), home.as_str()),
            ("cd 'sub dir'", vec![], Some(0), home.as_str()),
            ("pwd", vec![sub.as_str()], Some(0), sub.as_str()),
            // The prompt follows unfinished output on the same line.
            ("printf 'no newline'", vec!["no newlineready$"], Some(0), sub.as_str()),
        ]
    );
    assert!(!snap.alt);
    assert_eq!(snap.lines[snap.cursor_line], "no newlineready$");
}

#[test]
fn long_output_is_all_there() {
    let mut s = Shell::start("long", 24, 80);
    s.run("seq 1 30000");
    let snap = s.snapshot();
    let c = snap.commands.last().unwrap();
    assert_eq!(c.text, "seq 1 30000");
    let out = &snap.lines[c.output..c.end];
    if let Some(i) = (0..out.len().min(30000)).find(|&i| out[i] != (i + 1).to_string()) {
        panic!("line {} of {}: {:?}", i + 1, out.len(), &out[i.saturating_sub(2)..(i + 3).min(out.len())]);
    }
    assert_eq!(out.len(), 30000, "{:?}", &out[out.len().saturating_sub(3)..]);
}

#[test]
fn a_command_line_longer_than_the_window_is_one_line() {
    let mut s = Shell::start("wrap", 24, 40);
    let words: Vec<String> = (0..30).map(|i| format!("word{i}")).collect();
    let cmd = format!("echo {}", words.join(" "));
    s.run(&cmd);
    let snap = s.snapshot();
    let c = snap.commands.last().unwrap();
    assert_eq!(c.text, cmd);
    assert_eq!(&snap.lines[c.output..c.end], [words.join(" ")]);
    assert_eq!(snap.lines[c.prompt], format!("ready$ {cmd}"));
}

#[test]
fn a_full_screen_program_does_not_disturb_the_history() {
    let mut s = Shell::start("alt", 24, 80);
    s.run("echo before");
    s.run("printf '\\033[?1049h\\033[2J\\033[HFULL SCREEN\\n~\\n~\\n'; sleep 0.1; printf '\\033[?1049l'");
    s.run("echo after");
    let snap = s.snapshot();
    assert!(!snap.lines.iter().any(|l| l.contains("FULL SCREEN") && !l.contains("printf")));
    let texts: Vec<&str> = snap.commands.iter().map(|c| c.text.as_str()).collect();
    assert_eq!(texts.len(), 3);
    assert_eq!(texts[0], "echo before");
    assert_eq!(texts[2], "echo after");
    let c = &snap.commands[2];
    assert_eq!(&snap.lines[c.output..c.end], ["after"]);
}

#[test]
fn the_history_follows_a_change_of_window_size() {
    let mut s = Shell::start("resize", 24, 80);
    let long: String = (0..150).map(|i| char::from(b'a' + (i % 26) as u8)).collect();
    s.run(&format!("echo {long}"));
    s.pty.resize(10, 30);
    std::thread::sleep(Duration::from_millis(200));
    s.run("echo narrow");
    s.pty.resize(40, 120);
    std::thread::sleep(Duration::from_millis(200));
    s.run("echo wide");
    let snap = s.snapshot();
    assert_eq!((snap.rows, snap.cols), (40, 120));
    let by_text = |t: &str| snap.commands.iter().find(|c| c.text == t).unwrap_or_else(|| panic!("no {t}: {snap:#?}"));
    let c = by_text(&format!("echo {long}"));
    assert_eq!(&snap.lines[c.output..c.end], [long.as_str()]);
    let c = by_text("echo narrow");
    assert_eq!(&snap.lines[c.output..c.end], ["narrow"]);
    let c = by_text("echo wide");
    assert_eq!(&snap.lines[c.output..c.end], ["wide"]);
}

#[test]
fn the_integration_keeps_an_existing_prompt_command_and_status() {
    let mut s = Shell::start_with("prompt", 24, 80, &[("PROMPT_COMMAND", "last=$?; seen=yes")]);
    s.run("(exit 42)");
    s.run("echo status=$last seen=$seen again=$?");
    let snap = s.snapshot();
    let c = snap.commands.last().unwrap();
    assert_eq!(&snap.lines[c.output..c.end], ["status=42 seen=yes again=42"]);
    let prev = &snap.commands[snap.commands.len() - 2];
    assert_eq!(prev.exit, Some(42));
}

#[test]
fn loading_the_integration_twice_changes_nothing() {
    let mut s = Shell::start("twice", 24, 80);
    s.run(&format!("eval \"$({PLUCKY} init bash)\""));
    s.run("echo \"$PROMPT_COMMAND\" | grep -o '133;A' | wc -l");
    let snap = s.snapshot();
    let c = snap.commands.last().unwrap();
    assert_eq!(snap.lines[c.output].trim(), "1");
}

#[test]
fn a_child_shell_inherits_working_marks() {
    let mut s = Shell::start("child", 24, 80);
    s.run("export PROMPT_COMMAND PS1 PS0");
    s.run("bash --norc --noprofile -i");
    s.run("echo from-child");
    let snap = s.snapshot();
    let c = snap.commands.last().unwrap();
    assert_eq!(c.text, "echo from-child");
    assert_eq!(&snap.lines[c.output..c.end], ["from-child"]);
    assert!(!snap.lines.iter().any(|l| l.contains("command not found")));
}

#[test]
fn dump_prints_the_history() {
    let mut s = Shell::start("dump", 24, 80);
    s.run("echo one");
    s.run(&format!("{PLUCKY} dump"));
    let text = s.pty.text();
    assert!(text.contains("--- command: \"echo one\""), "{text}");
    assert!(text.contains("exit: 0"), "{text}");
}

#[test]
fn output_that_is_not_to_a_terminal_goes_where_it_was_sent() {
    let script = format!("{PLUCKY} watch -- sh -c 'printf \"one\\ntwo\\n\"; exit 5' | sed 's/^/piped:/'; echo status=${{PIPESTATUS[0]}}");
    let mut p = Pty::spawn(&["bash", "--norc", "--noprofile", "-c", &script], &[], 24, 80);
    p.finish();
    assert!(p.text().contains("piped:one\r\r\npiped:two\r\r\nstatus=5") || p.text().contains("piped:one\r\npiped:two\r\nstatus=5"), "{:?}", p.text());
}

#[test]
fn the_terminal_is_not_left_non_blocking() {
    // The watcher writes without blocking, through a description of its
    // own: the one it shares with the shell that started it must not change.
    let flag = "perl -e 'use Fcntl; print((fcntl(STDOUT, F_GETFL, 0) & O_NONBLOCK) ? \"non-blocking\" : \"blocking\", \"\\n\")'";
    let script = format!("{flag}; {PLUCKY} watch -- {flag}; {PLUCKY} watch -- sh -c 'kill -9 $$'; {flag}");
    let mut p = Pty::spawn(&sh(&script), &[], 24, 80);
    p.finish();
    assert_eq!(p.text().matches("blocking").count(), 3, "{:?}", p.text());
    assert!(!p.text().contains("non-blocking"), "{:?}", p.text());
}

#[test]
fn a_slow_terminal_still_gets_everything_after_the_program_has_gone() {
    // More than the watcher holds back and more than a pseudo-terminal
    // does, to a reader that only starts when the program has exited.
    let mut p = Pty::spawn(&watched(&sh("head -c 100000 /dev/zero | tr '\\0' x; echo the-end")), &[], 24, 80);
    std::thread::sleep(Duration::from_millis(600));
    p.finish();
    let text = p.text();
    assert_eq!(text.matches('x').count(), 100000);
    assert!(text.ends_with("the-end\r\n"), "{:?}", &text[text.len().saturating_sub(40)..]);
}

#[test]
fn the_watcher_does_not_hold_the_terminal_on_its_standard_input_or_output() {
    // So that a terminal emulator naming its tab after the foreground program
    // does not take the watcher for it: see `step_aside`.
    // The watcher moves them just after it starts the command: give it a moment.
    let look = "sleep 0.3; if [ -e /proc/$PPID/fd/0 ]; then readlink /proc/$PPID/fd/0 /proc/$PPID/fd/1; else lsof -a -p $PPID -d 0,1 -Fn | grep '^n'; fi; echo done";
    let mut p = Pty::spawn(&watched(&sh(look)), &[], 24, 80);
    p.expect("done");
    p.finish();
    assert_eq!(p.text().matches("/dev/null").count(), 2, "{:?}", p.text());
}
