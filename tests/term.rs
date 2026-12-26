//! Tests of the terminal model on its own: hand-written cases, and random
//! streams compared against the `vt100` crate as an independent reference.

use plucky::term::{Snapshot, Watcher};

fn rec(rows: usize, cols: usize) -> Watcher {
    Watcher::new(rows, cols, 1000)
}

fn fed(rows: usize, cols: usize, s: &str) -> Watcher {
    let mut r = rec(rows, cols);
    r.feed(s.as_bytes());
    r
}

fn screen(r: &Watcher) -> Vec<String> {
    let mut v = r.term.screen_text();
    while v.last().is_some_and(|s| s.is_empty()) {
        v.pop();
    }
    v
}

fn snap(r: &Watcher) -> Snapshot {
    r.term.snapshot(None)
}

// ---- plain output ---------------------------------------------------------

#[test]
fn lines_and_carriage_returns() {
    let r = fed(5, 20, "one\r\ntwo\r\nthree");
    assert_eq!(screen(&r), ["one", "two", "three"]);
    assert_eq!(r.term.cursor(), (2, 5));
    let r = fed(5, 20, "progress 1\rprogress 2\rdone      \r\n");
    assert_eq!(screen(&r), ["done"]);
}

#[test]
fn bare_linefeed_keeps_the_column() {
    let r = fed(5, 20, "ab\ncd");
    assert_eq!(screen(&r), ["ab", "  cd"]);
}

#[test]
fn backspace_and_tab() {
    let r = fed(5, 20, "abc\x08\x08X\ta\tb");
    assert_eq!(screen(&r), ["aXc     a       b"]);
}

#[test]
fn a_long_line_wraps_and_is_one_logical_line() {
    let r = fed(5, 10, "0123456789abcdefghijKLM\r\nnext");
    assert_eq!(screen(&r), ["0123456789", "abcdefghij", "KLM", "next"]);
    assert!(r.term.row(0).wrapped() && r.term.row(1).wrapped() && !r.term.row(2).wrapped());
    assert_eq!(snap(&r).lines, ["0123456789abcdefghijKLM", "next"]);
}

#[test]
fn a_line_that_exactly_fills_the_row_does_not_wrap() {
    let r = fed(5, 10, "0123456789\r\nnext");
    assert_eq!(screen(&r), ["0123456789", "next"]);
    assert_eq!(snap(&r).lines, ["0123456789", "next"]);
}

#[test]
fn spaces_at_a_wrap_are_kept() {
    let r = fed(5, 10, "aaaa bbbb cccc");
    assert_eq!(snap(&r).lines, ["aaaa bbbb cccc"]);
    let r = fed(5, 10, "aaaaaaaa  bb");
    assert_eq!(snap(&r).lines, ["aaaaaaaa  bb"]);
}

#[test]
fn output_scrolls_into_the_history() {
    let mut r = rec(3, 20);
    for i in 0..10 {
        r.feed(format!("line {i}\r\n").as_bytes());
    }
    assert_eq!(screen(&r), ["line 8", "line 9"]);
    assert_eq!(r.term.history_len(), 8);
    let lines = snap(&r).lines;
    assert_eq!(lines.len(), 11);
    assert_eq!(lines[0], "line 0");
    assert_eq!(lines[9], "line 9");
    assert_eq!(lines[10], "");
}

#[test]
fn the_history_is_limited() {
    let mut r = Watcher::new(3, 20, 5);
    for i in 0..100 {
        r.feed(format!("line {i}\r\n").as_bytes());
    }
    assert_eq!(r.term.history_len(), 5);
    assert_eq!(snap(&r).lines[0], "line 93");
}

#[test]
fn a_snapshot_can_be_limited() {
    let mut r = rec(3, 20);
    for i in 0..100 {
        r.feed(format!("line {i}\r\n").as_bytes());
    }
    let s = r.term.snapshot(Some(4));
    assert_eq!(s.lines, ["line 94", "line 95", "line 96", "line 97", "line 98", "line 99", ""]);
    assert_eq!(s.cursor_line, 6);
}

#[test]
fn a_wrapped_line_stays_joined_across_the_history() {
    let mut r = rec(3, 10);
    r.feed(b"0123456789abcdefghijKLM\r\n1\r\n2\r\n3\r\n");
    assert_eq!(snap(&r).lines[0], "0123456789abcdefghijKLM");
}

// ---- wide and combining characters ----------------------------------------

#[test]
fn wide_characters_take_two_cells() {
    let r = fed(5, 10, "日本語x");
    assert_eq!(screen(&r), ["日本語x"]);
    assert_eq!(r.term.cursor(), (0, 7));
}

