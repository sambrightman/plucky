//! `plucky pick`: show the watched screen with the matches marked, and let
//! the user move between them, select some and act on them.
//!
//! `Picker` is the whole of the behaviour and touches no terminal: it takes
//! keys and gives back what to draw. `run` connects it to `/dev/tty`.

use crate::config::{Action, Config, Key, SelectMoves};
use crate::init::shell_quote;
use crate::matcher::{Match, find_depths, fuzzy, resolve};
use crate::term::Snapshot;
use std::collections::HashMap;
use unicode_width::UnicodeWidthChar;

/// One row of the display: part of a line.
#[derive(Clone, Copy)]
struct DRow {
    line: usize,
    start: usize,
    end: usize,
}

#[derive(PartialEq)]
enum Mode {
    Normal,
    Filter,
    Hint,
}

#[derive(Debug, PartialEq)]
pub enum Outcome {
    Continue,
    /// Text for the command line.
    Insert(String),
    /// Text for the clipboard.
    Copy(String),
    Cancel,
}

pub struct Picker {
    snap: Snapshot,
    config: Config,
    width: usize,
    height: usize,
    rows: Vec<DRow>,
    line_row: Vec<usize>,
    /// What the matchers up to depth `searched` found.
    all: Vec<Match>,
    searched: u32,
    /// Whether what the configuration says to ignore is left out.
    ignores: bool,
    matches: Vec<Match>,
    cur: usize,
    /// In the order they were selected.
    selected: Vec<Match>,
    depth: u32,
    mode: Mode,
    filter: String,
    labels: HashMap<String, usize>,
    typed: String,
    top: usize,
    /// The row at the top of the real screen, and the row the cursor was on.
    top0: usize,
    cursor_drow: usize,
    backwards: bool,
    show_help: bool,
}

const DIM: &str = "\x1b[0;2m";
const MATCH: &str = "\x1b[0;4m";
const CURRENT: &str = "\x1b[0;7m";
const SELECTED: &str = "\x1b[0;4;32m";
const CURRENT_SELECTED: &str = "\x1b[0;30;42m";
const LABEL: &str = "\x1b[0;30;43m";
const BAR: &str = "\x1b[0;7m";
const HELP: &str = "\x1b[0m";

fn same(a: &Match, b: &Match) -> bool {
    a.line == b.line && a.start == b.start && a.end == b.end
}

impl Picker {
    pub fn new(snap: Snapshot, config: Config, width: usize, height: usize) -> Picker {
        let width = width.max(1);
        let height = height.max(2);
        let mut rows = Vec::new();
        let mut line_row = Vec::with_capacity(snap.lines.len());
        for (li, line) in snap.lines.iter().enumerate() {
            line_row.push(rows.len());
            if line.is_ascii() {
                let n = line.len();
                let mut s = 0;
                loop {
                    let e = (s + width).min(n);
                    rows.push(DRow { line: li, start: s, end: e });
                    s = e;
                    if s >= n {
                        break;
                    }
                }
                continue;
            }
            let (mut start, mut used, mut count) = (0, 0, 0);
            for c in line.chars() {
                let w = c.width().unwrap_or(0);
                if used + w > width && count > start {
                    rows.push(DRow { line: li, start, end: count });
                    start = count;
                    used = 0;
                }
                used += w;
                count += 1;
            }
            rows.push(DRow { line: li, start, end: count });
        }
        if rows.is_empty() {
            rows.push(DRow { line: 0, start: 0, end: 0 });
        }
        let cursor_line = snap.cursor_line.min(snap.lines.len().saturating_sub(1));
        let cursor_drow = match line_row.get(cursor_line + 1) {
            Some(&next) => next - 1,
            None => rows.len() - 1,
        };
        let cursor_row = snap.cursor_row;
        let show_help = config.help;
        let depth = config.depth.min(config.max_depth());
        let mut p = Picker {
            snap,
            config,
            width,
            height,
            rows,
            line_row,
            all: Vec::new(),
            searched: 0,
            ignores: true,
            matches: Vec::new(),
            cur: 0,
            selected: Vec::new(),
            depth,
            mode: Mode::Normal,
            filter: String::new(),
            labels: HashMap::new(),
            typed: String::new(),
            top: 0,
            top0: cursor_drow.saturating_sub(cursor_row.min(height - 1)),
            cursor_drow,
            backwards: true,
            show_help,
        };
        // Every row stays where it was on the real screen. The status line
        // goes on the last row: on a full screen that is the row of the
        // command line, which the shell has blanked while the picker runs.
        // Only the list of keys, when shown, moves a full screen up.
        p.top = p.home_top();
        p.matches = p.compute();
        p.cur = p.matches.len().saturating_sub(1);
        p
    }

