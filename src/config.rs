//! Configuration: the built-in file with the user's on top.

use regex::Regex;
use serde::Deserialize;
use std::collections::BTreeMap;

pub const DEFAULT: &str = include_str!("default.toml");

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct Raw {
    keymap: Option<String>,
    depth: Option<u32>,
    quote: Option<bool>,
    hint_chars: Option<String>,
    rows: Option<usize>,
    help: Option<bool>,
    single_keys: Option<bool>,
    select_moves: Option<String>,
    /// False drops every built-in matcher.
    defaults: Option<bool>,
    #[serde(default)]
    matcher: Vec<RawMatcher>,
    #[serde(default)]
    ignore: Vec<RawIgnore>,
    #[serde(default)]
    keys: BTreeMap<String, String>,
}

#[derive(Deserialize, Clone)]
#[serde(deny_unknown_fields)]
struct RawMatcher {
    name: String,
    pattern: Option<String>,
    depth: Option<u32>,
    command: Option<String>,
    begin: Option<String>,
    end: Option<String>,
    enabled: Option<bool>,
}

#[derive(Deserialize, Clone)]
#[serde(deny_unknown_fields)]
struct RawIgnore {
    name: String,
    pattern: Option<String>,
    command: Option<String>,
    enabled: Option<bool>,
}

pub struct Matcher {
    pub name: String,
    pub depth: u32,
    pub pattern: Regex,
    pub command: Option<Regex>,
    pub begin: Option<Regex>,
    pub end: Option<Regex>,
}

/// Text that no matcher offers: what the pattern finds, or what its groups
/// do, in the output of the commands `command` matches or anywhere.
pub struct Ignore {
    pub name: String,
    pub pattern: Regex,
    pub command: Option<Regex>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Key {
    Char(char),
    Ctrl(char),
    Alt(char),
    Enter,
    Tab,
    Esc,
    Backspace,
    Up,
    Down,
    Left,
    Right,
    PageUp,
    PageDown,
    Home,
    End,
    Unknown,
}

impl Key {
    pub fn parse(s: &str) -> Option<Key> {
        Some(match s {
            "RET" => Key::Enter,
            "TAB" => Key::Tab,
            "SPC" => Key::Char(' '),
            "ESC" => Key::Esc,
            "DEL" => Key::Backspace,
            "up" => Key::Up,
            "down" => Key::Down,
            "left" => Key::Left,
            "right" => Key::Right,
            "pgup" => Key::PageUp,
            "pgdn" => Key::PageDown,
            "home" => Key::Home,
            "end" => Key::End,
            _ => {
                let one = |t: &str| {
                    let mut c = t.chars();
                    match (c.next(), c.next()) {
                        (Some(c), None) => Some(c),
                        _ => None,
                    }
                };
                if let Some(c) = s.strip_prefix("C-").and_then(one) {
                    Key::Ctrl(c.to_ascii_lowercase())
                } else if let Some(c) = s.strip_prefix("M-").and_then(one) {
                    Key::Alt(c)
                } else {
                    Key::Char(one(s)?)
                }
            }
        })
    }

