//! A headless model of the terminal's main screen and scrollback.
//!
//! It keeps only what the picker needs: the text of every row, whether a row
//! soft-wraps into the next one, and where each shell command's prompt, input
//! and output are (from OSC 133 marks). Colours and other attributes are
//! parsed and dropped. The alternate screen is not modelled at all: while a
//! full-screen program is using it, everything it draws is ignored.

use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use unicode_width::UnicodeWidthChar;

/// Second cell of a double-width character.
const SPACER: char = '\0';
/// Last cell of a row left empty because a double-width character did not fit.
const PAD: char = '\u{1}';

#[derive(Clone, Debug)]
pub struct Row {
    cells: Vec<char>,
    /// Zero-width characters (combining marks, joiners) attached to a cell.
    extra: Vec<(u16, char)>,
    /// The text continues on the next row without a line break.
    wrapped: bool,
}

impl Row {
    fn new(cols: usize) -> Row {
        Row { cells: vec![' '; cols], extra: Vec::new(), wrapped: false }
    }

    fn clear(&mut self) {
        self.cells.fill(' ');
        self.extra.clear();
        self.wrapped = false;
    }

    fn erase(&mut self, from: usize, to: usize) {
        let to = to.min(self.cells.len());
        if from >= to {
            return;
        }
        self.split_wide(from);
        self.split_wide(to);
        self.cells[from..to].fill(' ');
        if !self.extra.is_empty() {
            self.extra.retain(|&(x, _)| (x as usize) < from || (x as usize) >= to);
        }
    }

    /// If a double-width character straddles column `x`, blank both halves,
    /// so that an edit starting or ending at `x` leaves no half behind.
    fn split_wide(&mut self, x: usize) {
        if x > 0 && x < self.cells.len() && self.cells[x] == SPACER {
            self.cells[x] = ' ';
            self.cells[x - 1] = ' ';
        }
    }

    /// Before cells are shifted along the row: the filler in the last cell
    /// means something only there.
    fn unpad(&mut self) {
        if let Some(last) = self.cells.last_mut() {
            if *last == PAD {
                *last = ' ';
            }
        }
    }

    /// Index just past the last cell that is not blank.
    fn used(&self) -> usize {
        self.cells.iter().rposition(|&c| c != ' ').map_or(0, |i| i + 1)
    }

    fn push_text(&self, from: usize, to: usize, out: &mut String) {
        let to = to.min(self.cells.len());
        for i in from..to {
            let c = self.cells[i];
            if c == SPACER || (c == PAD && i + 1 == self.cells.len()) {
                continue;
            }
            let c = if c == PAD { ' ' } else { c };
            out.push(c);
            if !self.extra.is_empty() {
                for &(x, e) in &self.extra {
                    if x as usize == i {
                        out.push(e);
                    }
                }
            }
        }
    }

    /// The row's text: all of it if it wraps, otherwise without the blank
    /// cells at the end.
    pub fn text(&self) -> String {
        let mut s = String::new();
        let to = if self.wrapped { self.cells.len() } else { self.used() };
        self.push_text(0, to, &mut s);
        s
    }

    pub fn wrapped(&self) -> bool {
        self.wrapped
    }
}

#[derive(Clone, Debug)]
struct HistLine {
    text: Box<str>,
    wrapped: bool,
}

/// One shell command, in absolute row numbers (rows ever scrolled into the
/// history, counted from when the watcher started).
#[derive(Clone, Debug)]
struct Command {
    prompt: u64,
    input: Option<(u64, usize)>,
    output: Option<u64>,
    end: Option<u64>,
    exit: Option<i32>,
    cwd: Option<String>,
    text: String,
}

/// What the picker receives. Rows are joined into logical lines: a line here
/// is what the program printed up to a line break, however many screen rows
/// it took.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Snapshot {
    pub cols: usize,
    pub rows: usize,
    /// Screen row the cursor is on.
    pub cursor_row: usize,
    /// Index in `lines` of the line the cursor is on.
    pub cursor_line: usize,
    /// A full-screen program is running.
    pub alt: bool,
    pub lines: Vec<String>,
    pub commands: Vec<SnapCommand>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct SnapCommand {
    /// Index in `lines` of the prompt.
    pub prompt: usize,
    /// The output is `lines[output..end]`.
    pub output: usize,
    pub end: usize,
    pub exit: Option<i32>,
    pub cwd: Option<String>,
    /// The command line as it was typed.
    pub text: String,
    /// The command has not finished.
    pub running: bool,
}