    /// Rows for the text, above the status line and the list of keys.
    fn body(&self) -> usize {
        let help = if self.show_help { self.help().len() } else { 0 };
        (self.height - 1).saturating_sub(help).max(1)
    }

    fn home_top(&self) -> usize {
        self.top0.max(self.cursor_drow.saturating_sub(self.body()))
    }

    fn compute(&mut self) -> Vec<Match> {
        if self.depth > self.searched {
            self.all.extend(find_depths(&self.snap, &self.config, self.searched, self.depth, self.ignores));
            self.searched = self.depth;
        }
        let mut m = resolve(&self.all, self.depth);
        if !self.filter.is_empty() {
            m.retain(|x| fuzzy(&self.filter, &x.text));
        }
        m
    }

    /// Recompute the matches, staying on the current one if it is still
    /// there, otherwise on the nearest before it.
    fn refresh(&mut self) {
        let at = self.matches.get(self.cur).map(|m| (m.line, m.start));
        self.matches = self.compute();
        self.cur = match at {
            Some(at) => {
                let after = self.matches.partition_point(|m| (m.line, m.start) <= at);
                after.saturating_sub(1)
            }
            None => self.matches.len().saturating_sub(1),
        };
        self.show_current();
    }

    fn row_of(&self, m: &Match) -> usize {
        let mut r = self.line_row[m.line];
        while r + 1 < self.rows.len() && self.rows[r + 1].line == m.line && self.rows[r + 1].start <= m.start {
            r += 1;
        }
        r
    }

    fn show_current(&mut self) {
        let Some(m) = self.matches.get(self.cur) else { return };
        let r = self.row_of(m);
        if r < self.top {
            self.top = r;
        } else if r >= self.top + self.body() {
            self.top = r + 1 - self.body();
        }
    }

    fn is_selected(&self, m: &Match) -> bool {
        self.selected.iter().any(|s| same(s, m))
    }

    /// What an accept or copy acts on: the selection, or the current match.
    fn chosen(&self) -> Vec<&Match> {
        if self.selected.is_empty() { self.matches.get(self.cur).into_iter().collect() } else { self.selected.iter().collect() }
    }

    fn insertion(&self, template: Option<&str>) -> Outcome {
        let chosen = self.chosen();
        if chosen.is_empty() {
            return Outcome::Cancel;
        }
        let words: Vec<String> = chosen.iter().map(|m| if self.config.quote { shell_quote(&m.text) } else { m.text.clone() }).collect();
        let joined = words.join(" ");
        Outcome::Insert(match template {
            Some(t) if t.contains("{}") => t.replace("{}", &joined),
            Some(t) => format!("{t} {joined}"),
            None => joined,
        })
    }

    fn start_hints(&mut self) {
        let (top, body) = (self.top, self.body());
        let mut visible: Vec<usize> = (0..self.matches.len()).filter(|&i| (top..top + body).contains(&self.row_of(&self.matches[i]))).collect();
        // The nearest to where the user was looking get the best labels.
        visible.reverse();
        let chars = &self.config.hint_chars;
        self.labels.clear();
        self.typed.clear();
        if chars.is_empty() || visible.is_empty() {
            return;
        }
        if visible.len() <= chars.len() {
            for (k, &i) in visible.iter().enumerate() {
                self.labels.insert(chars[k].to_string(), i);
            }
        } else {
            for (k, &i) in visible.iter().take(chars.len() * chars.len()).enumerate() {
                self.labels.insert(format!("{}{}", chars[k / chars.len()], chars[k % chars.len()]), i);
            }
        }
        self.mode = Mode::Hint;
    }