#[test]
fn a_wide_character_that_does_not_fit_wraps_whole() {
    let r = fed(5, 5, "abcd日e");
    assert_eq!(screen(&r), ["abcd", "日e"]);
    assert_eq!(snap(&r).lines, ["abcd日e"]);
}

#[test]
fn overwriting_half_a_wide_character_blanks_the_other_half() {
    let r = fed(5, 10, "日本\rx");
    assert_eq!(screen(&r), ["x 本"]);
    let r = fed(5, 10, "日本\r\x1b[Cx");
    assert_eq!(screen(&r), [" x本"]);
}

#[test]
fn combining_marks_stay_with_their_letter() {
    // The decomposed form macOS uses for file names.
    let r = fed(5, 20, "cafe\u{301}.txt");
    assert_eq!(screen(&r), ["cafe\u{301}.txt"]);
    assert_eq!(r.term.cursor(), (0, 8));
    let r = fed(5, 20, "e\u{301}\rx");
    assert_eq!(screen(&r), ["x"]);
}

#[test]
fn invalid_utf8_does_not_break_what_follows() {
    let mut r = rec(5, 20);
    r.feed(b"a\xff\xfeb\xe6\x97c\r\nok");
    assert_eq!(screen(&r)[1], "ok");
}

// ---- cursor movement and erasing ------------------------------------------

#[test]
fn a_cursor_waiting_to_wrap_is_on_the_last_column() {
    // xterm's rules, which readline relies on when a command line wraps.
    let r = fed(5, 5, "abcde");
    assert_eq!(r.term.cursor(), (0, 4));
    let r = fed(5, 5, "abcde\x08X");
    assert_eq!(screen(&r), ["abcXe"]);
    let r = fed(5, 5, "abcde\x1b[2DX");
    assert_eq!(screen(&r), ["abXde"]);
    let r = fed(5, 5, "abcde\rX");
    assert_eq!(screen(&r), ["Xbcde"]);
    // What readline sends to move to the next row after filling one.
    let r = fed(5, 5, "abcde \rfg");
    assert_eq!(screen(&r), ["abcde", "fg"]);
    assert_eq!(snap(&r).lines, ["abcdefg"]);
}

#[test]
fn cursor_addressing() {
    let r = fed(5, 20, "\x1b[3;5Hx\x1b[1;1Hy\x1b[2Bz\x1b[10Gw\x1b[Av\x1b[4du");
    assert_eq!(screen(&r), ["y", "          v", " z  x    w", "           u"]);
}

#[test]
fn a_progress_bar_redrawn_in_place() {
    let mut r = rec(6, 30);
    r.feed(b"start\r\n");
    for i in 0..5 {
        r.feed(format!("file {i}\r\n[{i}/5]\x1b[A\r").as_bytes());
        r.feed(b"\x1b[B\x1b[2K\x1b[A\x1b[B\r");
    }
    r.feed(b"done\r\n");
    assert_eq!(snap(&r).lines, ["start", "file 0", "file 1", "file 2", "file 3", "file 4", "done", ""]);
}

#[test]
fn erase_in_line() {
    let r = fed(5, 10, "0123456789\x1b[5G\x1b[K");
    assert_eq!(screen(&r), ["0123"]);
    let r = fed(5, 10, "0123456789\x1b[5G\x1b[1K");
    assert_eq!(screen(&r), ["     56789"]);
    let r = fed(5, 10, "0123456789\x1b[5G\x1b[2K");
    assert!(screen(&r).is_empty());
}

#[test]
fn erasing_the_end_of_a_wrapped_row_unwraps_it() {
    let r = fed(5, 10, "0123456789ab\x1b[1;5H\x1b[K");
    assert_eq!(snap(&r).lines, ["0123", "ab"]);
}

#[test]
fn erase_in_display() {
    let r = fed(4, 10, "aaa\r\nbbb\r\nccc\x1b[2;2H\x1b[J");
    assert_eq!(screen(&r), ["aaa", "b"]);
    let r = fed(4, 10, "aaa\r\nbbb\r\nccc\x1b[2;2H\x1b[1J");
    assert_eq!(screen(&r), ["", "  b", "ccc"]);
    let r = fed(4, 10, "aaa\r\nbbb\r\nccc\x1b[2J");
    assert!(screen(&r).is_empty());
}