pub struct Term {
    cols: usize,
    rows: usize,
    screen: VecDeque<Row>,
    history: VecDeque<HistLine>,
    max_history: usize,
    /// Number of rows dropped from the front of the history.
    base: u64,
    cx: usize,
    cy: usize,
    /// The cursor is past the last column; the next character wraps.
    pending: bool,
    saved: (usize, usize, bool),
    saved_alt: (usize, usize, bool),
    top: usize,
    bottom: usize,
    alt: bool,
    autowrap: bool,
    last: char,
    commands: VecDeque<Command>,
    cwd: Option<String>,
    /// The parser has just finished an escape sequence, so what follows is
    /// plain text until the next escape character. See `Watcher::feed`.
    ground: bool,
}

impl Term {
    pub fn new(rows: usize, cols: usize, max_history: usize) -> Term {
        let rows = rows.max(1);
        let cols = cols.max(1);
        Term {
            cols,
            rows,
            screen: (0..rows).map(|_| Row::new(cols)).collect(),
            history: VecDeque::new(),
            max_history,
            base: 0,
            cx: 0,
            cy: 0,
            pending: false,
            saved: (0, 0, false),
            saved_alt: (0, 0, false),
            top: 0,
            bottom: rows - 1,
            alt: false,
            autowrap: true,
            last: ' ',
            commands: VecDeque::new(),
            cwd: None,
            ground: true,
        }
    }

    pub fn size(&self) -> (usize, usize) {
        (self.rows, self.cols)
    }
    pub fn cursor(&self) -> (usize, usize) {
        (self.cy, self.cx)
    }
    pub fn alt(&self) -> bool {
        self.alt
    }
    pub fn row(&self, y: usize) -> &Row {
        &self.screen[y]
    }
    pub fn history_len(&self) -> usize {
        self.history.len()
    }
    pub fn history_text(&self, i: usize) -> &str {
        &self.history[i].text
    }
    /// The screen as text, one string per row, blank ends removed.
    pub fn screen_text(&self) -> Vec<String> {
        self.screen
            .iter()
            .map(|r| {
                let mut s = String::new();
                r.push_text(0, r.used(), &mut s);
                s
            })
            .collect()
    }

    fn screen_base(&self) -> u64 {
        self.base + self.history.len() as u64
    }
    fn abs(&self, y: usize) -> u64 {
        self.screen_base() + y as u64
    }

    fn push_history(&mut self, text: String, wrapped: bool) {
        self.history.push_back(HistLine { text: text.into_boxed_str(), wrapped });
        if self.history.len() > self.max_history {
            self.history.pop_front();
            self.base += 1;
            while self.commands.len() > 1
                && self.commands[0].end.is_some_and(|e| e <= self.base)
            {
                self.commands.pop_front();
            }
        }
    }

    fn scroll_up(&mut self, n: usize) {
        let n = n.min(self.bottom - self.top + 1);
        for _ in 0..n {
            let mut row = self.screen.remove(self.top).unwrap();
            if self.top == 0 {
                self.push_history(row.text(), row.wrapped);
            }
            row.clear();
            self.screen.insert(self.bottom, row);
        }
    }

    fn scroll_down(&mut self, n: usize) {
        let n = n.min(self.bottom - self.top + 1);
        for _ in 0..n {
            let mut row = self.screen.remove(self.bottom).unwrap();
            row.clear();
            self.screen.insert(self.top, row);
        }
    }

    fn linefeed(&mut self) {
        if self.cy == self.bottom {
            self.scroll_up(1);
        } else if self.cy + 1 < self.rows {
            self.cy += 1;
        }
    }

    fn wrap(&mut self) {
        self.screen[self.cy].wrapped = true;
        self.cx = 0;
        self.linefeed();
    }

    fn put(&mut self, c: char, w: usize) {
        self.last = c;
        if self.pending {
            self.pending = false;
            if self.autowrap {
                self.wrap();
            }
        }
        if w == 2 && self.cx + 2 > self.cols {
            if self.cols < 2 {
                return;
            }
            if self.autowrap {
                let cx = self.cx;
                if self.screen[self.cy].cells[cx] == ' ' {
                    self.screen[self.cy].cells[cx] = PAD;
                }
                self.wrap();
            } else {
                self.cx = self.cols - 2;
            }
        }
        let cols = self.cols;
        let cx = self.cx;
        let after = cx + w;
        let row = &mut self.screen[self.cy];
        if row.cells[cx] == SPACER && cx > 0 {
            row.cells[cx - 1] = ' ';
        }
        if after < cols && row.cells[after] == SPACER {
            row.cells[after] = ' ';
        }
        if !row.extra.is_empty() {
            row.extra.retain(|&(x, _)| (x as usize) < cx || (x as usize) >= after);
        }
        row.cells[cx] = c;
        if w == 2 {
            row.cells[cx + 1] = SPACER;
        }
        if after >= cols {
            self.cx = cols - 1;
            self.pending = true;
        } else {
            self.cx = after;
        }
    }