    pub fn key(&mut self, key: Key) -> Outcome {
        if self.mode == Mode::Hint {
            self.mode = Mode::Normal;
            if let Key::Char(c) = key {
                self.typed.push(c);
                if let Some(&i) = self.labels.get(&self.typed) {
                    self.cur = i;
                    self.show_current();
                } else if self.labels.keys().any(|l| l.starts_with(&self.typed)) {
                    self.mode = Mode::Hint;
                }
            }
            return Outcome::Continue;
        }
        if self.mode == Mode::Filter {
            match key {
                Key::Char(c) => {
                    self.filter.push(c);
                    self.refresh();
                    return Outcome::Continue;
                }
                Key::Backspace => {
                    if self.filter.pop().is_none() {
                        self.mode = Mode::Normal;
                    }
                    self.refresh();
                    return Outcome::Continue;
                }
                _ => {}
            }
            // The accept key ends the typing and keeps the filter.
            if self.config.action(key) == Some(&Action::Accept) {
                self.mode = Mode::Normal;
                return Outcome::Continue;
            }
        }
        let Some(action) = self.config.action(key).cloned() else { return Outcome::Continue };
        let n = self.matches.len();
        match action {
            Action::Prev => {
                self.backwards = true;
                self.cur = self.cur.saturating_sub(1);
            }
            Action::Next => {
                self.backwards = false;
                if self.cur + 1 < n {
                    self.cur += 1;
                }
            }
            Action::First => self.cur = 0,
            Action::Last => self.cur = n.saturating_sub(1),
            Action::PageUp | Action::PageDown => {
                let body = self.body();
                self.top = if action == Action::PageUp { self.top.saturating_sub(body) } else { (self.top + body).min(self.home_top()) };
                // Bring the current match onto the page.
                let (top, bottom) = (self.top, self.top + body);
                let rows: Vec<usize> = self.matches.iter().map(|m| self.row_of(m)).collect();
                if let Some(r) = rows.get(self.cur) {
                    if *r < top {
                        self.cur = rows.iter().position(|r| *r >= top).unwrap_or(self.cur);
                    } else if *r >= bottom {
                        self.cur = rows.iter().rposition(|r| *r < bottom).unwrap_or(self.cur);
                    }
                }
                return Outcome::Continue;
            }
            Action::Toggle => {
                if let Some(m) = self.matches.get(self.cur).cloned() {
                    match self.selected.iter().position(|s| same(s, &m)) {
                        Some(i) => {
                            self.selected.remove(i);
                        }
                        None => self.selected.push(m),
                    }
                    let up = match self.config.select_moves {
                        SelectMoves::Down => Some(false),
                        SelectMoves::Up => Some(true),
                        SelectMoves::Follow => Some(self.backwards),
                        SelectMoves::Stay => None,
                    };
                    match up {
                        Some(true) => self.cur = self.cur.saturating_sub(1),
                        Some(false) if self.cur + 1 < n => self.cur += 1,
                        _ => {}
                    }
                }
            }
            Action::Clear => self.selected.clear(),
            Action::SelectAll => {
                for m in &self.matches {
                    if !self.selected.iter().any(|s| same(s, m)) {
                        self.selected.push(m.clone());
                    }
                }
            }
            Action::Ignores => {
                // Everything is searched again; what is selected stays.
                self.ignores = !self.ignores;
                self.all.clear();
                self.searched = 0;
                self.refresh();
            }
            Action::Invert => {
                let (was, rest): (Vec<Match>, Vec<Match>) = self.matches.iter().cloned().partition(|m| self.is_selected(m));
                self.selected.retain(|s| !was.iter().any(|m| same(s, m)));
                self.selected.extend(rest);
            }
            Action::PrevCommand | Action::NextCommand => {
                // Which command a line belongs to: none before the first.
                let commands = &self.snap.commands;
                let of = |m: &Match| commands.partition_point(|c| c.prompt <= m.line);
                if let Some(here) = self.matches.get(self.cur).map(of) {
                    let found = if action == Action::PrevCommand {
                        self.matches[..self.cur].iter().rposition(|m| of(m) < here)
                    } else {
                        self.matches[self.cur..].iter().position(|m| of(m) > here).map(|i| self.cur + i)
                    };
                    if let Some(i) = found {
                        self.cur = i;
                    }
                }
            }
            Action::Depth(n) => {
                self.depth = n.clamp(1, self.config.max_depth());
                self.refresh();
                return Outcome::Continue;
            }
            Action::Accept => return self.insertion(None),
            Action::Insert(t) => return self.insertion(Some(&t)),
            Action::Copy => {
                let chosen = self.chosen();
                if chosen.is_empty() {
                    return Outcome::Cancel;
                }
                // On one line and never quoted: what is copied may be
                // pasted anywhere. Inserting is what quotes for the shell.
                return Outcome::Copy(chosen.iter().map(|m| m.text.as_str()).collect::<Vec<_>>().join(" "));
            }
            Action::Filter => {
                self.mode = Mode::Filter;
                return Outcome::Continue;
            }
            Action::Hint => {
                self.start_hints();
                return Outcome::Continue;
            }
            Action::More | Action::Less => {
                let max = self.config.max_depth();
                self.depth = if action == Action::More { (self.depth + 1).min(max) } else { self.depth.saturating_sub(1).max(1) };
                self.refresh();
                return Outcome::Continue;
            }
            Action::Help => {
                // The last of the output stays in sight above the list.
                let back = self.home_top().saturating_sub(self.top);
                self.show_help = !self.show_help;
                self.top = self.home_top().saturating_sub(back);
            }
            Action::Cancel => {
                // The first cancel only leaves the filter.
                if self.mode == Mode::Filter || !self.filter.is_empty() {
                    self.mode = Mode::Normal;
                    self.filter.clear();
                    self.refresh();
                    return Outcome::Continue;
                }
                return Outcome::Cancel;
            }
        }
        self.show_current();
        Outcome::Continue
    }

