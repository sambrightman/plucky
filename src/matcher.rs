//! Applying matchers to a snapshot.

use crate::config::Config;
use crate::term::Snapshot;
use std::collections::HashMap;

#[derive(Clone, Debug, PartialEq)]
pub struct Match {
    /// Index of the line in the snapshot.
    pub line: usize,
    /// Characters (not bytes) from the start of the line.
    pub start: usize,
    pub end: usize,
    pub text: String,
    /// Index of the matcher.
    pub matcher: usize,
    pub depth: u32,
    scoped: bool,
}

/// Everything every matcher finds, overlaps and all.
pub fn find_all(snap: &Snapshot, config: &Config) -> Vec<Match> {
    find_depths(snap, config, 0, u32::MAX, true)
}

/// The same for the matchers of a depth above `above` and up to `upto`: the
/// picker only runs the higher depths when they are asked for. Without
/// `ignores`, what the configuration says to ignore is offered too.
pub fn find_depths(snap: &Snapshot, config: &Config, above: u32, upto: u32, ignores: bool) -> Vec<Match> {
    let ignored = if ignores { ignored(snap, config) } else { HashMap::new() };
    let mut out = Vec::new();
    for (mi, m) in config.matchers.iter().enumerate() {
        if m.depth <= above || m.depth > upto {
            continue;
        }
        // Where to look: the output of matching commands, or everywhere.
        let scopes: Vec<(usize, usize)> = match &m.command {
            Some(re) => {
                snap.commands.iter().filter(|c| re.is_match(&c.text)).map(|c| (c.output.min(snap.lines.len()), c.end.min(snap.lines.len()))).collect()
            }
            None => vec![(0, snap.lines.len())],
        };
        for (from, to) in scopes {
            let mut inside = m.begin.is_none();
            for li in from..to {
                let line = &snap.lines[li];
                if !inside {
                    inside = m.begin.as_ref().is_some_and(|re| re.is_match(line));
                    continue;
                }
                if m.end.as_ref().is_some_and(|re| re.is_match(line)) {
                    if m.begin.is_none() {
                        break;
                    }
                    inside = false;
                    continue;
                }
                let spans = ignored.get(&li);
                let ascii = line.is_ascii();
                let chars = |byte: usize| if ascii { byte } else { line[..byte].chars().count() };
                let mut add = |s: usize, e: usize| {
                    // Nothing that lies wholly inside ignored text is offered.
                    if e > s && !spans.is_some_and(|spans| spans.iter().any(|&(a, b)| a <= s && e <= b)) {
                        out.push(Match {
                            line: li,
                            start: chars(s),
                            end: chars(e),
                            text: line[s..e].to_string(),
                            matcher: mi,
                            depth: m.depth,
                            scoped: m.command.is_some(),
                        });
                    }
                };
                if m.pattern.captures_len() == 1 {
                    for f in m.pattern.find_iter(line) {
                        add(f.start(), f.end());
                    }
                } else {
                    for caps in m.pattern.captures_iter(line) {
                        for g in caps.iter().skip(1).flatten() {
                            add(g.start(), g.end());
                        }
                    }
                }
            }
        }
    }
    out
}

/// The stretches of each line, in bytes, that the configuration says to
/// ignore. Only lines that have any are in the map.
fn ignored(snap: &Snapshot, config: &Config) -> HashMap<usize, Vec<(usize, usize)>> {
    let mut map: HashMap<usize, Vec<(usize, usize)>> = HashMap::new();
    for ig in &config.ignores {
        let scopes: Vec<(usize, usize)> = match &ig.command {
            Some(re) => {
                snap.commands.iter().filter(|c| re.is_match(&c.text)).map(|c| (c.output.min(snap.lines.len()), c.end.min(snap.lines.len()))).collect()
            }
            None => vec![(0, snap.lines.len())],
        };
        for (from, to) in scopes {
            for li in from..to {
                let line = &snap.lines[li];
                if ig.pattern.captures_len() == 1 {
                    for f in ig.pattern.find_iter(line) {
                        map.entry(li).or_default().push((f.start(), f.end()));
                    }
                } else {
                    for caps in ig.pattern.captures_iter(line) {
                        for g in caps.iter().skip(1).flatten() {
                            map.entry(li).or_default().push((g.start(), g.end()));
                        }
                    }
                }
            }
        }
    }
    map
}

/// The matches to show at a depth: those of matchers up to that depth, with
/// overlaps settled (lower depth first, then command-specific, then longer),
/// in reading order.
pub fn resolve(all: &[Match], depth: u32) -> Vec<Match> {
    let mut order: Vec<&Match> = all.iter().filter(|m| m.depth <= depth).collect();
    order.sort_by_key(|m| (m.depth, !m.scoped, std::cmp::Reverse(m.end - m.start), m.line, m.start));
    let mut taken: std::collections::HashMap<usize, Vec<(usize, usize)>> = std::collections::HashMap::new();
    let mut out: Vec<Match> = Vec::new();
    for m in order {
        let spans = taken.entry(m.line).or_default();
        if spans.iter().any(|&(s, e)| m.start < e && s < m.end) {
            continue;
        }
        spans.push((m.start, m.end));
        out.push(m.clone());
    }
    out.sort_by_key(|m| (m.line, m.start));
    out
}

/// Whether the characters of `query` appear in `text` in order. Case is
/// ignored unless the query has a capital in it.
pub fn fuzzy(query: &str, text: &str) -> bool {
    let exact = query.chars().any(char::is_uppercase);
    let mut want = query.chars().peekable();
    for c in text.chars() {
        let Some(&q) = want.peek() else { return true };
        let same = if exact { c == q } else { c.to_lowercase().eq(q.to_lowercase()) };
        if same {
            want.next();
        }
    }
    want.peek().is_none()
}