    /// A run of printable ASCII: the same as `put` for each byte, a row at
    /// a time.
    fn put_ascii(&mut self, mut run: &[u8]) {
        let Some(&last) = run.last() else { return };
        if self.alt {
            return;
        }
        self.last = last as char;
        while !run.is_empty() {
            if self.pending {
                if !self.autowrap {
                    self.put(last as char, 1);
                    return;
                }
                self.pending = false;
                self.wrap();
            }
            let (cols, cx) = (self.cols, self.cx);
            let n = run.len().min(cols - cx);
            let row = &mut self.screen[self.cy];
            row.split_wide(cx);
            row.split_wide(cx + n);
            if !row.extra.is_empty() {
                row.extra.retain(|&(x, _)| (x as usize) < cx || (x as usize) >= cx + n);
            }
            for (cell, &b) in row.cells[cx..cx + n].iter_mut().zip(run) {
                *cell = b as char;
            }
            run = &run[n..];
            if cx + n >= cols {
                self.cx = cols - 1;
                self.pending = true;
            } else {
                self.cx = cx + n;
            }
        }
    }

    /// Text with no escape character in it, while the parser is between
    /// sequences. This does what the parser would have asked for.
    fn plain(&mut self, bytes: &[u8]) {
        use vte::Perform;
        let mut i = 0;
        while i < bytes.len() {
            let b = bytes[i];
            if (0x20..0x7f).contains(&b) {
                let n = bytes[i..].iter().position(|b| !(0x20..0x7f).contains(b)).unwrap_or(bytes.len() - i);
                self.put_ascii(&bytes[i..i + n]);
                i += n;
            } else if b < 0x20 {
                self.execute(b);
                i += 1;
            } else if b == 0x7f {
                i += 1;
            } else {
                let n = bytes[i..].iter().position(|&b| b < 0x80).unwrap_or(bytes.len() - i);
                let mut rest = &bytes[i..i + n];
                i += n;
                while !rest.is_empty() {
                    match std::str::from_utf8(rest) {
                        Ok(text) => {
                            text.chars().for_each(|c| self.print(c));
                            break;
                        }
                        Err(e) => {
                            let (good, bad) = rest.split_at(e.valid_up_to());
                            std::str::from_utf8(good).unwrap().chars().for_each(|c| self.print(c));
                            let skip = e.error_len().unwrap_or(bad.len());
                            if !(skip == 1 && bad[0] <= 0x9f) {
                                self.print('\u{fffd}');
                            }
                            rest = &bad[skip..];
                        }
                    }
                }
            }
        }
    }

    fn combine(&mut self, c: char) {
        let mut col = if self.pending {
            self.cx
        } else if self.cx > 0 {
            self.cx - 1
        } else {
            return;
        };
        let row = &mut self.screen[self.cy];
        if row.cells[col] == SPACER && col > 0 {
            col -= 1;
        }
        if row.extra.len() < 4 * self.cols {
            row.extra.push((col as u16, c));
        }
    }

    fn move_to(&mut self, y: usize, x: usize) {
        self.cy = y.min(self.rows - 1);
        self.cx = x.min(self.cols - 1);
        self.pending = false;
    }

    fn save(&mut self) {
        self.saved = (self.cx, self.cy, self.pending);
    }
    fn restore(&mut self) {
        let (x, y, p) = self.saved;
        self.move_to(y, x);
        self.pending = p && self.cx == self.cols - 1;
    }

    /// The whole screen was cleared: the commands that were on it are gone.
    fn cleared(&mut self) {
        let sb = self.screen_base();
        self.commands.retain(|c| c.prompt < sb);
        for c in self.commands.iter_mut() {
            if c.end.is_none() && c.output.is_some() {
                c.end = Some(sb);
            }
        }
    }