    // ---- drawing -----------------------------------------------------------

    fn status(&self) -> String {
        let mut s = String::from(" ");
        if self.matches.is_empty() {
            s.push_str("no matches ");
        } else {
            let m = &self.matches[self.cur];
            s.push_str(&format!("{}/{} {} ", self.cur + 1, self.matches.len(), self.config.matchers[m.matcher].name));
        }
        s.push_str(&format!("│ depth {}/{} ", self.depth, self.config.max_depth()));
        if !self.ignores && !self.config.ignores.is_empty() {
            s.push_str("│ ignores off ");
        }
        if !self.selected.is_empty() {
            s.push_str(&format!("│ {} selected ", self.selected.len()));
        }
        if self.mode == Mode::Filter {
            s.push_str(&format!("│ filter: {}▏", self.filter));
        } else if !self.filter.is_empty() {
            s.push_str(&format!("│ filter: {} ", self.filter));
        }
        if self.mode == Mode::Hint {
            s.push_str(&format!("│ jump to: {}▏", self.typed));
        }
        s
    }

    /// The main keys, as many as fit in `room` columns: how to see the rest
    /// and how to leave before anything else.
    fn brief(&self, room: usize) -> String {
        let typing = self.mode == Mode::Filter;
        let key = |a: Action| self.config.key_for(&a, !typing).map(Key::name);
        let both = match (key(Action::Prev), key(Action::Next)) {
            (Some(x), Some(y)) => Some(format!("{x}/{y}")),
            (x, y) => x.or(y),
        };
        let depths = match (key(Action::More), key(Action::Less)) {
            (Some(x), Some(y)) => Some(format!("{x}/{y}")),
            (x, y) => x.or(y),
        };
        // In the order shown, each with its rank for a place on the row.
        let all = [
            (4, both, "move"),
            (2, key(Action::Toggle), "select"),
            (3, key(Action::Accept), if typing { "keep filter" } else { "insert" }),
            (5, key(Action::Filter), "filter"),
            (6, key(Action::Hint), "jump"),
            (7, depths, "more/less"),
            (0, key(Action::Help), "keys"),
            (1, key(Action::Cancel), if typing || !self.filter.is_empty() { "drop filter" } else { "cancel" }),
        ];
        let mut parts: Vec<(usize, usize, String)> =
            all.into_iter().enumerate().filter_map(|(i, (rank, k, what))| Some((rank, i, format!("{} {what}", k?)))).collect();
        parts.sort();
        let mut used = 0;
        let mut kept: Vec<(usize, String)> = Vec::new();
        for (_, i, text) in parts {
            let n = text.chars().count() + 2;
            // Strictly by rank: a lesser key is not shown in place of a
            // more useful one that is too long.
            if used + n > room {
                break;
            }
            used += n;
            kept.push((i, text));
        }
        kept.sort();
        kept.into_iter().map(|(_, t)| format!("  {t}")).collect()
    }