#[test]
fn clearing_the_scrollback() {
    let mut r = rec(3, 20);
    for i in 0..10 {
        r.feed(format!("line {i}\r\n").as_bytes());
    }
    r.feed(b"\x1b[3J");
    assert_eq!(r.term.history_len(), 0);
    assert_eq!(snap(&r).lines, ["line 8", "line 9", ""]);
}

#[test]
fn insert_and_delete_characters() {
    let r = fed(5, 10, "abcdef\x1b[3G\x1b[2@");
    assert_eq!(screen(&r), ["ab  cdef"]);
    let r = fed(5, 10, "abcdef\x1b[3G\x1b[2P");
    assert_eq!(screen(&r), ["abef"]);
    let r = fed(5, 10, "abcdef\x1b[3G\x1b[2X");
    assert_eq!(screen(&r), ["ab  ef"]);
}

#[test]
fn insert_and_delete_lines() {
    let r = fed(4, 10, "a\r\nb\r\nc\r\nd\x1b[2;1H\x1b[L");
    assert_eq!(screen(&r), ["a", "", "b", "c"]);
    let r = fed(4, 10, "a\r\nb\r\nc\r\nd\x1b[2;1H\x1b[M");
    assert_eq!(screen(&r), ["a", "c", "d"]);
}

#[test]
fn repeat_character() {
    let r = fed(5, 10, "ab\x1b[3b");
    assert_eq!(screen(&r), ["abbbb"]);
}

#[test]
fn save_and_restore_cursor() {
    let r = fed(5, 10, "ab\x1b7\r\ncd\x1b8X\x1b[s\x1b[4;4H\x1b[uY");
    assert_eq!(screen(&r), ["abXY", "cd"]);
}

#[test]
fn autowrap_can_be_turned_off() {
    let r = fed(5, 5, "\x1b[?7labcdefgh\x1b[?7h");
    assert_eq!(screen(&r), ["abcdh"]);
}

// ---- scroll regions --------------------------------------------------------

#[test]
fn a_status_line_held_by_a_scroll_region() {
    // What apt and similar do: the last row is fixed, output scrolls above.
    let mut r = rec(5, 20);
    r.feed(b"\x1b7\x1b[1;4r\x1b8\x1b[5;1HProgress: [###]\x1b[1;1H");
    for i in 0..10 {
        r.feed(format!("unpack {i}\r\n").as_bytes());
    }
    assert_eq!(r.term.screen_text()[4], "Progress: [###]");
    assert_eq!(screen(&r)[..3], ["unpack 7", "unpack 8", "unpack 9"]);
    let lines = snap(&r).lines;
    assert_eq!(&lines[..7], ["unpack 0", "unpack 1", "unpack 2", "unpack 3", "unpack 4", "unpack 5", "unpack 6"]);
}

#[test]
fn scrolling_inside_a_region_below_the_top_keeps_no_history() {
    let mut r = rec(5, 20);
    r.feed(b"title\r\n\x1b[2;5r\x1b[2;1H");
    for i in 0..10 {
        r.feed(format!("row {i}\r\n").as_bytes());
    }
    assert_eq!(r.term.history_len(), 0);
    assert_eq!(screen(&r), ["title", "row 7", "row 8", "row 9"]);
}

#[test]
fn reverse_index_scrolls_down_at_the_top() {
    let r = fed(4, 10, "a\r\nb\r\nc\x1b[1;1H\x1bMtop");
    assert_eq!(screen(&r), ["top", "a", "b", "c"]);
}

#[test]
fn scroll_up_and_down() {
    let r = fed(4, 10, "a\r\nb\r\nc\r\nd\x1b[2S");
    assert_eq!(screen(&r), ["c", "d"]);
    assert_eq!(r.term.history_len(), 2);
    let r = fed(4, 10, "a\r\nb\r\nc\r\nd\x1b[2T");
    assert_eq!(screen(&r), ["", "", "a", "b"]);
}

// ---- the alternate screen --------------------------------------------------

#[test]
fn a_full_screen_program_leaves_no_trace() {
    let mut r = rec(5, 20);
    r.feed(b"before\r\n$ vim");
    r.feed(b"\x1b[?1049h\x1b[2J\x1b[Hsome file\r\n~\r\n~\x1b[5;1H-- INSERT --\x1b[3J");
    assert!(r.term.alt());
    r.feed(b"\x1b[?1049l\r\nafter");
    assert!(!r.term.alt());
    assert_eq!(screen(&r), ["before", "$ vim", "after"]);
}

#[test]
fn marks_inside_the_alternate_screen_are_ignored() {
    let mut r = rec(5, 20);
    r.feed(b"\x1b[?1049h\x1b]133;A\x07\x1b]133;C\x07x\x1b[?1049l");
    assert!(snap(&r).commands.is_empty());
}