    fn erase_display(&mut self, mode: usize) {
        let (cx, cy, cols) = (self.cx, self.cy, self.cols);
        match mode {
            0 => {
                self.screen[cy].erase(cx, cols);
                self.screen[cy].wrapped = false;
                for y in cy + 1..self.rows {
                    self.screen[y].clear();
                }
                if cx == 0 && cy == 0 {
                    self.cleared();
                }
            }
            1 => {
                for y in 0..cy {
                    self.screen[y].clear();
                }
                self.screen[cy].erase(0, cx + 1);
            }
            2 => {
                for y in 0..self.rows {
                    self.screen[y].clear();
                }
                self.cleared();
            }
            3 => {
                self.base += self.history.len() as u64;
                self.history.clear();
                let base = self.base;
                self.commands.retain(|c| c.prompt >= base);
            }
            _ => {}
        }
    }

    fn set_mode(&mut self, mode: u16, on: bool) {
        match mode {
            7 => self.autowrap = on,
            47 | 1047 => self.alt = on,
            1048 => {
                if on {
                    self.save()
                } else {
                    self.restore()
                }
            }
            1049 => {
                if on && !self.alt {
                    self.saved_alt = (self.cx, self.cy, self.pending);
                    self.alt = true;
                } else if !on && self.alt {
                    self.alt = false;
                    let (x, y, p) = self.saved_alt;
                    self.move_to(y, x);
                    self.pending = p && self.cx == self.cols - 1;
                }
            }
            _ => {}
        }
    }

    // ---- shell marks -----------------------------------------------------

    fn mark(&mut self, params: &[&[u8]]) {
        let Some(kind) = params.get(1).and_then(|p| p.first()) else { return };
        let line = self.abs(self.cy);
        let open = self.commands.back().is_some_and(|c| c.output.is_none());
        match kind {
            b'A' => {
                if open {
                    self.commands.pop_back();
                } else if let Some(c) = self.commands.back_mut() {
                    if c.end.is_none() {
                        c.end = Some(line + (self.cx > 0) as u64);
                    }
                }
                self.commands.push_back(Command {
                    prompt: line,
                    input: None,
                    output: None,
                    end: None,
                    exit: None,
                    cwd: None,
                    text: String::new(),
                });
            }
            b'B' => {
                let at = Some((line, self.cx));
                if open {
                    self.commands.back_mut().unwrap().input = at;
                } else {
                    self.commands.push_back(Command {
                        prompt: line,
                        input: at,
                        output: None,
                        end: None,
                        exit: None,
                        cwd: None,
                        text: String::new(),
                    });
                }
            }
            b'C' => {
                let text = if open {
                    self.typed(self.commands.back().unwrap().input)
                } else {
                    String::new()
                };
                let cwd = self.cwd.clone();
                if open {
                    let c = self.commands.back_mut().unwrap();
                    c.text = text;
                    c.output = Some(line);
                    c.cwd = cwd;
                } else {
                    self.commands.push_back(Command {
                        prompt: line,
                        input: None,
                        output: Some(line),
                        end: None,
                        exit: None,
                        cwd,
                        text,
                    });
                }
            }
            b'D' => {
                let end = line + (self.cx > 0) as u64;
                let exit = params
                    .get(2)
                    .and_then(|p| std::str::from_utf8(p).ok())
                    .and_then(|s| s.parse().ok());
                if let Some(c) = self.commands.back_mut() {
                    if c.output.is_some() && c.end.is_none() {
                        c.end = Some(end);
                        c.exit = exit;
                    }
                }
            }
            _ => {}
        }
    }

    /// The text on screen from `from` to the cursor: the command line.
    fn typed(&self, from: Option<(u64, usize)>) -> String {
        let Some((line, col)) = from else { return String::new() };
        let sb = self.screen_base();
        let (y0, x0) = if line < sb { (0, 0) } else { ((line - sb) as usize, col) };
        let mut s = String::new();
        for y in y0..=self.cy.min(self.rows - 1) {
            let row = &self.screen[y];
            let a = if y == y0 { x0 } else { 0 };
            if y == self.cy {
                row.push_text(a, self.cx, &mut s);
            } else if row.wrapped {
                row.push_text(a, self.cols, &mut s);
            } else {
                row.push_text(a, row.used(), &mut s);
                s.push('\n');
            }
        }
        s.truncate(s.trim_end().len());
        s
    }