    /// The list of keys, on as many rows as it needs.
    fn help(&self) -> Vec<String> {
        let key = |a: Action| self.config.key_for(&a, true).map(Key::name);
        let pair = |a: Action, b: Action| match (key(a), key(b)) {
            (Some(x), Some(y)) => Some(format!("{x}/{y}")),
            (x, y) => x.or(y),
        };
        let mut parts: Vec<String> = Vec::new();
        if let Some(k) = pair(Action::Prev, Action::Next) {
            parts.push(format!("{k} move"));
        }
        for (a, what) in [(Action::Toggle, "select"), (Action::Accept, "insert")] {
            if let Some(k) = key(a) {
                parts.push(format!("{k} {what}"));
            }
        }
        for (k, a) in &self.config.keys {
            if let Action::Insert(t) = a {
                parts.push(format!("{} {}", k.name(), t.replace(" {}", "").replace("{}", "…")));
            }
        }
        for (a, what) in [(Action::Copy, "copy"), (Action::Filter, "filter"), (Action::Hint, "jump")] {
            if let Some(k) = key(a) {
                parts.push(format!("{k} {what}"));
            }
        }
        if let Some(k) = pair(Action::More, Action::Less) {
            parts.push(format!("{k} more/less"));
        }
        if let Some(k) = pair(Action::PageUp, Action::PageDown) {
            parts.push(format!("{k} page"));
        }
        if let Some(k) = pair(Action::First, Action::Last) {
            parts.push(format!("{k} first/last"));
        }
        if let Some(k) = pair(Action::PrevCommand, Action::NextCommand) {
            parts.push(format!("{k} command"));
        }
        let max = self.config.max_depth();
        match (key(Action::Depth(1)), key(Action::Depth(max))) {
            (Some(a), Some(b)) if max > 1 => parts.push(format!("{a}-{b} depth")),
            _ => {}
        }
        for (a, what) in [
            (Action::SelectAll, "select all"),
            (Action::Invert, "invert"),
            (Action::Clear, "unselect all"),
            (Action::Ignores, if self.ignores { "show ignored" } else { "hide ignored" }),
            (Action::Help, "hide this"),
            (Action::Cancel, "cancel"),
        ] {
            if let Some(k) = key(a) {
                parts.push(format!("{k} {what}"));
            }
        }
        let mut rows: Vec<String> = Vec::new();
        for part in parts {
            match rows.last_mut() {
                Some(row) if row.chars().count() + 2 + part.chars().count() <= self.width => {
                    row.push_str("  ");
                    row.push_str(&part);
                }
                _ => rows.push(format!(" {part}")),
            }
        }
        // Always leave a row of text and the status line.
        rows.truncate(self.height.saturating_sub(2));
        rows
    }