    pub fn name(self) -> String {
        match self {
            Key::Char(' ') => "SPC".into(),
            Key::Char(c) => c.to_string(),
            Key::Ctrl(c) => format!("C-{c}"),
            Key::Alt(c) => format!("M-{c}"),
            Key::Enter => "RET".into(),
            Key::Tab => "TAB".into(),
            Key::Esc => "ESC".into(),
            Key::Backspace => "DEL".into(),
            Key::Up => "up".into(),
            Key::Down => "down".into(),
            Key::Left => "left".into(),
            Key::Right => "right".into(),
            Key::PageUp => "pgup".into(),
            Key::PageDown => "pgdn".into(),
            Key::Home => "home".into(),
            Key::End => "end".into(),
            Key::Unknown => "?".into(),
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Action {
    Next,
    Prev,
    First,
    Last,
    PageUp,
    PageDown,
    Toggle,
    Clear,
    Accept,
    Copy,
    Filter,
    Hint,
    More,
    Less,
    Cancel,
    Help,
    SelectAll,
    Invert,
    Ignores,
    PrevCommand,
    NextCommand,
    Depth(u32),
    Insert(String),
}

impl Action {
    fn parse(s: &str) -> Option<Action> {
        if let Some(t) = s.strip_prefix("insert:") {
            return Some(Action::Insert(t.to_string()));
        }
        if let Some(n) = s.strip_prefix("depth:") {
            return n.parse().ok().filter(|n| *n >= 1).map(Action::Depth);
        }
        Some(match s {
            "select-all" => Action::SelectAll,
            "invert" => Action::Invert,
            "ignores" => Action::Ignores,
            "prev-command" => Action::PrevCommand,
            "next-command" => Action::NextCommand,
            "next" => Action::Next,
            "prev" => Action::Prev,
            "first" => Action::First,
            "last" => Action::Last,
            "page-up" => Action::PageUp,
            "page-down" => Action::PageDown,
            "toggle" => Action::Toggle,
            "clear" => Action::Clear,
            "accept" => Action::Accept,
            "copy" => Action::Copy,
            "filter" => Action::Filter,
            "hint" => Action::Hint,
            "more" => Action::More,
            "less" => Action::Less,
            "cancel" => Action::Cancel,
            "help" => Action::Help,
            _ => return None,
        })
    }
}

const EMACS: &[(&str, &str)] = &[
    ("C-p", "prev"),
    ("C-n", "next"),
    ("up", "prev"),
    ("down", "next"),
    ("TAB", "toggle"),
    ("SPC", "toggle"),
    ("RET", "accept"),
    ("M-w", "copy"),
    ("C-s", "filter"),
    ("C-j", "hint"),
    ("+", "more"),
    ("=", "more"),
    ("-", "less"),
    ("C-g", "cancel"),
    ("ESC", "cancel"),
    ("C-c", "cancel"),
    ("M-<", "first"),
    ("M->", "last"),
    ("home", "first"),
    ("end", "last"),
    ("M-v", "page-up"),
    ("C-v", "page-down"),
    ("pgup", "page-up"),
    ("pgdn", "page-down"),
    ("C-k", "clear"),
    ("?", "help"),
    ("M-a", "select-all"),
    ("M-i", "invert"),
    ("M-o", "ignores"),
    ("M-p", "prev-command"),
    ("M-n", "next-command"),
    ("M-1", "depth:1"),
    ("M-2", "depth:2"),
    ("M-3", "depth:3"),
    ("M-4", "depth:4"),
    ("M-5", "depth:5"),
    ("M-6", "depth:6"),
    ("M-7", "depth:7"),
    ("M-8", "depth:8"),
    ("M-9", "depth:9"),
];

const VI: &[(&str, &str)] = &[
    ("k", "prev"),
    ("j", "next"),
    ("up", "prev"),
    ("down", "next"),
    ("SPC", "toggle"),
    ("TAB", "toggle"),
    ("RET", "accept"),
    ("y", "copy"),
    ("/", "filter"),
    ("f", "hint"),
    ("+", "more"),
    ("=", "more"),
    ("-", "less"),
    ("q", "cancel"),
    ("ESC", "cancel"),
    ("C-c", "cancel"),
    ("C-g", "cancel"),
    ("g", "first"),
    ("G", "last"),
    ("home", "first"),
    ("end", "last"),
    ("C-b", "page-up"),
    ("C-f", "page-down"),
    ("pgup", "page-up"),
    ("pgdn", "page-down"),
    ("u", "clear"),
    ("?", "help"),
    ("a", "select-all"),
    ("~", "invert"),
    ("x", "ignores"),
    ("{", "prev-command"),
    ("}", "next-command"),
    ("1", "depth:1"),
    ("2", "depth:2"),
    ("3", "depth:3"),
    ("4", "depth:4"),
    ("5", "depth:5"),
    ("6", "depth:6"),
    ("7", "depth:7"),
    ("8", "depth:8"),
    ("9", "depth:9"),
];

/// Single keys in the manner of a transient menu, added under either keymap
/// (which wins where both bind a key).
const SINGLE: &[(&str, &str)] = &[
    ("p", "prev"),
    ("n", "next"),
    ("q", "cancel"),
    ("/", "filter"),
    ("j", "hint"),
    ("w", "copy"),
    ("<", "first"),
    (">", "last"),
    ("b", "page-up"),
    ("f", "page-down"),
    ("u", "clear"),
    ("a", "select-all"),
    ("i", "invert"),
    ("x", "ignores"),
    ("[", "prev-command"),
    ("]", "next-command"),
    ("h", "help"),
    ("1", "depth:1"),
    ("2", "depth:2"),
    ("3", "depth:3"),
    ("4", "depth:4"),
    ("5", "depth:5"),
    ("6", "depth:6"),
    ("7", "depth:7"),
    ("8", "depth:8"),
    ("9", "depth:9"),
];

/// Where the current match goes after selecting.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SelectMoves {
    Down,
    Up,
    Follow,
    Stay,
}

pub struct Config {
    /// How many of `keys`, from the start, are the user's own.
    pub user_keys: usize,
    pub help: bool,
    pub select_moves: SelectMoves,
    pub depth: u32,
    pub quote: bool,
    pub hint_chars: Vec<char>,
    pub rows: usize,
    pub matchers: Vec<Matcher>,
    pub ignores: Vec<Ignore>,
    /// In order of precedence for display: the user's keys first.
    pub keys: Vec<(Key, Action)>,
}

impl Config {
    pub fn action(&self, key: Key) -> Option<&Action> {
        self.keys.iter().find(|(k, _)| *k == key).map(|(_, a)| a)
    }

    /// The key to show for an action in the menu: the user's own if there
    /// is one, otherwise the shortest to write. `chars` is false while keys
    /// that produce a character are being typed into the filter.
    pub fn key_for(&self, action: &Action, chars: bool) -> Option<Key> {
        let usable = |k: &Key| chars || !matches!(k, Key::Char(_));
        let bound = |keys: &[(Key, Action)]| {
            let mut best: Option<Key> = None;
            for (k, a) in keys {
                // A later binding of a key is hidden by an earlier one.
                if a == action && usable(k) && self.action(*k) == Some(a) && best.is_none_or(|b| k.name().chars().count() < b.name().chars().count())
                {
                    best = Some(*k);
                }
            }
            best
        };
        bound(&self.keys[..self.user_keys]).or_else(|| bound(&self.keys[self.user_keys..]))
    }

    pub fn max_depth(&self) -> u32 {
        self.matchers.iter().map(|m| m.depth).max().unwrap_or(1)
    }

    /// The built-in configuration with `user` (the text of a file) on top.
    pub fn load(user: Option<&str>) -> Result<Config, String> {
        let base: Raw = toml::from_str(DEFAULT).map_err(|e| format!("built-in configuration: {e}"))?;
        let user: Raw = match user {
            Some(text) => toml::from_str(text).map_err(|e| e.to_string())?,
            None => Raw::default(),
        };

        let mut raw: Vec<RawMatcher> = if user.defaults == Some(false) { Vec::new() } else { base.matcher };
        for m in user.matcher {
            // What the user gives for a matcher of ours replaces that much
            // of it, and the rest stays.
            match raw.iter_mut().find(|r| r.name == m.name) {
                Some(slot) => {
                    slot.pattern = m.pattern.or(slot.pattern.take());
                    slot.depth = m.depth.or(slot.depth);
                    slot.command = m.command.or(slot.command.take());
                    slot.begin = m.begin.or(slot.begin.take());
                    slot.end = m.end.or(slot.end.take());
                    slot.enabled = m.enabled.or(slot.enabled);
                }
                None => raw.push(m),
            }
        }
        let mut matchers = Vec::new();
        for m in raw {
            if m.enabled == Some(false) {
                continue;
            }
            let compile = |what: &str, src: &Option<String>| -> Result<Option<Regex>, String> {
                match src {
                    // Empty takes away what a built-in matcher had.
                    Some(s) if s.is_empty() => Ok(None),
                    Some(s) => Regex::new(s).map(Some).map_err(|e| format!("matcher {}: {what}: {e}", m.name)),
                    None => Ok(None),
                }
            };
            let pattern = compile("pattern", &m.pattern)?.ok_or_else(|| format!("matcher {}: no pattern", m.name))?;
            matchers.push(Matcher {
                depth: m.depth.unwrap_or(1).max(1),
                pattern,
                command: compile("command", &m.command)?,
                begin: compile("begin", &m.begin)?,
                end: compile("end", &m.end)?,
                name: m.name,
            });
        }

        // The same for what to ignore: the user's are added to ours, and one
        // of the same name changes ours.
        let mut raw: Vec<RawIgnore> = if user.defaults == Some(false) { Vec::new() } else { base.ignore };
        for i in user.ignore {
            match raw.iter_mut().find(|r| r.name == i.name) {
                Some(slot) => {
                    slot.pattern = i.pattern.or(slot.pattern.take());
                    slot.command = i.command.or(slot.command.take());
                    slot.enabled = i.enabled.or(slot.enabled);
                }
                None => raw.push(i),
            }
        }
        let mut ignores = Vec::new();
        for i in raw {
            if i.enabled == Some(false) {
                continue;
            }
            let compile = |what: &str, src: &Option<String>| -> Result<Option<Regex>, String> {
                match src {
                    Some(s) if s.is_empty() => Ok(None),
                    Some(s) => Regex::new(s).map(Some).map_err(|e| format!("ignore {}: {what}: {e}", i.name)),
                    None => Ok(None),
                }
            };
            let pattern = compile("pattern", &i.pattern)?.ok_or_else(|| format!("ignore {}: no pattern", i.name))?;
            ignores.push(Ignore { pattern, command: compile("command", &i.command)?, name: i.name });
        }

        let keymap = user.keymap.or(base.keymap).unwrap_or_else(|| "emacs".into());
        let preset = match keymap.as_str() {
            "emacs" => EMACS,
            "vi" => VI,
            other => return Err(format!("keymap {other:?}: expected \"emacs\" or \"vi\"")),
        };
        let mut keys = Vec::new();
        for (k, a) in &user.keys {
            let key = Key::parse(k).ok_or_else(|| format!("keys: {k:?} is not a key"))?;
            let action = Action::parse(a).ok_or_else(|| format!("keys: {a:?} is not an action"))?;
            keys.push((key, action));
        }
        let user_keys = keys.len();
        let single: &[(&str, &str)] = if user.single_keys.or(base.single_keys).unwrap_or(true) { SINGLE } else { &[] };
        for (k, a) in preset.iter().chain(single) {
            keys.push((Key::parse(k).unwrap(), Action::parse(a).unwrap()));
        }

        let select_moves = match user.select_moves.or(base.select_moves).as_deref() {
            None | Some("down") => SelectMoves::Down,
            Some("up") => SelectMoves::Up,
            Some("follow") => SelectMoves::Follow,
            Some("stay") => SelectMoves::Stay,
            Some(other) => return Err(format!("select_moves {other:?}: expected \"down\", \"up\", \"follow\" or \"stay\"")),
        };

        Ok(Config {
            user_keys,
            help: user.help.or(base.help).unwrap_or(false),
            select_moves,
            depth: user.depth.or(base.depth).unwrap_or(1).max(1),
            quote: user.quote.or(base.quote).unwrap_or(true),
            hint_chars: user.hint_chars.or(base.hint_chars).unwrap_or_default().chars().collect(),
            rows: user.rows.or(base.rows).unwrap_or(0),
            matchers,
            ignores,
            keys,
        })
    }

    pub fn path() -> Option<std::path::PathBuf> {
        if let Some(p) = std::env::var_os("PLUCKY_CONFIG") {
            return Some(p.into());
        }
        let dir = match std::env::var_os("XDG_CONFIG_HOME") {
            Some(d) if !d.is_empty() => std::path::PathBuf::from(d),
            _ => std::path::PathBuf::from(std::env::var_os("HOME")?).join(".config"),
        };
        Some(dir.join("plucky").join("config.toml"))
    }

    /// Read the user's file if there is one.
    pub fn from_files() -> Result<Config, String> {
        let text = Config::path().and_then(|p| match std::fs::read_to_string(&p) {
            Ok(t) => Some(Ok((p, t))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => Some(Err(format!("{}: {e}", p.display()))),
        });
        match text {
            None => Config::load(None),
            Some(Err(e)) => Err(e),
            Some(Ok((p, t))) => Config::load(Some(&t)).map_err(|e| format!("{}: {e}", p.display())),
        }
    }
}