    fn set_cwd_url(&mut self, url: &[u8]) {
        let Ok(url) = std::str::from_utf8(url) else { return };
        let Some(rest) = url.strip_prefix("file://") else { return };
        let Some(slash) = rest.find('/') else { return };
        let raw = rest[slash..].as_bytes();
        let mut out = Vec::with_capacity(raw.len());
        let mut i = 0;
        while i < raw.len() {
            if raw[i] == b'%' && i + 3 <= raw.len() {
                let hex = std::str::from_utf8(&raw[i + 1..i + 3]).ok();
                if let Some(b) = hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                    out.push(b);
                    i += 3;
                    continue;
                }
            }
            out.push(raw[i]);
            i += 1;
        }
        self.cwd = Some(String::from_utf8_lossy(&out).into_owned());
    }

    // ---- resize ----------------------------------------------------------

    /// Change the size, re-wrapping what is on screen to the new width. Rows
    /// that no longer fit go to the history. The history itself is left as it
    /// is: its rows keep their wrap marks, so the lines are not lost.
    pub fn resize(&mut self, rows: usize, cols: usize) {
        let rows = rows.max(1);
        let cols = cols.max(1);
        if rows == self.rows && cols == self.cols {
            return;
        }
        let old_cols = self.cols;
        let sb = self.screen_base();
        let mut last = self.cy;
        if let Some(i) = self.screen.iter().rposition(|r| r.used() > 0) {
            last = last.max(i);
        }

        // Join rows into logical lines, remembering where each row starts.
        let mut lines: Vec<(Vec<char>, Vec<(usize, char)>)> = Vec::new();
        let mut row_at: Vec<(usize, usize)> = Vec::with_capacity(last + 1);
        let mut cont = false;
        for y in 0..=last {
            let row = &self.screen[y];
            if !cont {
                lines.push((Vec::new(), Vec::new()));
            }
            let li = lines.len() - 1;
            let off = lines[li].0.len();
            row_at.push((li, off));
            let wraps = row.wrapped && y < last;
            let mut n = if wraps { old_cols } else { row.used() };
            if y == self.cy {
                n = n.max(self.cx + 1).min(old_cols);
            }
            lines[li].0.extend_from_slice(&row.cells[..n]);
            for &(x, e) in &row.extra {
                if (x as usize) < n {
                    lines[li].1.push((off + x as usize, e));
                }
            }
            cont = wraps;
        }

        // Wrap them again at the new width.
        let mut new_rows: Vec<Row> = Vec::new();
        let mut chunks: Vec<Vec<(usize, usize)>> = Vec::with_capacity(lines.len());
        for (cells, extra) in &lines {
            let mut starts = Vec::new();
            let mut pos = 0;
            loop {
                let mut end = (pos + cols).min(cells.len());
                if end < cells.len() && cells[end] == SPACER && end > pos + 1 {
                    end -= 1;
                }
                let mut row = Row::new(cols);
                row.cells[..end - pos].copy_from_slice(&cells[pos..end]);
                if end < cells.len() && end - pos < cols {
                    row.cells[cols - 1] = PAD;
                }
                for &(x, e) in extra {
                    if x >= pos && x < end {
                        row.extra.push(((x - pos) as u16, e));
                    }
                }
                row.wrapped = end < cells.len();
                starts.push((new_rows.len(), pos));
                new_rows.push(row);
                pos = end;
                if pos >= cells.len() {
                    break;
                }
            }
            chunks.push(starts);
        }
        let used = new_rows.len();
        let locate = |y: usize, x: usize| -> (usize, usize) {
            if y > last {
                return (used + (y - last - 1), x.min(cols - 1));
            }
            let (li, off) = row_at[y];
            let off = off + x;
            let starts = &chunks[li];
            let k = starts.iter().rposition(|&(_, s)| s <= off).unwrap_or(0);
            (starts[k].0, (off - starts[k].1).min(cols - 1))
        };

        let (ny, nx) = locate(self.cy, self.cx);
        for c in self.commands.iter_mut() {
            let fix = |line: u64| -> u64 {
                if line < sb { line } else { sb + locate((line - sb) as usize, 0).0 as u64 }
            };
            c.prompt = fix(c.prompt);
            c.output = c.output.map(fix);
            c.end = c.end.map(fix);
            if let Some((line, col)) = c.input {
                if line >= sb {
                    let (y, x) = locate((line - sb) as usize, col);
                    c.input = Some((sb + y as u64, x));
                }
            }
        }

        let push = used.saturating_sub(rows);
        let mut it = new_rows.into_iter();
        for _ in 0..push {
            let row = it.next().unwrap();
            self.push_history(row.text(), row.wrapped);
        }
        self.screen = it.collect();
        while self.screen.len() < rows {
            self.screen.push_back(Row::new(cols));
        }
        self.rows = rows;
        self.cols = cols;
        self.cy = ny.saturating_sub(push).min(rows - 1);
        self.cx = nx;
        self.pending = false;
        self.top = 0;
        self.bottom = rows - 1;
        self.saved.0 = self.saved.0.min(cols - 1);
        self.saved.1 = self.saved.1.min(rows - 1);
        self.saved_alt.0 = self.saved_alt.0.min(cols - 1);
        self.saved_alt.1 = self.saved_alt.1.min(rows - 1);
    }

    // ---- snapshot --------------------------------------------------------

    /// The history and screen as logical lines, with at most `max_rows` rows
    /// of history if given.
    pub fn snapshot(&self, max_rows: Option<usize>) -> Snapshot {
        let skip = max_rows.map_or(0, |m| self.history.len().saturating_sub(m));
        let first = self.base + skip as u64;
        let mut last = self.cy;
        if let Some(i) = self.screen.iter().rposition(|r| r.used() > 0) {
            last = last.max(i);
        }
        let total = self.history.len() - skip + last + 1;
        let mut lines: Vec<String> = Vec::new();
        let mut line_of: Vec<usize> = Vec::with_capacity(total + 1);
        let mut cont = false;
        let mut add = |text: &str, wrapped: bool| {
            if cont {
                lines.last_mut().unwrap().push_str(text);
            } else {
                lines.push(text.to_string());
            }
            line_of.push(lines.len() - 1);
            cont = wrapped;
        };
        for h in self.history.iter().skip(skip) {
            add(&h.text, h.wrapped);
        }
        for y in 0..=last {
            let row = &self.screen[y];
            add(&row.text(), row.wrapped && y < last);
        }
        let count = lines.len();
        let to_line = |abs: u64| -> usize {
            if abs < first {
                0
            } else {
                line_of.get((abs - first) as usize).copied().unwrap_or(count)
            }
        };
        let mut commands = Vec::new();
        for c in &self.commands {
            let Some(output) = c.output else { continue };
            if c.end.is_some_and(|e| e <= first) {
                continue;
            }
            let output = to_line(output);
            let end = c.end.map_or(count, to_line).max(output);
            commands.push(SnapCommand {
                prompt: to_line(c.prompt),
                output,
                end,
                exit: c.exit,
                cwd: c.cwd.clone(),
                text: c.text.clone(),
                running: c.end.is_none(),
            });
        }
        Snapshot {
            cols: self.cols,
            rows: self.rows,
            cursor_row: self.cy,
            cursor_line: line_of[self.history.len() - skip + self.cy],
            alt: self.alt,
            lines,
            commands,
        }
    }
}