// ---- shell marks ------------------------------------------------------------

/// What an integrated shell sends around one command.
fn command(r: &mut Watcher, prompt: &str, typed: &str, output: &str, exit: i32) {
    r.feed(format!("\x1b]133;A\x07{prompt}\x1b]133;B\x07{typed}\r\n\x1b]133;C\x07").as_bytes());
    r.feed(output.as_bytes());
    r.feed(format!("\x1b]133;D;{exit}\x07").as_bytes());
}

#[test]
fn a_command_is_watched_with_its_output() {
    let mut r = rec(10, 40);
    r.feed(b"\x1b]7;file://host/home/sam/dev\x07");
    command(&mut r, "$ ", "git status", "On branch master\r\nnothing to commit\r\n", 0);
    command(&mut r, "$ ", "false", "", 1);
    r.feed(b"\x1b]133;A\x07$ \x1b]133;B\x07");
    let s = snap(&r);
    assert_eq!(s.lines, ["$ git status", "On branch master", "nothing to commit", "$ false", "$"]);
    assert_eq!(s.commands.len(), 2);
    let c = &s.commands[0];
    assert_eq!((c.prompt, c.output, c.end), (0, 1, 3));
    assert_eq!(c.text, "git status");
    assert_eq!(c.exit, Some(0));
    assert_eq!(c.cwd.as_deref(), Some("/home/sam/dev"));
    assert!(!c.running);
    let c = &s.commands[1];
    assert_eq!((c.prompt, c.output, c.end, c.exit), (3, 4, 4, Some(1)));
}

#[test]
fn output_without_a_final_newline_is_included() {
    let mut r = rec(10, 40);
    command(&mut r, "$ ", "printf x", "x", 0);
    let s = snap(&r);
    assert_eq!(&s.lines[s.commands[0].output..s.commands[0].end], ["x"]);
}

#[test]
fn a_running_command_extends_to_the_end() {
    let mut r = rec(10, 40);
    r.feed(b"\x1b]133;A\x07$ \x1b]133;B\x07make\r\n\x1b]133;C\x07compiling\r\nlinking");
    let s = snap(&r);
    assert!(s.commands[0].running);
    assert_eq!(&s.lines[s.commands[0].output..s.commands[0].end], ["compiling", "linking"]);
}

#[test]
fn an_empty_prompt_is_not_a_command() {
    let mut r = rec(10, 40);
    for _ in 0..3 {
        r.feed(b"\x1b]133;D;0\x07\x1b]133;A\x07$ \x1b]133;B\x07\r\n");
    }
    command(&mut r, "$ ", "true", "", 0);
    assert_eq!(snap(&r).commands.len(), 1);
}

#[test]
fn a_long_command_line_is_joined() {
    let mut r = rec(10, 20);
    command(&mut r, "$ ", "echo aaaaaaaaaa bbbbbbbbbb cccccccccc", "out\r\n", 0);
    let s = snap(&r);
    assert_eq!(s.commands[0].text, "echo aaaaaaaaaa bbbbbbbbbb cccccccccc");
    assert_eq!(&s.lines[s.commands[0].output..s.commands[0].end], ["out"]);
}

#[test]
fn a_multi_line_command_keeps_its_line_breaks() {
    let mut r = rec(10, 40);
    command(&mut r, "$ ", "for x in 1 2; do\r\n> echo $x\r\n> done", "1\r\n2\r\n", 0);
    assert_eq!(snap(&r).commands[0].text, "for x in 1 2; do\n> echo $x\n> done");
}

#[test]
fn the_directory_is_the_one_the_command_ran_in() {
    let mut r = rec(10, 40);
    r.feed(b"\x1b]7;file://host/a%20b/c%25\x07");
    command(&mut r, "$ ", "cd /tmp", "", 0);
    r.feed(b"\x1b]7;file://host/tmp\x07");
    command(&mut r, "$ ", "ls", "x\r\n", 0);
    let s = snap(&r);
    assert_eq!(s.commands[0].cwd.as_deref(), Some("/a b/c%"));
    assert_eq!(s.commands[1].cwd.as_deref(), Some("/tmp"));
}

