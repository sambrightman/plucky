//! The whole thing: a watched bash, the key binding, the picker on the
//! terminal, and the result on the command line.

mod common;
use common::*;
use std::time::{Duration, Instant};

const STATUS: &str = "On branch master
Changes not staged for commit:
  (use \"git add <file>...\" to update what will be committed)
\tmodified:   .bash_yank_any
\tmodified:   docs/yank any.md
\tmodified:   tests/yank_any_test.py

Untracked files:
\tnotes.txt

";

const OPEN: &str = "\x1b;";

/// A shell in which `git status` prints `STATUS`.
fn shell(name: &str, env: &[(&str, &str)]) -> Shell {
    let mut s = Shell::start_with(name, 24, 80, env);
    std::fs::write(s.dir.join("status.txt"), STATUS).unwrap();
    s.run("git() { cat ~/status.txt; }");
    s.run("git status");
    s
}

/// Type into the shell and wait until the output settles.
fn type_keys(s: &mut Shell, keys: &str) {
    s.pty.send(keys);
    settle(s);
}

fn settle(s: &mut Shell) {
    let start = Instant::now();
    let mut quiet = 0;
    while quiet < 3 && start.elapsed() < Duration::from_secs(5) {
        match s.pty.read_some(40) {
            Some(0) => quiet += 1,
            Some(_) => quiet = 0,
            None => break,
        }
    }
}

fn open(s: &mut Shell) {
    s.pty.clear();
    s.pty.send(OPEN);
    s.pty.expect("depth ");
    settle(s);
}

/// The command line of the last command that ran.
fn last_command(s: &Shell) -> String {
    s.snapshot().commands.last().unwrap().text.clone()
}

#[test]
fn pick_two_files_onto_the_command_line() {
    let mut s = shell("pick", &[]);
    type_keys(&mut s, "wc -l ");
    let before = s.pty.screen(24, 80);
    open(&mut s);
    let during = s.pty.screen(24, 80);

    // The text is where it was; the status line is on the last row.
    let prompt_row = before.iter().rposition(|r| r.starts_with("ready$ wc -l")).unwrap();
    assert_eq!(&during[..prompt_row], &before[..prompt_row]);
    assert!(during[23].starts_with(" 8/8 git-status │ depth 1/5 "), "{:?}", during[23]);
    assert!(during[23].ends_with("  p/n move  TAB select  RET insert  ? keys  q cancel"), "{:?}", during[23]);

    // Up from notes.txt past the test file; select that one and the test file.
    type_keys(&mut s, "\x10\x10\t\t");
    assert!(s.pty.screen(24, 80)[23].contains("2 selected"));
    type_keys(&mut s, "\r");
    let after = s.pty.screen(24, 80);
    assert_eq!(&after[..prompt_row], &before[..prompt_row], "the screen is put back");
    assert_eq!(after[prompt_row], "ready$ wc -l 'docs/yank any.md' tests/yank_any_test.py");

    s.run("");
    assert_eq!(last_command(&s), "wc -l 'docs/yank any.md' tests/yank_any_test.py");
}

#[test]
fn cancelling_leaves_the_command_line_alone() {
    let mut s = shell("cancel", &[]);
    type_keys(&mut s, "echo kept");
    let before = s.pty.screen(24, 80);
    open(&mut s);
    type_keys(&mut s, "\x10\t\x07");
    assert_eq!(s.pty.screen(24, 80), before);
    // Escape on its own cancels too, after the short wait that tells it
    // from the start of an arrow key.
    open(&mut s);
    type_keys(&mut s, "\x1b");
    assert_eq!(s.pty.screen(24, 80), before);
    s.run("");
    assert_eq!(last_command(&s), "echo kept");
}

#[test]
fn the_insertion_goes_where_the_cursor_is() {
    let mut s = shell("point", &[]);
    type_keys(&mut s, "echo [] end\x02\x02\x02\x02\x02");
    open(&mut s);
    type_keys(&mut s, "\r");
    s.run("");
    assert_eq!(last_command(&s), "echo [notes.txt] end");
}

#[test]
fn arrow_keys_filter_and_labels_work_on_a_real_terminal() {
    let mut s = shell("keys", &[]);
    type_keys(&mut s, "echo ");
    open(&mut s);
    // Arrow up twice, then filter for "bash".
    type_keys(&mut s, "\x1b[A\x1bOA\x13bash");
    let screen = s.pty.screen(24, 80);
    assert!(screen[23].contains("1/1 git-status") && screen[23].contains("filter: bash"), "{:?}", screen[23]);
    type_keys(&mut s, "\x07");
    // Labels: "a" is the nearest match, notes.txt; "f" the fourth from the end.
    type_keys(&mut s, "\n");
    assert!(s.pty.screen(24, 80).iter().any(|r| r.contains("modified:   f")), "{:#?}", s.pty.screen(24, 80));
    type_keys(&mut s, "f\r");
    s.run("");
    assert_eq!(last_command(&s), "echo .bash_yank_any");
}

#[test]
fn the_picker_is_never_part_of_the_history() {
    let mut s = shell("unwatched", &[]);
    for _ in 0..3 {
        open(&mut s);
        type_keys(&mut s, "\x07");
    }
    type_keys(&mut s, "echo ");
    open(&mut s);
    type_keys(&mut s, "\r");
    s.run("");
    let snap = s.snapshot();
    assert!(!snap.lines.iter().any(|l| l.contains("│ depth ") || l.contains("RET insert")), "{:#?}", snap.lines);
    assert_eq!(snap.commands.iter().filter(|c| c.text == "git status").count(), 1);
    assert_eq!(last_command(&s), "echo notes.txt");
}

#[test]
fn the_terminal_is_left_as_it_was() {
    let mut s = shell("stty", &[]);
    s.run("stty -g > before");
    open(&mut s);
    type_keys(&mut s, "\x07");
    open(&mut s);
    type_keys(&mut s, "\r");
    type_keys(&mut s, "\x15");
    s.run("stty -g > after");
    let read = |f: &str| std::fs::read_to_string(s.dir.join(f)).unwrap();
    assert!(!read("before").is_empty());
    assert_eq!(read("before"), read("after"));
}

#[test]
fn the_users_configuration_is_used() {
    let dir = scratch("e2e-config");
    let file = dir.join("config.toml");
    std::fs::write(
        &file,
        "keymap = \"vi\"\n[keys]\n\"e\" = \"insert:echo picked {}\"\n[[matcher]]\nname = \"on-word\"\ncommand = '^git'\npattern = '^On (branch)'\n",
    )
    .unwrap();
    let mut s = shell("config", &[("PLUCKY_CONFIG", file.to_str().unwrap())]);
    open(&mut s);
    type_keys(&mut s, "?");
    let keys = s.pty.screen(24, 80).join("\n");
    assert!(keys.contains("k/j move") && keys.contains("e echo picked") && keys.contains("q cancel"), "{keys}");
    type_keys(&mut s, "?/branch");
    assert!(s.pty.screen(24, 80)[23].contains("1/1 on-word"), "{:?}", s.pty.screen(24, 80)[23]);
    type_keys(&mut s, "\x07Gke");
    s.run("");
    assert_eq!(last_command(&s), "echo picked tests/yank_any_test.py");
}

#[test]
fn a_broken_configuration_says_so_and_does_no_harm() {
    let dir = scratch("e2e-broken");
    let file = dir.join("config.toml");
    std::fs::write(&file, "[[matcher]]\nname = \"x\"\npattern = '('\n").unwrap();
    let mut s = shell("broken", &[("PLUCKY_CONFIG", file.to_str().unwrap())]);
    type_keys(&mut s, "echo fine");
    s.pty.clear();
    s.pty.send(OPEN);
    s.pty.expect("matcher x");
    settle(&mut s);
    s.run("");
    assert_eq!(last_command(&s), "echo fine");
}

#[test]
fn the_key_can_be_changed() {
    let mut s = Shell::start_with("key", 24, 80, &[("PLUCKY_KEY", "\\C-x\\C-p")]);
    s.run("echo a/b");
    s.pty.clear();
    s.pty.send("echo \x18\x10");
    s.pty.expect("depth ");
    type_keys(&mut s, "\r");
    s.run("");
    assert_eq!(last_command(&s), "echo a/b");
}

#[test]
fn outside_a_watched_shell_it_explains_itself() {
    let mut p = Pty::spawn(&[PLUCKY, "pick"], &[], 24, 80);
    p.expect("not being watched");
    assert_eq!(p.finish(), 1);
}

#[test]
fn matches_lists_what_would_be_offered() {
    let mut s = shell("list", &[]);
    s.run(&format!("{PLUCKY} matches > listed; {PLUCKY} matches --depth 2 | wc -l > count"));
    let listed = std::fs::read_to_string(s.dir.join("listed")).unwrap();
    assert!(listed.contains("1\tgit-status\tdocs/yank any.md\n"), "{listed}");
    assert!(listed.contains("1\tgit-branch\tmaster\n"), "{listed}");
    let more: usize = std::fs::read_to_string(s.dir.join("count")).unwrap().trim().parse().unwrap();
    assert!(more > listed.lines().count());
}

#[test]
fn it_opens_quickly_on_a_long_history() {
    let mut s = shell("speed", &[]);
    s.run(
        "awk 'BEGIN { for (i = 1; i <= 40000; i++) printf \"src/dir_%d/file_%d.rs:10: warning: something about /usr/lib/thing_%d.so\\n\", i, i, i }'",
    );
    let start = Instant::now();
    s.pty.clear();
    s.pty.send(OPEN);
    s.pty.expect("depth ");
    let took = start.elapsed();
    let lines = s.snapshot().lines.len();
    println!("opened on {lines} lines in {took:?}");
    assert!(lines > 40000);
    assert!(s.pty.screen(24, 80)[23].contains(" path │ depth 1/5"), "{:?}", s.pty.screen(24, 80)[23]);
    type_keys(&mut s, "\x07");
    assert!(took < Duration::from_secs(5), "{took:?}");
}