fn arg(params: &vte::Params, i: usize) -> usize {
    params.iter().nth(i).map_or(0, |p| p[0] as usize)
}

impl vte::Perform for Term {
    #[inline]
    fn print(&mut self, c: char) {
        if self.alt {
            return;
        }
        if (c as u32) < 0x7f {
            self.put(c, 1);
            return;
        }
        match c.width() {
            Some(0) => self.combine(c),
            Some(w) => self.put(c, w.min(2)),
            None => {}
        }
    }

    fn execute(&mut self, byte: u8) {
        if self.alt {
            return;
        }
        match byte {
            b'\n' | 0x0b | 0x0c => {
                self.pending = false;
                self.linefeed();
            }
            b'\r' => {
                self.cx = 0;
                self.pending = false;
            }
            0x08 => {
                // As in xterm: a cursor waiting to wrap is on the last column.
                if self.cx > 0 {
                    self.cx -= 1;
                }
                self.pending = false;
            }
            b'\t' => {
                if !self.pending {
                    self.cx = ((self.cx / 8 + 1) * 8).min(self.cols - 1);
                }
            }
            _ => {}
        }
    }

    fn terminated(&self) -> bool {
        self.ground
    }

    fn osc_dispatch(&mut self, params: &[&[u8]], bell: bool) {
        // Ended by ESC \, the parser still has the backslash to come.
        self.ground = bell;
        match params.first() {
            Some(&b"133") if !self.alt => self.mark(params),
            Some(&b"7") => {
                if let Some(url) = params.get(1) {
                    self.set_cwd_url(url);
                }
            }
            Some(&b"1337") => {
                if let Some(dir) = params.get(1).and_then(|p| p.strip_prefix(b"CurrentDir=")) {
                    self.cwd = Some(String::from_utf8_lossy(dir).into_owned());
                }
            }
            _ => {}
        }
    }