    /// The escape sequences that draw the whole screen.
    pub fn render(&self) -> String {
        let mut out = String::with_capacity(self.width * self.height * 2);
        out.push_str("\x1b[?2026h");
        let body = self.body();
        // Labels by match index.
        let mut label_of: HashMap<usize, &str> = HashMap::new();
        if self.mode == Mode::Hint {
            for (l, &i) in &self.labels {
                if l.starts_with(&self.typed) {
                    label_of.insert(i, l.as_str());
                }
            }
        }
        for sr in 0..body {
            // Erase first: after a row that fills the width the cursor sits
            // on the last column, and erasing then would take that character.
            out.push_str(&format!("\x1b[{};1H\x1b[0m\x1b[K", sr + 1));
            let Some(row) = self.rows.get(self.top + sr) else { continue };
            let line = &self.snap.lines[row.line];
            let first = self.matches.partition_point(|m| m.line < row.line);
            let mut mi = first;
            let mut style = "";
            for (ci, c) in line.chars().enumerate().skip(row.start).take(row.end - row.start) {
                while mi < self.matches.len() && self.matches[mi].line == row.line && self.matches[mi].end <= ci {
                    mi += 1;
                }
                let m = self.matches.get(mi).filter(|m| m.line == row.line && m.start <= ci);
                let mut ch = c;
                let want = match m {
                    None => DIM,
                    Some(m) => {
                        let label = label_of.get(&mi).filter(|l| ci - m.start < l.chars().count());
                        if let Some(l) = label {
                            ch = l.chars().nth(ci - m.start).unwrap();
                            LABEL
                        } else {
                            match (mi == self.cur, self.is_selected(m)) {
                                (true, true) => CURRENT_SELECTED,
                                (true, false) => CURRENT,
                                (false, true) => SELECTED,
                                (false, false) => MATCH,
                            }
                        }
                    }
                };
                if want != style {
                    out.push_str(want);
                    style = want;
                }
                // A label must not change the width of what it covers.
                if ch != c && c.width() == Some(2) {
                    out.push(ch);
                    out.push(' ');
                } else {
                    out.push(ch);
                }
            }
        }
        let fit = |s: String| -> String {
            let mut used = 0;
            let mut t = String::new();
            for c in s.chars() {
                let w = c.width().unwrap_or(0);
                if used + w > self.width {
                    break;
                }
                used += w;
                t.push(c);
            }
            t.extend(std::iter::repeat_n(' ', self.width - used));
            t
        };
        // The status line, and after it on the same row the main keys:
        // a second row would move a full screen up.
        let status = self.status();
        let used: usize = status.chars().map(|c| c.width().unwrap_or(0)).sum();
        let used = used.min(self.width);
        let keys = if self.show_help { String::new() } else { self.brief(self.width - used) };
        let cut = |s: &str, room: usize| -> String {
            let mut left = room;
            s.chars().take_while(|c| left.checked_sub(c.width().unwrap_or(0)).map(|l| left = l).is_some()).collect()
        };
        out.push_str(&format!("\x1b[{};1H\x1b[0m\x1b[K{BAR}{}{HELP}{}\x1b[0m", body + 1, cut(&status, self.width), keys));
        if self.show_help {
            for (i, row) in self.help().into_iter().enumerate() {
                out.push_str(&format!("\x1b[{};1H{HELP}{}\x1b[0m", body + 2 + i, fit(row)));
            }
        }
        for r in body + 1 + if self.show_help { self.help().len() } else { 0 }..self.height {
            out.push_str(&format!("\x1b[{};1H\x1b[0m\x1b[K", r + 1));
        }
        out.push_str("\x1b[?2026l");
        out
    }

    pub fn matches(&self) -> &[Match] {
        &self.matches
    }
    pub fn current(&self) -> Option<&Match> {
        self.matches.get(self.cur)
    }
    pub fn config(&self) -> &Config {
        &self.config
    }
}

// ---- keys from the terminal ---------------------------------------------------

