//! The picker without a terminal: configuration, matchers, keys, drawing.

use plucky::config::{Action, Config, Key};
use plucky::matcher::{find_all, fuzzy, resolve};
use plucky::pick::{Outcome, Picker, decode_keys};
use plucky::term::{Snapshot, Watcher};

fn config(user: &str) -> Config {
    Config::load(Some(user)).unwrap()
}

/// A session as an integrated shell would produce it.
struct Session(Watcher);

impl Session {
    fn new(rows: usize, cols: usize) -> Session {
        Session(Watcher::new(rows, cols, 10_000))
    }
    fn command(mut self, typed: &str, output: &str) -> Session {
        let output = output.replace('\n', "\r\n");
        self.0.feed(format!("\x1b]133;D;0\x07\x1b]133;A\x07$ \x1b]133;B\x07{typed}\r\n\x1b]133;C\x07{output}").as_bytes());
        self
    }
    fn prompt(mut self) -> Snapshot {
        self.0.feed(b"\x1b]133;D;0\x07\x1b]133;A\x07$ \x1b]133;B\x07");
        self.0.term.snapshot(None)
    }
}

const GIT_STATUS: &str = "On branch master
Your branch is ahead of 'origin/master' by 2 commits.
  (use \"git push\" to publish your local commits)

Changes to be committed:
  (use \"git restore --staged <file>...\" to unstage)
\tnew file:   docs/new guide.md
\trenamed:    old.txt -> lib/new.txt

Changes not staged for commit:
  (use \"git add <file>...\" to update what will be committed)
\tmodified:   .bash_yank_any
\tmodified:   tests/yank_any_test.py

Untracked files:
  (use \"git add <file>...\" to include in what will be committed)
\tMakefile
\tnotes/

";

fn texts(snap: &Snapshot, cfg: &Config, depth: u32) -> Vec<(String, String)> {
    resolve(&find_all(snap, cfg), depth).into_iter().map(|m| (cfg.matchers[m.matcher].name.clone(), m.text)).collect()
}

fn named<'a>(found: &'a [(String, String)], name: &str) -> Vec<&'a str> {
    found.iter().filter(|(n, _)| n == name).map(|(_, t)| t.as_str()).collect()
}

// ---- matchers ---------------------------------------------------------------

#[test]
fn git_status_gives_the_files_it_lists() {
    let snap = Session::new(40, 100).command("git status", GIT_STATUS).prompt();
    let found = texts(&snap, &config(""), 1);
    assert_eq!(
        named(&found, "git-status"),
        ["docs/new guide.md", "old.txt", "lib/new.txt", ".bash_yank_any", "tests/yank_any_test.py", "Makefile", "notes/"]
    );
    assert_eq!(named(&found, "git-branch"), ["master"]);
    // Nothing else on those lines, and no hint text taken for a file.
    assert_eq!(named(&found, "path"), ["origin/master"]);
}

#[test]
fn a_command_matcher_only_looks_at_that_commands_output() {
    let snap = Session::new(40, 100)
        .command("echo hi", "\tmodified:   not-from-git\n")
        .command("git status", "\tmodified:   real.txt\n")
        .command("git  st -sb", "\tmodified:   other.txt\n")
        .prompt();
    let found = texts(&snap, &config(""), 1);
    assert_eq!(named(&found, "git-status"), ["real.txt", "other.txt"]);
}

#[test]
fn plain_ls_gives_every_name() {
    let snap = Session::new(40, 100)
        .command("ls", "Makefile   README   src   target\n")
        .command("ls src", "main.rs  lib\n")
        .command("ls -l", "-rw-r--r--  1 sam  staff  10 Dec 20 10:00 Makefile\n")
        .prompt();
    let found = texts(&snap, &config(""), 1);
    assert_eq!(named(&found, "ls"), ["Makefile", "README", "src", "target", "main.rs", "lib"]);
}

fn paths_in(line: &str) -> Vec<String> {
    let snap = Session::new(40, 200).command("true", &format!("{line}\n")).prompt();
    let cfg = config("");
    let found = texts(&snap, &cfg, 1);
    named(&found, "path").into_iter().map(str::to_string).collect()
}

#[test]
fn file_like_strings() {
    for (line, want) in [
        ("error in src/main.rs:12:5: bad", vec!["src/main.rs"]),
        ("see /usr/local/bin/tool.", vec!["/usr/local/bin/tool"]),
        ("~/dev/dotfiles and ./run.sh and ../up/x", vec!["~/dev/dotfiles", "./run.sh", "../up/x"]),
        ("wrote build/out/, read a/b/c.tar.gz", vec!["build/out/", "a/b/c.tar.gz"]),
        ("edit .bashrc or .config/git/config", vec![".bashrc", ".config/git/config"]),
        ("Cargo.toml README.md notes.txt", vec!["Cargo.toml", "README.md", "notes.txt"]),
        ("(tests/a_test.py) [lib/x.rs] \"q/r.c\" key=val/ue", vec!["tests/a_test.py", "lib/x.rs", "q/r.c", "val/ue"]),
        ("café/naïve.txt 日本/語.md", vec!["café/naïve.txt", "日本/語.md"]),
        ("with-dash_and.dots/file-1.2.3.tgz", vec!["with-dash_and.dots/file-1.2.3.tgz"]),
        ("plain words only, version 1.2.3, 50% done", vec![]),
        ("a sentence. Another one.", vec![]),
    ] {
        assert_eq!(paths_in(line), want, "{line}");
    }
}

#[test]
fn urls_win_over_the_paths_inside_them() {
    let snap = Session::new(40, 200).command("true", "see https://example.com/a/b.html?x=1, or (http://localhost:8080/).\n").prompt();
    let found = texts(&snap, &config(""), 1);
    assert_eq!(named(&found, "url"), ["https://example.com/a/b.html?x=1", "http://localhost:8080/"]);
    assert!(named(&found, "path").is_empty());
}

#[test]
fn a_match_can_span_a_wrapped_line() {
    let long = format!("/very/long/{}/file.txt", "x".repeat(60));
    let snap = Session::new(20, 30).command("true", &format!("at {long} ok\n")).prompt();
    let found = texts(&snap, &config(""), 1);
    assert_eq!(named(&found, "path"), [long.as_str()]);
}

#[test]
fn raising_the_depth_adds_matchers_without_displacing_better_ones() {
    let snap = Session::new(40, 100).command("true", "commit 3f2a9c1d in src/lib.rs took 42 ms\n").prompt();
    let cfg = config("");
    let at = |depth| -> Vec<String> {
        texts(&snap, &cfg, depth).into_iter().filter(|(_, t)| t != "true" && t != "$").map(|(n, t)| format!("{n}={t}")).collect()
    };
    assert_eq!(at(1), ["path=src/lib.rs"]);
    assert_eq!(at(2), ["hash=3f2a9c1d", "path=src/lib.rs"]);
    assert_eq!(at(3), ["hash=3f2a9c1d", "path=src/lib.rs", "number=42"]);
    assert_eq!(at(4), ["word=commit", "hash=3f2a9c1d", "word=in", "path=src/lib.rs", "word=took", "number=42", "word=ms"]);
}

#[test]
fn a_region_between_two_lines() {
    let cfg = config(
        r#"
        defaults = false
        [[matcher]]
        name = "failed"
        command = '^cargo test'
        begin = '^failures:$'
        end = '^test result'
        pattern = '^\s+(\S+)$'
        "#,
    );
    let out = "test a::ok ... ok\n    not_this\nfailures:\n    a::one\n    b::two\n\ntest result: FAILED\n    nor_this\nfailures:\n    c::three\n";
    let snap = Session::new(40, 100).command("cargo test", out).command("echo", "failures:\n    not::cargo\n").prompt();
    let found = texts(&snap, &cfg, 1);
    assert_eq!(named(&found, "failed"), ["a::one", "b::two", "c::three"]);
}

#[test]
fn a_region_with_only_an_end_or_only_a_beginning() {
    let out = "one\ntwo\n---\nthree\nfour\n";
    let snap = Session::new(40, 100).command("x", out).prompt();
    let head = config("defaults = false\n[[matcher]]\nname = \"m\"\ncommand = '^x'\nend = '^---'\npattern = '\\w+'");
    assert_eq!(named(&texts(&snap, &head, 1), "m"), ["one", "two"]);
    let tail = config("defaults = false\n[[matcher]]\nname = \"m\"\ncommand = '^x'\nbegin = '^---'\npattern = '\\w+'");
    assert_eq!(named(&texts(&snap, &tail, 1), "m"), ["three", "four"]);
}

#[test]
fn positions_are_in_characters() {
    let snap = Session::new(40, 100).command("true", "日本語 été src/a.rs\n").prompt();
    let cfg = config("");
    let m = resolve(&find_all(&snap, &cfg), 1).into_iter().find(|m| m.text == "src/a.rs").unwrap();
    assert_eq!((m.start, m.end), (8, 16));
}

#[test]
fn fuzzy_matching() {
    assert!(fuzzy("", "anything"));
    assert!(fuzzy("yat", "tests/yank_any_test.py"));
    assert!(fuzzy("YAT", "Y-A-T") && !fuzzy("YAT", "tests/yank_any_test.py"));
    assert!(!fuzzy("tay", "yat"));
    assert!(fuzzy("é", "CAFÉ"));
}

// ---- configuration ----------------------------------------------------------

#[test]
fn the_built_in_configuration_loads() {
    let cfg = Config::load(None).unwrap();
    assert_eq!(cfg.depth, 1);
    assert!(cfg.matchers.iter().any(|m| m.name == "path"));
    assert_eq!(cfg.action(Key::Ctrl('n')), Some(&Action::Next));
    assert_eq!(cfg.action(Key::Char('n')), Some(&Action::Next), "the single keys are on");
    assert_eq!(cfg.action(Key::Char('j')), Some(&Action::Hint));
}

#[test]
fn the_single_keys_can_be_switched_off_and_give_way_to_the_keymap() {
    let cfg = config("single_keys = false");
    assert_eq!(cfg.action(Key::Char('n')), None);
    assert_eq!(cfg.action(Key::Char('q')), None);
    assert_eq!(cfg.action(Key::Ctrl('n')), Some(&Action::Next));
    let cfg = config("keymap = \"vi\"");
    assert_eq!(cfg.action(Key::Char('j')), Some(&Action::Next), "vi's j, not jump");
    assert_eq!(cfg.action(Key::Char('f')), Some(&Action::Hint));
    assert_eq!(cfg.action(Key::Char('n')), Some(&Action::Next));
    assert_eq!(cfg.key_for(&Action::Hint, true), Some(Key::Char('f')), "a hidden binding is not shown");
}

#[test]
fn the_single_keys_work() {
    let mut p = picker_with(files(), "");
    press(&mut p, &[Key::Char('<'), Key::Char('n'), Key::Char('n'), Key::Char('p')]);
    assert_eq!(current(&p), "src/b.rs");
    press(&mut p, &[Key::Char('>')]);
    assert_eq!(current(&p), "/etc/hosts");
    press(&mut p, &[Key::Char('/'), Key::Char('n'), Key::Char('o')]);
    assert_eq!(p.matches().len(), 1, "while typing a filter they are text");
    assert_eq!(press(&mut p, &[Key::Enter, Key::Char('w')]), Outcome::Copy("docs/notes.md".into()));
    assert_eq!(press(&mut p, &[Key::Char('q')]), Outcome::Continue, "first the filter");
    assert_eq!(press(&mut p, &[Key::Char('q')]), Outcome::Cancel);
}

#[test]
fn a_user_file_changes_only_what_it_names() {
    let cfg = config(
        r#"
        keymap = "vi"
        depth = 2
        [[matcher]]
        name = "path"
        pattern = 'XX\S+'
        depth = 3
        [[matcher]]
        name = "word"
        enabled = false
        [[matcher]]
        name = "ticket"
        pattern = '[A-Z]+-\d+'
        [keys]
        "e" = "insert:$EDITOR {}"
        "j" = "prev"
        "#,
    );
    assert_eq!(cfg.depth, 2);
    let path = cfg.matchers.iter().find(|m| m.name == "path").unwrap();
    assert_eq!((path.depth, path.pattern.as_str()), (3, r"XX\S+"));
    assert!(!cfg.matchers.iter().any(|m| m.name == "word"));
    assert!(cfg.matchers.iter().any(|m| m.name == "ticket"));
    assert!(cfg.matchers.iter().any(|m| m.name == "url"));
    assert_eq!(cfg.action(Key::Char('e')), Some(&Action::Insert("$EDITOR {}".into())));
    assert_eq!(cfg.action(Key::Char('j')), Some(&Action::Prev), "the user's key wins over the keymap's");
    assert_eq!(cfg.action(Key::Char('k')), Some(&Action::Prev));
    assert_eq!(cfg.action(Key::Ctrl('n')), None);
}

#[test]
fn the_advice_git_prints_is_not_offered() {
    let status = "On branch master\nChanges not staged for commit:\n  (use \"git add/rm <file>...\" to update what will be committed)\n\tdeleted:    add/rm\n\nno changes added to commit (use \"git add\" and/or \"git commit -a\")\n";
    let snap = Session::new(24, 100)
        .command("git status", status)
        .command("git status", "nothing to commit (create/copy files and use \"git add\" to track)\n")
        .command("echo", "yes and/or no, see docs/and/or\n")
        .prompt();
    let cfg = config("");
    let found = |depth: u32| -> Vec<String> { resolve(&find_all(&snap, &cfg), depth).into_iter().map(|m| m.text).collect() };
    // Only git's own words go: the same text elsewhere, and a file of that name, stay.
    // A sentence worded differently around them is still known.
    let reworded = Session::new(8, 100).command("git status", "nothing added (try \"git add\" and/or \"git commit --all\")\n").prompt();
    assert!(resolve(&find_all(&reworded, &cfg), 1).is_empty());
    assert_eq!(found(1), ["master", "add/rm", "and/or", "docs/and/or"]);
    let deep = found(5);
    assert!(!deep.iter().any(|t| t == "create/copy"), "not by a deeper matcher either: {deep:?}");
    assert!(deep.iter().any(|t| t == "git add"), "what is beside it is still offered");
    // Overlaps aside, a match that contains ignored text is still found.
    assert!(find_all(&snap, &cfg).iter().any(|m| m.text.starts_with("no changes added to commit")), "and so is the whole line");
}

#[test]
fn a_key_switches_the_ignores_off_and_on() {
    let snap = Session::new(12, 100)
        .command("git status", "\tmodified:   src/a.rs\nno changes added to commit (use \"git add\" and/or \"git commit -a\")\n")
        .prompt();
    let mut p = Picker::new(snap, config(""), 100, 12);
    let texts = |p: &Picker| -> Vec<String> { p.matches().iter().map(|m| m.text.clone()).collect() };
    assert_eq!(texts(&p), ["src/a.rs"]);
    assert!(!p.render().contains("ignores off"));
    press(&mut p, &[Key::Char(' '), Key::Char('x')]);
    assert_eq!(texts(&p), ["src/a.rs", "and/or"]);
    assert!(p.render().contains("ignores off"));
    assert_eq!(p.current().unwrap().text, "src/a.rs", "the place is kept");
    // More depth while they are off is searched without them too.
    press(&mut p, &[Key::Char('4')]);
    assert!(texts(&p).contains(&"and/or".to_string()));
    press(&mut p, &[Key::Char('1'), Key::Char('x')]);
    assert_eq!(texts(&p), ["src/a.rs"]);
    assert_eq!(press(&mut p, &[Key::Enter]), Outcome::Insert("src/a.rs".into()), "and so is the selection");
}

#[test]
fn the_users_ignores_are_added_to_the_built_in_ones() {
    let snap = Session::new(12, 100)
        .command("git status", "no changes added to commit (use \"git add\" and/or \"git commit -a\")\n")
        .command("make", "read/write error in src/io.rs, N/A\n")
        .command("echo", "N/A\n")
        .prompt();
    let found = |cfg: &Config| -> Vec<String> { resolve(&find_all(&snap, cfg), 1).into_iter().map(|m| m.text).collect() };
    assert_eq!(found(&config("")), ["read/write", "src/io.rs", "N/A", "N/A"]);
    let more =
        "[[ignore]]\nname = \"prose\"\npattern = '\\b(?:read/write|and/or)\\b'\n[[ignore]]\nname = \"make-na\"\ncommand = '^make'\npattern = 'N/A'\n";
    assert_eq!(found(&config(more)), ["src/io.rs", "N/A"], "ours still apply, and one may be for a command only");
    // One of ours can be switched off or changed by name; `defaults = false` drops them all.
    assert!(found(&config("[[ignore]]\nname = \"git-advice\"\nenabled = false")).contains(&"and/or".to_string()));
    assert!(found(&config("[[ignore]]\nname = \"git-advice\"\npattern = 'nothing'")).contains(&"and/or".to_string()));
    assert!(config("defaults = false\n[[matcher]]\nname = \"w\"\npattern = '\\S+'").ignores.is_empty());
}

#[test]
fn a_user_matcher_of_a_built_in_name_changes_only_the_fields_it_gives() {
    let cfg = config("[[matcher]]\nname = \"hash\"\ndepth = 1\n[[matcher]]\nname = \"ls\"\ncommand = ''");
    let get = |name: &str| cfg.matchers.iter().find(|m| m.name == name).unwrap();
    let built_in = Config::load(None).unwrap();
    let theirs = built_in.matchers.iter().find(|m| m.name == "hash").unwrap().pattern.as_str().to_string();
    assert_eq!((get("hash").depth, get("hash").pattern.as_str()), (1, theirs.as_str()));
    assert!(get("ls").command.is_none(), "an empty string takes a field away");
}

#[test]
fn mistakes_in_the_user_file_are_reported() {
    for (text, part) in [
        ("keymap = \"wordstar\"", "keymap"),
        ("[[matcher]]\nname = \"x\"\npattern = '('", "matcher x"),
        ("[[matcher]]\nname = \"x\"", "no pattern"),
        ("[[ignore]]\nname = \"x\"\npattern = '('", "ignore x"),
        ("[[ignore]]\nname = \"x\"", "no pattern"),
        ("[keys]\n\"C-xx\" = \"next\"", "not a key"),
        ("[keys]\n\"x\" = \"explode\"", "not an action"),
        ("colour = true", "colour"),
    ] {
        let err = Config::load(Some(text)).err().unwrap_or_else(|| panic!("{text} was accepted"));
        assert!(err.contains(part), "{text}: {err}");
    }
}

#[test]
fn key_names_round_trip() {
    for name in ["C-n", "M-w", "RET", "TAB", "SPC", "ESC", "DEL", "up", "pgdn", "x", "+", "M-<"] {
        assert_eq!(Key::parse(name).unwrap().name(), name);
    }
}

// ---- keys from the terminal ---------------------------------------------------

#[test]
fn key_bytes_are_decoded() {
    let keys = |b: &[u8]| decode_keys(b, false).0;
    assert_eq!(keys(b"a\r\t\x7f"), [Key::Char('a'), Key::Enter, Key::Tab, Key::Backspace]);
    assert_eq!(keys(b"\x0e\x10\x07\x0a"), [Key::Ctrl('n'), Key::Ctrl('p'), Key::Ctrl('g'), Key::Ctrl('j')]);
    assert_eq!(keys(b"\x1bw\x1b<\x1b"), [Key::Alt('w'), Key::Alt('<'), Key::Esc]);
    assert_eq!(keys(b"\x1b[A\x1b[B\x1bOA\x1b[5~\x1b[6~\x1b[H\x1b[F"), [Key::Up, Key::Down, Key::Up, Key::PageUp, Key::PageDown, Key::Home, Key::End]);
    assert_eq!(keys("é日".as_bytes()), [Key::Char('é'), Key::Char('日')]);
    assert_eq!(keys(b"\x1b[1;5Cx"), [Key::Right, Key::Char('x')]);
}

#[test]
fn an_unfinished_key_waits_for_the_rest() {
    assert_eq!(decode_keys(b"a\x1b", true), (vec![Key::Char('a')], 1));
    assert_eq!(decode_keys(b"\x1b[", true), (vec![], 0));
    assert_eq!(decode_keys(b"\xe6\x97", true), (vec![], 0));
    assert_eq!(decode_keys(b"\x1b", false), (vec![Key::Esc], 1));
}

// ---- the picker ---------------------------------------------------------------

fn files() -> Snapshot {
    Session::new(12, 60).command("true", "one src/a.rs\ntwo src/b.rs and docs/notes.md\nthree /etc/hosts\n").prompt()
}

fn picker_with(snap: Snapshot, user: &str) -> Picker {
    let (rows, cols) = (snap.rows, snap.cols);
    Picker::new(snap, config(user), cols, rows)
}

fn press(p: &mut Picker, keys: &[Key]) -> Outcome {
    let mut last = Outcome::Continue;
    for k in keys {
        last = p.key(*k);
    }
    last
}

fn current(p: &Picker) -> &str {
    p.current().map_or("", |m| m.text.as_str())
}

/// What the picker draws, as a terminal would show it.
fn drawn(p: &Picker, rows: usize, cols: usize) -> Vec<String> {
    let mut r = Watcher::new(rows, cols, 0);
    r.feed(p.render().as_bytes());
    r.term.screen_text()
}

const UP: Key = Key::Ctrl('p');
const DOWN: Key = Key::Ctrl('n');
const SELECT: Key = Key::Tab;

#[test]
fn it_starts_on_the_last_match_and_moves_both_ways() {
    let mut p = picker_with(files(), "");
    assert_eq!(current(&p), "/etc/hosts");
    press(&mut p, &[UP]);
    assert_eq!(current(&p), "docs/notes.md");
    press(&mut p, &[UP, UP, UP, UP, UP]);
    assert_eq!(current(&p), "src/a.rs", "it stops at the first");
    press(&mut p, &[DOWN]);
    assert_eq!(current(&p), "src/b.rs");
    press(&mut p, &[Key::Alt('>')]);
    assert_eq!(current(&p), "/etc/hosts");
    press(&mut p, &[DOWN]);
    assert_eq!(current(&p), "/etc/hosts", "and at the last");
    press(&mut p, &[Key::Alt('<')]);
    assert_eq!(current(&p), "src/a.rs");
}

#[test]
fn enter_inserts_the_current_match() {
    let mut p = picker_with(files(), "");
    assert_eq!(press(&mut p, &[UP, UP, Key::Enter]), Outcome::Insert("src/b.rs".into()));
}

#[test]
fn selected_matches_are_inserted_in_the_order_selected() {
    let mut p = picker_with(files(), "");
    // Select a later one first, then the first: selecting moves down.
    assert_eq!(press(&mut p, &[UP, SELECT, Key::Alt('<'), SELECT]), Outcome::Continue);
    assert_eq!(current(&p), "src/b.rs");
    assert_eq!(press(&mut p, &[Key::Enter]), Outcome::Insert("docs/notes.md src/a.rs".into()));
}

#[test]
fn selecting_moves_down_whichever_way_you_were_going() {
    let mut p = picker_with(files(), "");
    press(&mut p, &[UP, UP, UP, SELECT, SELECT]);
    assert_eq!(current(&p), "docs/notes.md");
    assert_eq!(press(&mut p, &[Key::Enter]), Outcome::Insert("src/a.rs src/b.rs".into()));
    // On the last match there is nowhere to go.
    let mut p = picker_with(files(), "");
    press(&mut p, &[SELECT]);
    assert_eq!(current(&p), "/etc/hosts");
}

#[test]
fn where_selecting_moves_can_be_set() {
    let mut p = picker_with(files(), "select_moves = \"up\"");
    press(&mut p, &[Key::Alt('<'), DOWN, DOWN, SELECT, SELECT]);
    assert_eq!(press(&mut p, &[Key::Enter]), Outcome::Insert("docs/notes.md src/b.rs".into()));
    let mut p = picker_with(files(), "select_moves = \"stay\"");
    press(&mut p, &[UP, SELECT]);
    assert_eq!(current(&p), "docs/notes.md");
    press(&mut p, &[SELECT]);
    assert_eq!(press(&mut p, &[Key::Enter]), Outcome::Insert("docs/notes.md".into()), "unselected again: the current one");
    assert!(Config::load(Some("select_moves = \"sideways\"")).is_err());
}

#[test]
fn selecting_can_follow_the_direction_of_travel() {
    let mut p = picker_with(files(), "select_moves = \"follow\"");
    press(&mut p, &[UP, SELECT, SELECT]);
    assert_eq!(press(&mut p, &[Key::Enter]), Outcome::Insert("docs/notes.md src/b.rs".into()));
    let mut p = picker_with(files(), "select_moves = \"follow\"");
    press(&mut p, &[Key::Alt('<'), DOWN, UP, DOWN, SELECT, SELECT]);
    assert_eq!(press(&mut p, &[Key::Enter]), Outcome::Insert("src/b.rs docs/notes.md".into()));
}

#[test]
fn selecting_twice_unselects_and_clear_unselects_all() {
    let mut p = picker_with(files(), "");
    press(&mut p, &[SELECT, DOWN, SELECT]);
    assert_eq!(press(&mut p, &[Key::Enter]), Outcome::Insert("/etc/hosts".into()), "nothing selected: the current one");
    let mut p = picker_with(files(), "");
    press(&mut p, &[Key::Alt('<'), SELECT, SELECT, Key::Ctrl('k')]);
    assert_eq!(press(&mut p, &[Key::Enter]), Outcome::Insert("docs/notes.md".into()));
}

#[test]
fn what_is_inserted_is_quoted_for_the_shell() {
    let snap = Session::new(12, 80).command("git status", "\tmodified:   my file's.txt\n\tmodified:   ~/x y\n\tmodified:   plain.txt\n").prompt();
    let mut p = picker_with(snap.clone(), "");
    assert_eq!(press(&mut p, &[UP, UP, SELECT, SELECT, SELECT, Key::Enter]), Outcome::Insert(r#"'my file'\''s.txt' ~/'x y' plain.txt"#.into()));
    let mut p = picker_with(snap, "quote = false");
    assert_eq!(press(&mut p, &[UP, UP, Key::Enter]), Outcome::Insert("my file's.txt".into()));
}

#[test]
fn a_key_can_insert_the_matches_inside_other_text() {
    let mut p = picker_with(files(), "[keys]\n\"e\" = \"insert:$EDITOR {}\"\n\"d\" = \"insert:git diff --\"");
    press(&mut p, &[UP, SELECT, SELECT]);
    assert_eq!(press(&mut p, &[Key::Char('e')]), Outcome::Insert("$EDITOR docs/notes.md /etc/hosts".into()));
    assert_eq!(press(&mut p, &[Key::Char('d')]), Outcome::Insert("git diff -- docs/notes.md /etc/hosts".into()));
}

#[test]
fn copy_is_on_one_line_and_never_quoted() {
    let snap = Session::new(12, 80).command("git status", "\tmodified:   a b\n\tmodified:   c&d\n").prompt();
    let mut p = picker_with(snap, "");
    assert_eq!(press(&mut p, &[Key::Alt('w')]), Outcome::Copy("c&d".into()));
    assert_eq!(press(&mut p, &[Key::Enter]), Outcome::Insert("'c&d'".into()), "inserting quotes for the shell");
    assert_eq!(press(&mut p, &[UP, Key::Alt('w')]), Outcome::Copy("a b".into()));
    assert_eq!(press(&mut p, &[SELECT, SELECT, Key::Alt('w')]), Outcome::Copy("a b c&d".into()));
}

#[test]
fn the_keymaps_have_their_own_keys_for_every_action() {
    for (keymap, keys) in [("emacs", ["M-a", "M-i", "M-p", "M-n", "M-3", "M-o"]), ("vi", ["a", "~", "{", "}", "3", "x"])] {
        let cfg = config(&format!("keymap = \"{keymap}\"\nsingle_keys = false"));
        let got: Vec<&Action> = keys.iter().map(|k| cfg.action(Key::parse(k).unwrap()).unwrap()).collect();
        assert_eq!(got, [&Action::SelectAll, &Action::Invert, &Action::PrevCommand, &Action::NextCommand, &Action::Depth(3), &Action::Ignores]);
    }
}

#[test]
fn cancel_leaves() {
    for key in [Key::Ctrl('g'), Key::Esc, Key::Ctrl('c')] {
        assert_eq!(press(&mut picker_with(files(), ""), &[key]), Outcome::Cancel);
    }
    assert_eq!(press(&mut picker_with(files(), "keymap = \"vi\""), &[Key::Char('q')]), Outcome::Cancel);
}

#[test]
fn unbound_keys_do_nothing() {
    let mut p = picker_with(files(), "");
    assert_eq!(press(&mut p, &[Key::Char('z'), Key::Unknown, Key::Left]), Outcome::Continue);
    assert_eq!(current(&p), "/etc/hosts");
}

#[test]
fn the_vi_keys() {
    let mut p = picker_with(files(), "keymap = \"vi\"");
    press(&mut p, &[Key::Char('g'), Key::Char('j')]);
    assert_eq!(current(&p), "src/b.rs");
    press(&mut p, &[Key::Char('G'), Key::Char('k')]);
    assert_eq!(current(&p), "docs/notes.md");
    assert_eq!(press(&mut p, &[Key::Char(' '), Key::Enter]), Outcome::Insert("docs/notes.md".into()));
}

#[test]
fn nothing_to_pick_is_not_an_error() {
    let snap = Session::new(12, 60).command("true", "nothing here\n").prompt();
    let mut p = picker_with(snap, "");
    assert!(drawn(&p, 12, 60)[11].contains("no matches"));
    assert_eq!(press(&mut p, &[UP, DOWN, SELECT, Key::Ctrl('j')]), Outcome::Continue);
    assert_eq!(press(&mut p, &[Key::Enter]), Outcome::Cancel);
}

#[test]
fn the_depth_keys_show_more_and_less() {
    let mut p = picker_with(files(), "");
    assert_eq!(p.matches().len(), 4);
    press(&mut p, &[UP, Key::Char('+'), Key::Char('+'), Key::Char('+')]);
    assert!(p.matches().len() > 8);
    assert_eq!(current(&p), "docs/notes.md", "the current match is kept");
    assert!(p.matches().iter().any(|m| m.text == "three"));
    press(&mut p, &[Key::Char('+'), Key::Char('+'), Key::Char('+')]);
    assert!(drawn(&p, 12, 60)[11].contains("depth 5/5"));
    for _ in 0..8 {
        press(&mut p, &[Key::Char('-')]);
    }
    assert_eq!(p.matches().len(), 4);
    assert!(drawn(&p, 12, 60)[11].contains("depth 1/5"));
}

#[test]
fn filtering_narrows_as_you_type() {
    let mut p = Picker::new(files(), config(""), 100, 12);
    press(&mut p, &[Key::Ctrl('s'), Key::Char('s'), Key::Char('r')]);
    let left: Vec<&str> = p.matches().iter().map(|m| m.text.as_str()).collect();
    assert_eq!(left, ["src/a.rs", "src/b.rs"]);
    assert!(drawn(&p, 12, 100)[11].contains("filter: sr"));
    // Movement and selection still work; other characters go to the filter.
    press(&mut p, &[UP, SELECT, Key::Char('b')]);
    assert_eq!(p.matches().len(), 1);
    press(&mut p, &[Key::Backspace]);
    assert_eq!(p.matches().len(), 2);
    // Enter ends the typing and keeps the filter; then it inserts.
    assert!(drawn(&p, 12, 100)[11].contains("RET keep filter"), "{:?}", drawn(&p, 12, 100)[11]);
    assert_eq!(press(&mut p, &[Key::Enter]), Outcome::Continue);
    assert_eq!(p.matches().len(), 2);
    assert!(drawn(&p, 12, 100)[11].contains("filter: sr") && drawn(&p, 12, 100)[11].contains("q drop filter"), "{:?}", drawn(&p, 12, 100)[11]);
    press(&mut p, &[Key::Char('n'), Key::Char('p')]);
    assert_eq!(p.matches().len(), 2, "keys are commands again");
    // The filter key goes back to typing it.
    press(&mut p, &[Key::Char('/'), Key::Char('b')]);
    assert_eq!(p.matches().len(), 1);
    press(&mut p, &[Key::Backspace]);
    assert_eq!(press(&mut p, &[Key::Enter, Key::Enter]), Outcome::Insert("src/a.rs".into()));
}

#[test]
fn the_first_cancel_only_drops_the_filter() {
    let mut p = picker_with(files(), "");
    press(&mut p, &[Key::Ctrl('s'), Key::Char('h'), Key::Char('o')]);
    assert_eq!(p.matches().len(), 1);
    assert_eq!(press(&mut p, &[Key::Ctrl('g')]), Outcome::Continue);
    assert_eq!(p.matches().len(), 4);
    assert_eq!(current(&p), "/etc/hosts");
    assert_eq!(press(&mut p, &[Key::Ctrl('g')]), Outcome::Cancel);
}

#[test]
fn a_selection_survives_being_filtered_out() {
    let mut p = picker_with(files(), "");
    press(&mut p, &[SELECT, Key::Ctrl('s'), Key::Char('a'), Key::Char('.'), SELECT]);
    assert_eq!(press(&mut p, &[Key::Enter, Key::Enter]), Outcome::Insert("/etc/hosts src/a.rs".into()));
}

#[test]
fn jump_labels() {
    let mut p = picker_with(files(), "");
    press(&mut p, &[Key::Ctrl('j')]);
    let screen = drawn(&p, 12, 60);
    // Nearest the prompt first: a, s, d, f.
    assert_eq!(screen[1], "one frc/a.rs");
    assert_eq!(screen[2], "two drc/b.rs and socs/notes.md");
    assert_eq!(screen[3], "three aetc/hosts");
    press(&mut p, &[Key::Char('d')]);
    assert_eq!(current(&p), "src/b.rs");
    assert_eq!(drawn(&p, 12, 60)[2], "two src/b.rs and docs/notes.md", "the labels are gone");
    // A key that is no label just leaves the labels.
    press(&mut p, &[Key::Ctrl('j'), Key::Char('z')]);
    assert_eq!(current(&p), "src/b.rs");
    assert_eq!(press(&mut p, &[Key::Enter]), Outcome::Insert("src/b.rs".into()));
}

#[test]
fn two_letter_labels_when_there_are_many_matches() {
    let words: String = (0..40).map(|i| format!("d/f{i} ")).collect();
    let snap = Session::new(12, 60).command("true", &format!("{words}\n")).prompt();
    let mut p = picker_with(snap, "hint_chars = \"abc\"");
    press(&mut p, &[Key::Ctrl('j')]);
    // Nine labels for the nine nearest; "aa" is the last match.
    press(&mut p, &[Key::Char('a')]);
    assert_eq!(current(&p), "d/f39", "one letter is not enough yet");
    press(&mut p, &[Key::Char('c')]);
    assert_eq!(current(&p), "d/f37");
}

#[test]
fn commit_ids_are_picked_from_git_output_first() {
    let log = "f330a26 Support bash 4.1 in src/a.rs\n4e28cb1 Add 1234567 borders\n";
    let snap = Session::new(12, 80).command("git log --oneline", log).command("echo f330a26", "f330a26\n").prompt();
    let p = picker_with(snap.clone(), "");
    let found: Vec<&str> = p.matches().iter().map(|m| m.text.as_str()).collect();
    assert_eq!(found, ["f330a26", "src/a.rs", "4e28cb1", "1234567"], "depth 1: only in the output of git");
    let mut p = picker_with(snap, "");
    press(&mut p, &[Key::Char('+')]);
    assert_eq!(p.matches().iter().filter(|m| m.text == "f330a26").count(), 3, "depth 2: anywhere");
}

#[test]
fn select_all_takes_what_is_shown_and_invert_swaps() {
    let mut p = picker_with(files(), "");
    // Keep a filter, select all it shows, drop it: two of four selected.
    press(&mut p, &[Key::Char('/'), Key::Char('s'), Key::Char('r'), Key::Enter, Key::Char('a'), Key::Char('q')]);
    assert_eq!(p.matches().len(), 4);
    assert_eq!(press(&mut p, &[Key::Enter]), Outcome::Insert("src/a.rs src/b.rs".into()));
    // Invert: the other two; one already selected keeps its place.
    press(&mut p, &[Key::Char('i')]);
    assert_eq!(press(&mut p, &[Key::Enter]), Outcome::Insert("docs/notes.md /etc/hosts".into()));
    press(&mut p, &[Key::Char('a'), Key::Char('a')]);
    assert_eq!(press(&mut p, &[Key::Enter]), Outcome::Insert("docs/notes.md /etc/hosts src/a.rs src/b.rs".into()));
    press(&mut p, &[Key::Char('i')]);
    assert_eq!(press(&mut p, &[Key::Enter]), Outcome::Insert("src/b.rs".into()), "nothing selected: the current one");
}

#[test]
fn moving_by_command() {
    let snap = Session::new(24, 80)
        .command("ls one", "1/a 1/b\n")
        .command("true", "nothing\n")
        .command("ls two", "2/a 2/b 2/c\n")
        .command("ls three", "3/a 3/b\n")
        .prompt();
    let mut p = picker_with(snap, "");
    assert_eq!(current(&p), "3/b");
    press(&mut p, &[Key::Char('[')]);
    assert_eq!(current(&p), "2/c", "the last match of the command before");
    press(&mut p, &[Key::Char('p'), Key::Char('[')]);
    assert_eq!(current(&p), "1/b", "a command with no matches is passed over");
    press(&mut p, &[Key::Char('[')]);
    assert_eq!(current(&p), "1/b", "there is none before");
    press(&mut p, &[Key::Char(']')]);
    assert_eq!(current(&p), "2/a", "the first match of the command after");
    press(&mut p, &[Key::Char(']'), Key::Char(']')]);
    assert_eq!(current(&p), "3/a");
}

#[test]
fn a_digit_goes_to_that_depth() {
    let mut p = picker_with(files(), "");
    press(&mut p, &[Key::Char('4')]);
    assert!(drawn(&p, 12, 60)[11].contains("depth 4/5"));
    press(&mut p, &[Key::Char('9')]);
    assert!(drawn(&p, 12, 60)[11].contains("depth 5/5"), "no deeper than there is");
    press(&mut p, &[Key::Char('1')]);
    assert_eq!(p.matches().len(), 4);
    let cfg = config("[keys]\n\"d\" = \"depth:2\"");
    assert_eq!(cfg.action(Key::Char('d')), Some(&Action::Depth(2)));
    assert!(Config::load(Some("[keys]\n\"d\" = \"depth:0\"")).is_err());
}

// ---- drawing ----------------------------------------------------------------

#[test]
fn the_text_is_drawn_where_it_was() {
    let snap = files();
    let p = picker_with(snap, "");
    let screen = drawn(&p, 12, 60);
    assert_eq!(&screen[..5], ["$ true", "one src/a.rs", "two src/b.rs and docs/notes.md", "three /etc/hosts", "$"]);
    assert_eq!(screen[11], " 4/4 path │ depth 1/5   TAB select  ? keys  q cancel");
    assert_eq!(&screen[5..11], ["", "", "", "", "", ""], "nothing else is drawn");
}

#[test]
fn the_help_key_shows_and_hides_the_keys() {
    let mut p = picker_with(files(), "");
    press(&mut p, &[Key::Char('?')]);
    let screen = drawn(&p, 12, 60);
    assert_eq!(&screen[..5], ["$ true", "one src/a.rs", "two src/b.rs and docs/notes.md", "three /etc/hosts", "$"]);
    assert_eq!(screen[7], " 4/4 path │ depth 1/5");
    assert_eq!(
        &screen[8..],
        [
            " p/n move  TAB select  RET insert  w copy  / filter  j jump",
            " +/- more/less  b/f page  </> first/last  [/] command",
            " 1-5 depth  a select all  i invert  u unselect all",
            " x show ignored  ? hide this  q cancel",
        ]
    );
    press(&mut p, &[Key::Char('?')]);
    let screen = drawn(&p, 12, 60);
    assert!(screen[11].starts_with(" 4/4 path │ ") && screen[11].ends_with("? keys  q cancel"), "{:?}", screen[11]);
    assert_eq!(&screen[7..11], ["", "", "", ""], "the rows of the list are cleared");
    press(&mut p, &[Key::Char('h')]);
    assert_eq!(drawn(&p, 12, 60)[11], " x show ignored  ? hide this  q cancel", "h is the help key too");
}

#[test]
fn the_keys_can_be_shown_from_the_start() {
    let p = picker_with(files(), "help = true");
    assert!(drawn(&p, 12, 60)[11].contains("q cancel"));
}

#[test]
fn a_narrow_window_wraps_the_keys_and_keeps_a_row_of_text() {
    let mut p = Picker::new(files(), config(""), 30, 12);
    press(&mut p, &[Key::Char('?')]);
    let screen = drawn(&p, 12, 30);
    let status = screen.iter().position(|r| r.contains("│ depth ")).unwrap();
    assert_eq!(screen[status + 1], " p/n move  TAB select");
    assert_eq!(screen[11], " q cancel");
    let mut p = Picker::new(files(), config(""), 30, 4);
    press(&mut p, &[Key::Char('?')]);
    let screen = drawn(&p, 4, 30);
    assert!(screen[1].contains("│ depth "), "{screen:?}");
    assert_eq!(&screen[2..], [" p/n move  TAB select", " RET insert  w copy  / filter"]);
}

#[test]
fn a_full_screen_does_not_move() {
    let mut s = Session::new(8, 40);
    for i in 0..20 {
        s = s.command(&format!("echo {i}"), &format!("out/{i}\n"));
    }
    // The real screen has these seven rows above the prompt; the status
    // line takes the prompt's row.
    let mut p = picker_with(s.prompt(), "");
    let screen = drawn(&p, 8, 40);
    assert_eq!(&screen[..7], ["out/16", "$ echo 17", "out/17", "$ echo 18", "out/18", "$ echo 19", "out/19"]);
    assert!(screen[7].contains("│ depth "));
    // The list of keys does move it: the last output stays in sight.
    press(&mut p, &[Key::Char('?')]);
    let screen = drawn(&p, 8, 40);
    let status = screen.iter().position(|r| r.contains("│ depth ")).unwrap();
    assert!(status < 7);
    assert_eq!(screen[status - 1], "out/19");
    press(&mut p, &[Key::Char('?')]);
    assert_eq!(drawn(&p, 8, 40)[6], "out/19");
}

#[test]
fn moving_to_a_match_off_screen_scrolls_to_it() {
    let mut s = Session::new(8, 40);
    for i in 0..20 {
        s = s.command(&format!("echo {i}"), &format!("out/{i}\n"));
    }
    let mut p = picker_with(s.prompt(), "");
    press(&mut p, &[UP, UP, UP, UP]);
    assert_eq!(current(&p), "out/15");
    let screen = drawn(&p, 8, 40);
    assert_eq!(screen[0], "out/15");
    press(&mut p, &[Key::Alt('v')]);
    assert_eq!(drawn(&p, 8, 40)[0], "$ echo 12");
    assert_eq!(current(&p), "out/14", "the current match comes onto the page");
    press(&mut p, &[Key::Alt('<')]);
    assert_eq!(drawn(&p, 8, 40)[0], "out/0");
    press(&mut p, &[Key::Ctrl('v'), Key::Ctrl('v'), Key::Ctrl('v'), Key::Ctrl('v'), Key::Ctrl('v'), Key::Ctrl('v'), Key::Ctrl('v'), Key::Ctrl('v')]);
    assert_eq!(drawn(&p, 8, 40)[6], "out/19", "it does not scroll past where it started");
}

#[test]
fn matches_are_marked_and_the_rest_is_dim() {
    let mut p = picker_with(files(), "");
    press(&mut p, &[UP, SELECT, UP, UP]);
    let raw = p.render();
    assert!(raw.contains("\x1b[0;2mone \x1b[0;4msrc/a.rs"), "a match, underlined: {raw:?}");
    assert!(
        raw.contains("\x1b[0;2mtwo \x1b[0;7msrc/b.rs\x1b[0;2m and \x1b[0;4;32mdocs/notes.md"),
        "the current one reversed, a selected one green: {raw:?}"
    );
    press(&mut p, &[DOWN]);
    assert!(p.render().contains("\x1b[0;30;42mdocs/notes.md"), "current and selected");
    assert!(p.render().contains("1 selected"));
}

#[test]
fn wide_and_wrapped_text_is_drawn_as_the_terminal_drew_it() {
    let text = "日本語のファイル/名前.txt ".repeat(4) + &"x".repeat(70) + " cafe\u{301}/menu.txt";
    let mut rec = Watcher::new(12, 30, 100);
    rec.feed(format!("{text}\r\n$ ").as_bytes());
    let want = rec.term.screen_text();
    let p = picker_with(rec.term.snapshot(None), "");
    let screen = drawn(&p, 12, 30);
    assert_eq!(&screen[..10], &want[..10]);
    assert!(p.matches().iter().any(|m| m.text == "cafe\u{301}/menu.txt"));
    assert_eq!(p.matches().iter().filter(|m| m.text == "日本語のファイル/名前.txt").count(), 4);
}

#[test]
fn it_copes_with_a_tiny_window() {
    let snap = files();
    for (rows, cols) in [(1, 1), (2, 5), (3, 10), (5, 3)] {
        let mut p = Picker::new(snap.clone(), config(""), cols, rows);
        let _ = p.render();
        press(&mut p, &[UP, SELECT, Key::Ctrl('j'), Key::Char('a'), Key::Alt('v'), Key::Ctrl('v'), Key::Char('+')]);
        let _ = p.render();
    }
}