#[test]
fn commands_survive_scrolling_into_the_history() {
    let mut r = rec(4, 40);
    for i in 0..20 {
        command(&mut r, "$ ", &format!("echo {i}"), &format!("{i}\r\n"), 0);
    }
    let s = snap(&r);
    assert_eq!(s.commands.len(), 20);
    for (i, c) in s.commands.iter().enumerate() {
        assert_eq!(c.text, format!("echo {i}"));
        assert_eq!(&s.lines[c.output..c.end], [i.to_string()]);
        assert_eq!(s.lines[c.prompt], format!("$ echo {i}"));
    }
}

#[test]
fn commands_are_dropped_with_the_history_that_held_them() {
    let mut r = Watcher::new(4, 40, 10);
    for i in 0..20 {
        command(&mut r, "$ ", &format!("echo {i}"), &format!("{i}\r\n"), 0);
    }
    let s = snap(&r);
    assert!(s.commands.len() < 9, "{}", s.commands.len());
    for c in &s.commands[1..] {
        let n = c.text.strip_prefix("echo ").unwrap();
        assert_eq!(&s.lines[c.output..c.end], [n]);
    }
}

#[test]
fn clearing_the_screen_forgets_the_commands_on_it() {
    let mut r = rec(10, 40);
    command(&mut r, "$ ", "ls", "a\r\n", 0);
    // Ctrl-L: clear, then the prompt is drawn again.
    r.feed(b"\x1b]133;A\x07$ \x1b]133;B\x07\x1b[H\x1b[2J$ \x1b]133;B\x07");
    r.feed(b"pwd\r\n\x1b]133;C\x07/tmp\r\n\x1b]133;D;0\x07");
    let s = snap(&r);
    assert_eq!(s.commands.len(), 1);
    assert_eq!(s.commands[0].text, "pwd");
    assert_eq!(&s.lines[s.commands[0].output..s.commands[0].end], ["/tmp"]);
}

#[test]
fn a_shell_without_end_marks_still_gives_commands() {
    let mut r = rec(10, 40);
    for i in 0..3 {
        r.feed(format!("\x1b]133;A\x07$ \x1b]133;B\x07echo {i}\r\n\x1b]133;C\x07{i}\r\n").as_bytes());
    }
    let s = snap(&r);
    assert_eq!(s.commands.len(), 3);
    assert_eq!(&s.lines[s.commands[0].output..s.commands[0].end], ["0"]);
    assert!(s.commands[2].running);
}

// ---- resizing ----------------------------------------------------------------

#[test]
fn narrowing_rewraps_and_loses_nothing() {
    let mut r = rec(6, 20);
    r.feed(b"0123456789abcdefghij\r\nshort\r\n$ ");
    r.term.resize(6, 8);
    assert_eq!(screen(&r), ["01234567", "89abcdef", "ghij", "short", "$"]);
    assert_eq!(r.term.cursor(), (4, 2));
    assert_eq!(snap(&r).lines, ["0123456789abcdefghij", "short", "$"]);
}

#[test]
fn widening_joins_wrapped_rows() {
    let mut r = rec(6, 8);
    r.feed(b"0123456789abcdefghij\r\nshort\r\n$ ");
    r.term.resize(6, 30);
    assert_eq!(screen(&r), ["0123456789abcdefghij", "short", "$"]);
    assert_eq!(r.term.cursor(), (2, 2));
}

#[test]
fn rows_that_no_longer_fit_go_to_the_history() {
    let mut r = rec(6, 20);
    r.feed(b"a\r\nb\r\nc\r\nd\r\n$ ");
    r.term.resize(2, 20);
    assert_eq!(screen(&r), ["d", "$"]);
    assert_eq!(r.term.history_len(), 3);
    assert_eq!(r.term.cursor(), (1, 2));
    r.term.resize(5, 20);
    assert_eq!(screen(&r), ["d", "$"]);
    r.feed(b"x");
    assert_eq!(snap(&r).lines, ["a", "b", "c", "d", "$ x"]);
}

#[test]
fn commands_keep_their_lines_across_a_resize() {
    let mut r = rec(8, 20);
    command(&mut r, "$ ", "echo long", "0123456789abcdefghijKLMNO\r\n", 0);
    command(&mut r, "$ ", "echo b", "b\r\n", 0);
    for (rows, cols) in [(8, 7), (3, 7), (8, 40), (2, 5), (20, 80)] {
        r.term.resize(rows, cols);
        let s = snap(&r);
        assert_eq!(s.commands.len(), 2, "{rows}x{cols}");
        let c = &s.commands[0];
        assert_eq!(&s.lines[c.output..c.end], ["0123456789abcdefghijKLMNO"], "{rows}x{cols}");
        let c = &s.commands[1];
        assert_eq!(&s.lines[c.output..c.end], ["b"], "{rows}x{cols}");
        assert_eq!(s.lines[c.prompt], "$ echo b", "{rows}x{cols}");
    }
}