/// Decode the bytes of one or more key presses. `more` says whether bytes
/// may still follow, in which case a lone ESC at the end is kept back: the
/// number of bytes used is returned with the keys.
pub fn decode_keys(buf: &[u8], more: bool) -> (Vec<Key>, usize) {
    let mut keys = Vec::new();
    let mut i = 0;
    while i < buf.len() {
        let b = buf[i];
        if b == 0x1b {
            let rest = &buf[i + 1..];
            match rest.first() {
                None => {
                    if more {
                        break;
                    }
                    keys.push(Key::Esc);
                    i += 1;
                }
                Some(b'[') | Some(b'O') => {
                    let Some(len) = rest[1..].iter().position(|b| (0x40..=0x7e).contains(b)) else {
                        if more {
                            break;
                        }
                        keys.push(Key::Unknown);
                        i = buf.len();
                        continue;
                    };
                    let body = &rest[1..1 + len];
                    let fin = rest[1 + len];
                    keys.push(match (fin, body) {
                        (b'A', _) => Key::Up,
                        (b'B', _) => Key::Down,
                        (b'C', _) => Key::Right,
                        (b'D', _) => Key::Left,
                        (b'H', _) => Key::Home,
                        (b'F', _) => Key::End,
                        (b'~', b"5") => Key::PageUp,
                        (b'~', b"6") => Key::PageDown,
                        (b'~', b"1") | (b'~', b"7") => Key::Home,
                        (b'~', b"4") | (b'~', b"8") => Key::End,
                        _ => Key::Unknown,
                    });
                    i += 2 + len + 1;
                }
                Some(_) => {
                    let (inner, used) = decode_keys(&rest[..utf8_width(rest[0]).min(rest.len())], false);
                    keys.push(match inner.first() {
                        Some(Key::Char(c)) => Key::Alt(*c),
                        Some(Key::Ctrl(c)) => Key::Alt(*c),
                        _ => Key::Unknown,
                    });
                    i += 1 + used.max(1);
                }
            }
            continue;
        }
        let n = utf8_width(b);
        if n > 1 {
            if i + n > buf.len() {
                if more {
                    break;
                }
                i = buf.len();
                continue;
            }
            match std::str::from_utf8(&buf[i..i + n]).ok().and_then(|s| s.chars().next()) {
                Some(c) => keys.push(Key::Char(c)),
                None => keys.push(Key::Unknown),
            }
            i += n;
            continue;
        }
        keys.push(match b {
            b'\r' => Key::Enter,
            b'\t' => Key::Tab,
            0x7f | 0x08 => Key::Backspace,
            0 => Key::Ctrl(' '),
            1..=26 => Key::Ctrl((b'a' + b - 1) as char),
            0x20..=0x7e => Key::Char(b as char),
            _ => Key::Unknown,
        });
        i += 1;
    }
    (keys, i)
}

fn utf8_width(b: u8) -> usize {
    match b {
        0xc0..=0xdf => 2,
        0xe0..=0xef => 3,
        0xf0..=0xf7 => 4,
        _ => 1,
    }
}

// ---- the terminal ---------------------------------------------------------------

struct Tty {
    fd: i32,
    saved: libc::termios,
}

impl Tty {
    fn open() -> std::io::Result<Tty> {
        let fd = unsafe { libc::open(c"/dev/tty".as_ptr(), libc::O_RDWR | libc::O_CLOEXEC) };
        if fd < 0 {
            return Err(std::io::Error::last_os_error());
        }
        let mut saved: libc::termios = unsafe { std::mem::zeroed() };
        if unsafe { libc::tcgetattr(fd, &mut saved) } != 0 {
            return Err(std::io::Error::last_os_error());
        }
        let mut raw = saved;
        unsafe {
            libc::cfmakeraw(&mut raw);
            libc::tcsetattr(fd, libc::TCSANOW, &raw);
        }
        let tty = Tty { fd, saved };
        tty.write("\x1b[?1049h\x1b[?25l");
        Ok(tty)
    }

    fn write(&self, s: &str) {
        let mut b = s.as_bytes();
        while !b.is_empty() {
            let n = unsafe { libc::write(self.fd, b.as_ptr() as *const libc::c_void, b.len()) };
            if n <= 0 {
                if std::io::Error::last_os_error().raw_os_error() == Some(libc::EINTR) {
                    continue;
                }
                return;
            }
            b = &b[n as usize..];
        }
    }