    fn csi_dispatch(&mut self, params: &vte::Params, inter: &[u8], _ignore: bool, action: char) {
        self.ground = true;
        if inter.first() == Some(&b'?') {
            if action == 'h' || action == 'l' {
                for p in params.iter() {
                    self.set_mode(p[0], action == 'h');
                }
            }
            return;
        }
        if !inter.is_empty() || self.alt {
            return;
        }
        let a = arg(params, 0);
        let n = a.max(1);
        let (cx, cy, cols, rows) = (self.cx, self.cy, self.cols, self.rows);
        match action {
            'A' => {
                let stop = if cy >= self.top { self.top } else { 0 };
                self.move_to(cy.saturating_sub(n).max(stop), cx);
            }
            'B' | 'e' => {
                let stop = if cy <= self.bottom { self.bottom } else { rows - 1 };
                self.move_to((cy + n).min(stop), cx);
            }
            'C' | 'a' => self.move_to(cy, cx + n),
            'D' => self.move_to(cy, cx.saturating_sub(n)),
            'E' => {
                let stop = if cy <= self.bottom { self.bottom } else { rows - 1 };
                self.move_to((cy + n).min(stop), 0);
            }
            'F' => {
                let stop = if cy >= self.top { self.top } else { 0 };
                self.move_to(cy.saturating_sub(n).max(stop), 0);
            }
            'G' | '`' => self.move_to(cy, n - 1),
            'd' => self.move_to(n - 1, cx),
            'H' | 'f' => self.move_to(n - 1, arg(params, 1).max(1) - 1),
            'J' => self.erase_display(a),
            'K' => {
                let row = &mut self.screen[cy];
                match a {
                    0 => {
                        row.erase(cx, cols);
                        row.wrapped = false;
                    }
                    1 => row.erase(0, cx + 1),
                    2 => row.clear(),
                    _ => {}
                }
            }
            'L' if cy >= self.top && cy <= self.bottom => {
                for _ in 0..n.min(self.bottom - cy + 1) {
                    let mut row = self.screen.remove(self.bottom).unwrap();
                    row.clear();
                    self.screen.insert(cy, row);
                }
                self.cx = 0;
                self.pending = false;
            }
            'M' if cy >= self.top && cy <= self.bottom => {
                for _ in 0..n.min(self.bottom - cy + 1) {
                    let mut row = self.screen.remove(cy).unwrap();
                    row.clear();
                    self.screen.insert(self.bottom, row);
                }
                self.cx = 0;
                self.pending = false;
            }
            '@' => {
                let n = n.min(cols - cx);
                let row = &mut self.screen[cy];
                row.unpad();
                row.split_wide(cx);
                row.split_wide(cols - n);
                row.cells.copy_within(cx..cols - n, cx + n);
                for e in row.extra.iter_mut() {
                    if e.0 as usize >= cx {
                        e.0 += n as u16;
                    }
                }
                row.extra.retain(|&(x, _)| (x as usize) < cols);
                row.cells[cx..cx + n].fill(' ');
                self.pending = false;
            }
            'P' => {
                let n = n.min(cols - cx);
                let row = &mut self.screen[cy];
                row.unpad();
                row.split_wide(cx);
                row.split_wide(cx + n);
                row.cells.copy_within(cx + n..cols, cx);
                row.extra.retain(|&(x, _)| (x as usize) < cx || (x as usize) >= cx + n);
                for e in row.extra.iter_mut() {
                    if e.0 as usize >= cx {
                        e.0 -= n as u16;
                    }
                }
                row.cells[cols - n..].fill(' ');
                self.pending = false;
            }
            'X' => {
                self.screen[cy].erase(cx, cx + n);
                self.pending = false;
            }
            'S' => self.scroll_up(n),
            'T' => self.scroll_down(n),
            'b' => {
                let c = self.last;
                let w = c.width().unwrap_or(1).clamp(1, 2);
                for _ in 0..n.min(cols * rows) {
                    self.put(c, w);
                }
            }
            'r' => {
                let top = n - 1;
                let bottom = match arg(params, 1) {
                    0 => rows - 1,
                    b => (b - 1).min(rows - 1),
                };
                if top < bottom {
                    self.top = top;
                    self.bottom = bottom;
                    self.move_to(0, 0);
                }
            }
            's' => self.save(),
            'u' => self.restore(),
            _ => {}
        }
    }