#[test]
fn wide_characters_are_not_split_by_a_resize() {
    let mut r = rec(4, 10);
    r.feed("日本語日本語".as_bytes());
    r.term.resize(4, 5);
    assert_eq!(screen(&r), ["日本", "語日", "本語"]);
    assert_eq!(snap(&r).lines, ["日本語日本語"]);
}

#[test]
fn any_sequence_of_resizes_keeps_the_text() {
    let mut rng = Rng(7);
    for _ in 0..300 {
        let mut r = rec(2 + rng.below(20), 2 + rng.below(60));
        let mut want: Vec<String> = Vec::new();
        for _ in 0..rng.below(30) {
            let line: String = (0..rng.below(90)).map(|_| (b'a' + rng.below(26) as u8) as char).collect();
            r.feed(format!("{line}\r\n").as_bytes());
            want.push(line);
        }
        want.push(String::new());
        for _ in 0..6 {
            r.term.resize(1 + rng.below(30), 1 + rng.below(100));
            assert_eq!(snap(&r).lines, want);
        }
        r.feed(b"tail");
        *want.last_mut().unwrap() = "tail".into();
        assert_eq!(snap(&r).lines, want);
    }
}

// ---- the parser across chunk boundaries --------------------------------------

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
    fn pick<'a>(&mut self, items: &[&'a str]) -> &'a str {
        items[self.below(items.len())]
    }
}

const WORDS: &[&str] = &[
    "src/main.rs",
    "hello",
    "a",
    "日本語",
    "été",
    "cafe\u{301}",
    "──────",
    "x y z",
    "🙂",
    "0123456789",
    "The quick brown fox jumps over the lazy dog",
    "/usr/local/bin",
    "--flag=value",
];

/// A stream using only what the reference emulator and this one both claim
/// to implement.
fn random_stream(rng: &mut Rng, ops: usize, rows: usize, cols: usize) -> String {
    // Emulators differ on what is left when an edit cuts a double-width
    // character in half. So a stream has either such characters or edits
    // within a row, not both; `overwriting_half_a_wide_character...` and
    // the tests around it cover the combination.
    let wide = rng.below(2) == 0;
    let narrow: Vec<&str> = WORDS.iter().copied().filter(|w| !w.contains(['日', '🙂'])).collect();
    let mut s = String::new();
    for _ in 0..ops {
        let op = match rng.below(40) {
            29..=35 if wide => 0,
            op => op,
        };
        match op {
            0..=13 => s.push_str(rng.pick(if wide { WORDS } else { &narrow })),
            14..=19 => s.push_str("\r\n"),
            20 => s.push_str(&format!("\x1b[{}G\n", 1 + rng.below(cols))),
            21 => s.push('\r'),
            22 => s.push_str(&format!("\x1b[{}G\x08", 1 + rng.below(cols))),
            23 => s.push_str(&format!("\x1b[{}G\t", 1 + rng.below(cols))),
            // Editing with the cursor waiting past the last column is another
            // point of disagreement, so those operations place the cursor first.
            24 => s.push_str(&format!("\x1b[{};{}H", 1 + rng.below(rows), 1 + rng.below(cols))),
            25 => s.push_str(&format!("\x1b[r\x1b[{};{}H\x1b[{}A", 1 + rng.below(rows), 1 + rng.below(cols), rng.below(4))),
            26 => s.push_str(&format!("\x1b[r\x1b[{};{}H\x1b[{}B", 1 + rng.below(rows), 1 + rng.below(cols), rng.below(4))),
            27 => s.push_str(&format!("\x1b[{}G\x1b[{}C", 1 + rng.below(cols), rng.below(10))),
            28 => s.push_str(&format!("\x1b[{}G\x1b[{}D", 1 + rng.below(cols), rng.below(10))),
            29 => s.push_str(&format!("\x1b[{}G\x1b[{}K", 1 + rng.below(cols), rng.below(3))),
            30 => s.push_str(&format!("\x1b[{}G\x1b[{}J", 1 + rng.below(cols), rng.below(3))),
            // Emulators disagree on whether these return to the first column
            // (xterm and kitty do, as here), and on whether they work outside the
            // scroll region (in xterm they do not): the stream avoids both.
            31 => s.push_str(&format!("\x1b[r\x1b[{};1H\x1b[{}L\r", 1 + rng.below(rows), rng.below(3))),
            32 => s.push_str(&format!("\x1b[r\x1b[{};1H\x1b[{}M\r", 1 + rng.below(rows), rng.below(3))),
            33 => s.push_str(&format!("\x1b[{}G\x1b[{}@", 1 + rng.below(cols), rng.below(5))),
            34 => s.push_str(&format!("\x1b[{}G\x1b[{}P", 1 + rng.below(cols), rng.below(5))),
            35 => s.push_str(&format!("\x1b[{}G\x1b[{}X", 1 + rng.below(cols), rng.below(5))),
            36 => {
                let top = 1 + rng.below(rows - 1);
                let bottom = top + 1 + rng.below(rows - top);
                // The reference homes to the top of the region, xterm to the
                // top of the screen; say where to go.
                s.push_str(&format!("\x1b[{top};{bottom}r\x1b[{};1H", 1 + rng.below(rows)));
            }
            37 => s.push_str(&format!("\x1b[r\x1b[{};1H\x1bM", 1 + rng.below(rows))),
            38 => s.push_str(&format!("\x1b[{}G\x1b[{}d", 1 + rng.below(cols), 1 + rng.below(rows))),
            _ => s.push_str(rng.pick(&["\x1b[1;31m", "\x1b[0m", "\x1b[38;5;208m", "\x1b7", "\x1b8", "\x1b[?25l", "\x1b]0;title\x07"])),
        }
        // A NUL, which terminals ignore, marks the end of each operation.
        s.push('\0');
    }
    s
}