    fn size(&self) -> (usize, usize) {
        let mut ws: libc::winsize = unsafe { std::mem::zeroed() };
        unsafe { libc::ioctl(self.fd, libc::TIOCGWINSZ, &mut ws) };
        if ws.ws_row == 0 || ws.ws_col == 0 { (24, 80) } else { (ws.ws_row as usize, ws.ws_col as usize) }
    }

    /// Whether input arrives within `ms`.
    fn ready(&self, ms: i64) -> bool {
        unsafe {
            let mut set: libc::fd_set = std::mem::zeroed();
            libc::FD_SET(self.fd, &mut set);
            let mut tv = libc::timeval { tv_sec: 0, tv_usec: (ms * 1000) as _ };
            libc::select(self.fd + 1, &mut set, std::ptr::null_mut(), std::ptr::null_mut(), &mut tv) > 0
        }
    }

    fn read(&self, buf: &mut Vec<u8>) -> bool {
        let mut tmp = [0u8; 256];
        loop {
            let n = unsafe { libc::read(self.fd, tmp.as_mut_ptr() as *mut libc::c_void, tmp.len()) };
            if n > 0 {
                buf.extend_from_slice(&tmp[..n as usize]);
                return true;
            }
            if n < 0 && std::io::Error::last_os_error().raw_os_error() == Some(libc::EINTR) {
                continue;
            }
            return false;
        }
    }
}

impl Drop for Tty {
    fn drop(&mut self) {
        self.write("\x1b[?2026l\x1b[0m\x1b[?25h\x1b[?1049l");
        unsafe {
            libc::tcsetattr(self.fd, libc::TCSANOW, &self.saved);
            libc::close(self.fd);
        }
    }
}

fn base64(data: &[u8]) -> String {
    const T: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::new();
    for c in data.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        s.push(T[(n >> 18) as usize & 63] as char);
        s.push(T[(n >> 12) as usize & 63] as char);
        s.push(if c.len() > 1 { T[(n >> 6) as usize & 63] as char } else { '=' });
        s.push(if c.len() > 2 { T[n as usize & 63] as char } else { '=' });
    }
    s
}

/// Put `text` on the clipboard with whichever helper exists; failing that,
/// ask the terminal to (OSC 52), which many terminals allow only if told to.
fn copy(text: &str, tty: &Tty) {
    use std::io::Write;
    use std::process::{Command, Stdio};
    for cmd in [&["pbcopy"][..], &["wl-copy"], &["xclip", "-selection", "clipboard"], &["xsel", "-ib"]] {
        let child = Command::new(cmd[0]).args(&cmd[1..]).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
        if let Ok(mut child) = child {
            let ok = child.stdin.take().is_some_and(|mut i| i.write_all(text.as_bytes()).is_ok());
            if child.wait().is_ok_and(|s| s.success()) && ok {
                return;
            }
        }
    }
    tty.write(&format!("\x1b]52;c;{}\x07", base64(text.as_bytes())));
}

/// Run the picker on the terminal. The text to insert, if any, is returned.
pub fn run(snap: Snapshot, config: Config, depth: Option<u32>) -> std::io::Result<Option<String>> {
    let tty = Tty::open()?;
    let (h, w) = tty.size();
    let mut config = config;
    if let Some(l) = depth {
        config.depth = l.max(1);
    }
    let mut picker = Picker::new(snap, config, w, h);
    let mut buf: Vec<u8> = Vec::new();
    loop {
        tty.write(&picker.render());
        if !tty.read(&mut buf) {
            return Ok(None);
        }
        // An escape on its own is a key; at the start of a sequence the rest
        // follows at once.
        let (mut keys, mut used) = decode_keys(&buf, true);
        if used < buf.len() && !tty.ready(30) {
            (keys, used) = decode_keys(&buf, false);
        }
        buf.drain(..used);
        for key in keys {
            match picker.key(key) {
                Outcome::Continue => {}
                Outcome::Insert(text) => return Ok(Some(text)),
                Outcome::Copy(text) => {
                    copy(&text, &tty);
                    return Ok(None);
                }
                Outcome::Cancel => return Ok(None),
            }
        }
    }
}