    fn esc_dispatch(&mut self, inter: &[u8], _ignore: bool, byte: u8) {
        self.ground = true;
        if !inter.is_empty() || self.alt {
            return;
        }
        match byte {
            b'7' => self.save(),
            b'8' => self.restore(),
            b'D' => {
                self.pending = false;
                self.linefeed();
            }
            b'E' => {
                self.cx = 0;
                self.pending = false;
                self.linefeed();
            }
            b'M' => {
                self.pending = false;
                if self.cy == self.top {
                    self.scroll_down(1);
                } else if self.cy > 0 {
                    self.cy -= 1;
                }
            }
            b'c' => {
                for y in 0..self.rows {
                    self.screen[y].clear();
                }
                self.cleared();
                self.top = 0;
                self.bottom = self.rows - 1;
                self.autowrap = true;
                self.move_to(0, 0);
            }
            _ => {}
        }
    }
}

/// The byte-stream parser together with the model it drives.
pub struct Watcher {
    parser: vte::Parser,
    pub term: Term,
    /// The start of a UTF-8 character whose end has not arrived yet.
    carry: [u8; 4],
    carry_len: usize,
}

fn utf8_len(lead: u8) -> usize {
    match lead {
        0xc0..=0xdf => 2,
        0xe0..=0xef => 3,
        0xf0..=0xf7 => 4,
        _ => 1,
    }
}

/// How many bytes at the end of `bytes` start a character without finishing it.
fn unfinished(bytes: &[u8]) -> usize {
    for k in 1..=bytes.len().min(3) {
        let b = bytes[bytes.len() - k];
        if b & 0xc0 == 0x80 {
            continue;
        }
        return if utf8_len(b) > k { k } else { 0 };
    }
    0
}

impl Watcher {
    pub fn new(rows: usize, cols: usize, max_history: usize) -> Watcher {
        Watcher {
            parser: vte::Parser::new(),
            term: Term::new(rows, cols, max_history),
            carry: [0; 4],
            carry_len: 0,
        }
    }

    /// Feed output to the model.
    ///
    /// Most output is plain text between escape sequences, and the model
    /// takes that directly, a run of characters at a time. The parser gets
    /// only the sequences: from each escape character until it reports one
    /// complete. If it ends up between sequences some other way (a cancelled
    /// or ignored one), it simply keeps the text that follows too, which is
    /// slower but the same.
    ///
    /// Nothing is processed past a character whose last bytes have not
    /// arrived: vte 0.15.0 drops the character after one that was split
    /// across two calls.
    pub fn feed(&mut self, mut bytes: &[u8]) {
        if self.carry_len > 0 {
            let need = utf8_len(self.carry[0]) - self.carry_len;
            let take = bytes.iter().take(need).take_while(|&&b| b & 0xc0 == 0x80).count();
            self.carry[self.carry_len..self.carry_len + take].copy_from_slice(&bytes[..take]);
            self.carry_len += take;
            bytes = &bytes[take..];
            if take == need || !bytes.is_empty() {
                let n = std::mem::take(&mut self.carry_len);
                let carry = self.carry;
                self.process(&carry[..n]);
            } else {
                return;
            }
        }
        let cut = unfinished(bytes);
        let (now, later) = bytes.split_at(bytes.len() - cut);
        self.process(now);
        self.carry[..cut].copy_from_slice(later);
        self.carry_len = cut;
    }

    fn process(&mut self, bytes: &[u8]) {
        let mut i = 0;
        while i < bytes.len() {
            if self.term.ground {
                let n = bytes[i..].iter().position(|&b| b == 0x1b).unwrap_or(bytes.len() - i);
                self.term.plain(&bytes[i..i + n]);
                i += n;
                if i == bytes.len() {
                    break;
                }
                self.term.ground = false;
            }
            i += self.parser.advance_until_terminated(&mut self.term, &bytes[i..]);
        }
    }

    /// Everything through the parser, the slow and simple way, to check
    /// `feed` against. Only for whole characters: see `feed`.
    #[doc(hidden)]
    pub fn feed_reference(&mut self, bytes: &[u8]) {
        self.term.ground = false;
        self.parser.advance(&mut self.term, bytes);
        self.term.ground = false;
    }
}