#[test]
fn chunk_boundaries_do_not_matter() {
    let mut rng = Rng(42);
    for _ in 0..300 {
        let (rows, cols) = (2 + rng.below(20), 2 + rng.below(60));
        let stream = random_stream(&mut rng, 300, rows, cols);
        let stream = format!("{stream}\x1b]133;A\x07$ \x1b]133;B\x07ls\r\n\x1b]133;C\x07out\r\n\x1b]133;D;0\x07");
        let whole = fed(rows, cols, &stream);
        let mut pieces = rec(rows, cols);
        let bytes = stream.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            let n = (1 + rng.below(7)).min(bytes.len() - i);
            pieces.feed(&bytes[i..i + n]);
            i += n;
        }
        assert_eq!(snap(&whole), snap(&pieces));
        assert_eq!(whole.term.cursor(), pieces.term.cursor());
    }
}

#[test]
fn a_character_split_between_two_reads_loses_nothing() {
    // vte 0.15.0 on its own drops the `t` here.
    for text in ["été", "日本語x", "a🙂b🙂", "cafe\u{301}s"] {
        let bytes = text.as_bytes();
        for cut in 1..bytes.len() {
            for cut2 in cut..bytes.len() {
                let mut r = rec(3, 20);
                r.feed(&bytes[..cut]);
                r.feed(&bytes[cut..cut2]);
                r.feed(&bytes[cut2..]);
                assert_eq!(screen(&r), [text], "cut at {cut} and {cut2}");
            }
        }
    }
}

#[test]
fn the_fast_path_for_plain_text_changes_nothing() {
    let mut rng = Rng(77);
    for _ in 0..600 {
        let (rows, cols) = (2 + rng.below(20), 2 + rng.below(60));
        let mut stream = random_stream(&mut rng, 300, rows, cols).into_bytes();
        // Things the parser treats specially: cancelled and ignored
        // sequences, strings ended either way, stray and invalid bytes.
        for _ in 0..rng.below(30) {
            let at = rng.below(stream.len() + 1);
            let junk: &[u8] = [
                &b"\x1b[1;2\x18text"[..],
                b"\x1b[<1;2;3zzz",
                b"\x1b]0;title\x1b\\after",
                b"\x1bPdcs\x1b\\after",
                b"\x1b[12\x1b[3mA",
                b"\xff\xfe",
                b"\xe6\x97",
                b"\x7f",
                b"\x1b",
                b"\xc2\x9b31m",
                b"\x1b[?7l",
                b"\x1b[?7h",
                b"\x1b_apc\x07still\x1b\\",
                b"\x00\x1a",
            ][rng.below(14)];
            // Only between characters, so that the stream stays as valid as it was.
            if at == stream.len() || stream[at] < 0x80 {
                stream.splice(at..at, junk.iter().copied());
            }
        }
        let mut fast = rec(rows, cols);
        fast.feed(&stream);
        let mut slow = rec(rows, cols);
        slow.feed_reference(&stream);
        assert_eq!(snap(&fast), snap(&slow), "{:?}", String::from_utf8_lossy(&stream));
        assert_eq!(fast.term.cursor(), slow.term.cursor());
    }
}

#[test]
fn arbitrary_bytes_never_panic() {
    let mut rng = Rng(99);
    for _ in 0..200 {
        let (rows, cols) = (1 + rng.below(10), 1 + rng.below(20));
        let mut r = rec(rows, cols);
        for _ in 0..50 {
            let bytes: Vec<u8> = (0..rng.below(200))
                .map(|_| match rng.below(4) {
                    0 => 0x1b,
                    1 => b"[]?;0123456789ABCDHJKLMPXSTrmhlsu@b78cDEM"[rng.below(41)],
                    _ => rng.next() as u8,
                })
                .collect();
            r.feed(&bytes);
            if rng.below(10) == 0 {
                r.term.resize(1 + rng.below(10), 1 + rng.below(20));
            }
            let _ = r.term.snapshot(None);
        }
    }
}

// ---- against an independent emulator ------------------------------------------

fn reference(rows: usize, cols: usize, scrollback: usize) -> vt100::Parser {
    let n = |v: usize| std::num::NonZeroU16::new(v as u16).unwrap();
    vt100::Parser::new(n(rows), n(cols), scrollback)
}

fn reference_rows(p: &vt100::Parser, cols: usize) -> Vec<String> {
    p.screen().rows(0, cols as u16).map(|r| r.trim_end().to_string()).collect()
}

#[test]
fn agrees_with_the_reference_emulator_on_random_streams() {
    let mut rng = Rng(2024);
    for case in 0..1500 {
        let (rows, cols) = (2 + rng.below(24), 4 + rng.below(100));
        let ops = 1 + rng.below(250);
        let stream = random_stream(&mut rng, ops, rows, cols);
        let mine = fed(rows, cols, &stream);
        let mut theirs = reference(rows, cols, 0);
        theirs.process(stream.as_bytes());
        let a: Vec<String> = mine.term.screen_text().iter().map(|s| s.trim_end().to_string()).collect();
        let b = reference_rows(&theirs, cols);
        let (ty, tx) = theirs.screen().cursor_position();
        if a != b || mine.term.cursor() != (ty as usize, (tx as usize).min(cols - 1)) {
            // Find the shortest prefix that differs, to make the report useful.
            let chars: Vec<char> = stream.chars().collect();
            for n in (1..=chars.len()).filter(|&n| chars[n - 1] == '\0') {
                let prefix: String = chars[..n].iter().collect();
                let m = fed(rows, cols, &prefix);
                let mut t = reference(rows, cols, 0);
                t.process(prefix.as_bytes());
                let a: Vec<String> = m.term.screen_text().iter().map(|s| s.trim_end().to_string()).collect();
                let b = reference_rows(&t, cols);
                let (ty, tx) = t.screen().cursor_position();
                if a != b || m.term.cursor() != (ty as usize, (tx as usize).min(cols - 1)) {
                    let tail: String = chars[n.saturating_sub(110)..n].iter().collect();
                    panic!(
                        "case {case} ({rows}x{cols}) differs after {n} chars, ending {tail:?}\n mine {:?} {a:#?}\n theirs {:?} {b:#?}",
                        m.term.cursor(),
                        (ty, tx)
                    );
                }
            }
            panic!("case {case} differs only as a whole");
        }
    }
}

#[test]
fn agrees_with_the_reference_emulator_on_scrollback() {
    let mut rng = Rng(5);
    for _ in 0..200 {
        let (rows, cols) = (2 + rng.below(24), 4 + rng.below(100));
        let mut stream = String::new();
        for _ in 0..rng.below(200) {
            for _ in 0..rng.below(6) {
                stream.push_str(rng.pick(WORDS));
                stream.push(' ');
            }
            stream.push_str("\r\n");
        }
        let mine = fed(rows, cols, &stream);
        let mut theirs = reference(rows, cols, 100_000);
        theirs.process(stream.as_bytes());
        // Page the reference back through its scrollback, oldest first.
        theirs.screen_mut().set_scrollback(usize::MAX);
        let depth = theirs.screen().scrollback();
        assert_eq!(mine.term.history_len(), depth);
        let mut b: Vec<String> = Vec::new();
        let mut at = depth;
        while at > 0 {
            theirs.screen_mut().set_scrollback(at);
            let page = reference_rows(&theirs, cols);
            let take = at.min(rows);
            b.extend(page.into_iter().take(take));
            at -= take;
        }
        let a: Vec<String> = (0..depth).map(|i| mine.term.history_text(i).trim_end().to_string()).collect();
        assert_eq!(a, b);
    }
}
