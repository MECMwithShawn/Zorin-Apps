//! Word's "Use wildcards" search syntax (always case-sensitive, as in Word):
//!
//! `?` any one character, `*` any run of characters (the shortest), `[abc]` one of,
//! `[a-z]` a range, `[!a-z]` anything but, `{n}` / `{n,}` / `{n,m}` (also `;`) the
//! previous item n..m times, `@` the previous item once or more, `<` start of a word,
//! `>` end of a word, `( )` a group (`\1`..`\9` in the replacement), `\x` the character
//! x itself. An unbalanced pattern matches nothing.

use std::ops::Range;

use crate::units::is_word_char;

#[derive(Clone, Debug, PartialEq, Eq)]
enum Atom {
    Char(char),
    Any,
    Set {
        negated: bool,
        ranges: Vec<(char, char)>,
    },
    Group(Vec<Node>, usize),
    WordStart,
    WordEnd,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Node {
    atom: Atom,
    min: usize,
    max: Option<usize>,
    lazy: bool,
}

/// A parsed wildcard pattern.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Pattern {
    nodes: Vec<Node>,
    groups: usize,
}

/// A match: its byte range and the byte ranges of its groups (`None`: not taking part).
pub(crate) type GroupMatch = (Range<u32>, Vec<Option<Range<u32>>>);

/// Work done per paragraph before a search gives up (patterns like `(a@)@` backtrack).
const STEP_LIMIT: usize = 200_000;

fn word(c: Option<&char>) -> bool {
    c.is_some_and(|&c| is_word_char(c))
}

impl Pattern {
    /// Parse Word wildcard syntax; `None` for a pattern Word reports as invalid.
    pub(crate) fn parse(q: &str) -> Option<Pattern> {
        let chars: Vec<char> = q.chars().collect();
        let mut i = 0;
        let mut groups = 0;
        let nodes = parse_seq(&chars, &mut i, &mut groups, false)?;
        (i == chars.len() && !nodes.is_empty()).then_some(Pattern { nodes, groups })
    }

    /// Non-overlapping, non-empty matches in `text`, leftmost first.
    pub(crate) fn find_all(&self, text: &str) -> Vec<Range<u32>> {
        self.find_with_groups(text)
            .into_iter()
            .map(|(r, _)| r)
            .collect()
    }

    /// Matches with their groups (byte ranges in `text`).
    pub(crate) fn find_with_groups(&self, text: &str) -> Vec<GroupMatch> {
        let chars: Vec<char> = text.chars().collect();
        let mut offsets: Vec<usize> = text.char_indices().map(|(i, _)| i).collect();
        offsets.push(text.len());
        let mut m = Matcher {
            text: &chars,
            steps: 0,
            depth: 0,
        };
        let mut out = Vec::new();
        let mut start = 0;
        while start < chars.len() && m.steps < STEP_LIMIT {
            let mut caps = vec![None; self.groups];
            let mut end = None;
            m.seq(&self.nodes, 0, start, &mut caps, &mut |_, p, _| {
                if p > start {
                    end = Some(p);
                    true
                } else {
                    false
                }
            });
            match end {
                Some(e) => {
                    let groups = caps
                        .iter()
                        .map(|c| c.map(|(a, b)| offsets[a] as u32..offsets[b] as u32))
                        .collect();
                    out.push((offsets[start] as u32..offsets[e] as u32, groups));
                    start = e;
                }
                None => start += 1,
            }
        }
        out
    }
}

/// Expand a wildcard replacement: `\1`..`\9` the groups of the match, `\\` a backslash,
/// `\x` the character x (other special codes were expanded before).
pub(crate) fn expand_replacement(with: &str, text: &str, groups: &[Option<Range<u32>>]) -> String {
    let mut out = String::new();
    let mut it = with.chars();
    while let Some(c) = it.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some(d @ '1'..='9') => {
                let k = d as usize - '1' as usize;
                if let Some(Some(r)) = groups.get(k) {
                    out.push_str(text.get(r.start as usize..r.end as usize).unwrap_or(""));
                }
            }
            Some(other) => out.push(other),
            None => out.push('\\'),
        }
    }
    out
}

fn parse_seq(
    chars: &[char],
    i: &mut usize,
    groups: &mut usize,
    in_group: bool,
) -> Option<Vec<Node>> {
    let mut nodes: Vec<Node> = Vec::new();
    while *i < chars.len() {
        let c = chars[*i];
        *i += 1;
        let atom = match c {
            ')' if in_group => return Some(nodes),
            ')' => return None,
            '(' => {
                let idx = *groups;
                *groups += 1;
                let inner = parse_seq(chars, i, groups, true)?;
                // parse_seq returned at ')' (or ran out: unbalanced).
                if chars.get(*i - 1) != Some(&')') || inner.is_empty() {
                    return None;
                }
                Atom::Group(inner, idx)
            }
            '?' => Atom::Any,
            '*' => {
                nodes.push(Node {
                    atom: Atom::Any,
                    min: 0,
                    max: None,
                    lazy: true,
                });
                continue;
            }
            '[' => parse_set(chars, i)?,
            '<' => Atom::WordStart,
            '>' => Atom::WordEnd,
            '@' => {
                let last = nodes.last_mut()?;
                if last.min != 1 || last.max != Some(1) || is_zero_width(&last.atom) {
                    return None;
                }
                last.max = None;
                continue;
            }
            '{' => {
                let close = chars[*i..].iter().position(|&c| c == '}')? + *i;
                let spec: String = chars[*i..close].iter().collect();
                *i = close + 1;
                let (min, max) = parse_count(&spec)?;
                let last = nodes.last_mut()?;
                if last.min != 1 || last.max != Some(1) || is_zero_width(&last.atom) {
                    return None;
                }
                last.min = min;
                last.max = max;
                continue;
            }
            '\\' => {
                let c = *chars.get(*i)?;
                *i += 1;
                Atom::Char(c)
            }
            c => Atom::Char(c),
        };
        nodes.push(Node {
            atom,
            min: 1,
            max: Some(1),
            lazy: false,
        });
    }
    // Ran out of pattern inside a group: unbalanced.
    (!in_group).then_some(nodes)
}

fn is_zero_width(a: &Atom) -> bool {
    matches!(a, Atom::WordStart | Atom::WordEnd)
}

/// `n`, `n,`, `n,m` (`;` is Word's list separator in some languages).
fn parse_count(spec: &str) -> Option<(usize, Option<usize>)> {
    let spec = spec.replace(';', ",");
    let num = |s: &str| s.trim().parse::<usize>().ok().filter(|n| *n <= 255);
    match spec.split_once(',') {
        None => {
            let n = num(&spec)?;
            Some((n, Some(n)))
        }
        Some((a, b)) => {
            let min = if a.trim().is_empty() { 0 } else { num(a)? };
            if b.trim().is_empty() {
                Some((min, None))
            } else {
                let max = num(b)?;
                (max >= min).then_some((min, Some(max)))
            }
        }
    }
}

fn parse_set(chars: &[char], i: &mut usize) -> Option<Atom> {
    let mut negated = false;
    if chars.get(*i) == Some(&'!') {
        negated = true;
        *i += 1;
    }
    let mut ranges = Vec::new();
    loop {
        let c = *chars.get(*i)?;
        *i += 1;
        let c = match c {
            ']' if !ranges.is_empty() => break,
            '\\' => {
                let e = *chars.get(*i)?;
                *i += 1;
                e
            }
            c => c,
        };
        if chars.get(*i) == Some(&'-') && chars.get(*i + 1).is_some_and(|&e| e != ']') {
            let hi = chars[*i + 1];
            *i += 2;
            if hi < c {
                return None;
            }
            ranges.push((c, hi));
        } else {
            ranges.push((c, c));
        }
    }
    Some(Atom::Set { negated, ranges })
}

type Caps = Vec<Option<(usize, usize)>>;
type Cont<'k> = dyn FnMut(&mut Matcher<'_>, usize, &mut Caps) -> bool + 'k;

struct Matcher<'t> {
    text: &'t [char],
    steps: usize,
    depth: usize,
}

/// Nesting allowed for repeated groups (each repetition of a group recurses).
const MAX_DEPTH: usize = 200;

/// The test for an atom that always takes exactly one character.
fn single(atom: &Atom) -> Option<Box<dyn Fn(char) -> bool + '_>> {
    match atom {
        Atom::Char(c) => Some(Box::new(move |x| x == *c)),
        Atom::Any => Some(Box::new(|_| true)),
        Atom::Set { negated, ranges } => Some(Box::new(move |x| {
            ranges.iter().any(|&(a, b)| a <= x && x <= b) != *negated
        })),
        _ => None,
    }
}

impl Matcher<'_> {
    /// Match `nodes[i..]` at `pos`, then the continuation.
    fn seq(
        &mut self,
        nodes: &[Node],
        i: usize,
        pos: usize,
        caps: &mut Caps,
        k: &mut Cont<'_>,
    ) -> bool {
        self.steps += 1;
        if self.steps > STEP_LIMIT {
            return false;
        }
        let Some(node) = nodes.get(i) else {
            return k(self, pos, caps);
        };
        self.rep(node, 0, pos, caps, &mut |m, p, c| {
            m.seq(nodes, i + 1, p, c, k)
        })
    }

    /// `node` repeated, `count` times so far.
    fn rep(
        &mut self,
        node: &Node,
        count: usize,
        pos: usize,
        caps: &mut Caps,
        k: &mut Cont<'_>,
    ) -> bool {
        self.steps += 1;
        if self.steps > STEP_LIMIT {
            return false;
        }
        if let Some(one) = single(&node.atom) {
            // One character per repetition: count the run, then try the lengths in
            // order (no recursion per character, so long runs cannot exhaust the stack).
            let max = node.max.unwrap_or(usize::MAX);
            let run = self.text[pos.min(self.text.len())..]
                .iter()
                .take(max)
                .take_while(|&&c| one(c))
                .count();
            if run < node.min {
                return false;
            }
            let lengths: Box<dyn Iterator<Item = usize>> = if node.lazy {
                Box::new(node.min..=run)
            } else {
                Box::new((node.min..=run).rev())
            };
            for n in lengths {
                self.steps += 1;
                if self.steps > STEP_LIMIT {
                    return false;
                }
                if k(self, pos + n, caps) {
                    return true;
                }
            }
            return false;
        }
        // Groups nest: bound the recursion.
        if self.depth > MAX_DEPTH {
            return false;
        }
        self.depth += 1;
        let ok = self.rep_nested(node, count, pos, caps, k);
        self.depth -= 1;
        ok
    }

    fn rep_nested(
        &mut self,
        node: &Node,
        count: usize,
        pos: usize,
        caps: &mut Caps,
        k: &mut Cont<'_>,
    ) -> bool {
        let more = node.max.is_none_or(|m| count < m);
        let enough = count >= node.min;
        if node.lazy && enough && k(self, pos, caps) {
            return true;
        }
        if more {
            let matched = self.atom(&node.atom, pos, caps, &mut |m, p, c| {
                // A zero-width repetition never ends: stop it.
                if p == pos && count >= node.min {
                    return false;
                }
                m.rep(node, count + 1, p, c, k)
            });
            if matched {
                return true;
            }
        }
        !node.lazy && enough && k(self, pos, caps)
    }

    fn atom(&mut self, atom: &Atom, pos: usize, caps: &mut Caps, k: &mut Cont<'_>) -> bool {
        let here = self.text.get(pos);
        match atom {
            Atom::Char(c) => here == Some(c) && k(self, pos + 1, caps),
            Atom::Any => here.is_some() && k(self, pos + 1, caps),
            Atom::Set { negated, ranges } => {
                let Some(&c) = here else { return false };
                let inside = ranges.iter().any(|&(a, b)| a <= c && c <= b);
                inside != *negated && k(self, pos + 1, caps)
            }
            Atom::WordStart => {
                let before = pos.checked_sub(1).and_then(|p| self.text.get(p));
                !word(before) && word(here) && k(self, pos, caps)
            }
            Atom::WordEnd => {
                let before = pos.checked_sub(1).and_then(|p| self.text.get(p));
                word(before) && !word(here) && k(self, pos, caps)
            }
            Atom::Group(nodes, idx) => {
                let idx = *idx;
                let saved = caps[idx];
                let ok = self.seq(nodes, 0, pos, caps, &mut |m, p, c| {
                    let before = c[idx];
                    c[idx] = Some((pos, p));
                    if k(m, p, c) {
                        true
                    } else {
                        c[idx] = before;
                        false
                    }
                });
                if !ok {
                    caps[idx] = saved;
                }
                ok
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn find(p: &str, t: &str) -> Vec<String> {
        let pat = Pattern::parse(p).unwrap_or_else(|| panic!("{p} should parse"));
        pat.find_all(t)
            .into_iter()
            .map(|r| t[r.start as usize..r.end as usize].to_owned())
            .collect()
    }

    #[test]
    fn word_wildcards() {
        assert_eq!(find("s?t", "sat set sit soot"), ["sat", "set", "sit"]);
        assert_eq!(find("s*d", "sad started"), ["sad", "started"]);
        assert_eq!(
            find("s*t", "sat soot"),
            ["sat", "soot"],
            "* is the shortest run"
        );
        assert_eq!(find("w[io]n", "win won wan"), ["win", "won"]);
        assert_eq!(find("[r-t]ight", "right sight might"), ["right", "sight"]);
        assert_eq!(find("m[!a]st", "mist mast must"), ["mist", "must"]);
        assert_eq!(find("fe{2}d", "fed feed"), ["feed"]);
        assert_eq!(find("10{1,}", "1 10 100 1000"), ["10", "100", "1000"]);
        assert_eq!(find("10{1;2}", "10 100 1000"), ["10", "100", "100"]);
        assert_eq!(find("lo@t", "lot loot lt"), ["lot", "loot"]);
        assert_eq!(find("<(inter)", "interesting printer"), ["inter"]);
        assert_eq!(find("(in)>", "main inside"), ["in"]);
        assert_eq!(find("<cat>", "cat concat cats"), ["cat"]);
        assert_eq!(find("\\?", "why? no"), ["?"]);
        assert_eq!(find("[0-9]@", "a 12 b 7"), ["12", "7"]);
        assert_eq!(find("Cat", "cat Cat"), ["Cat"], "always case-sensitive");
        assert_eq!(find("é?", "café!"), ["é!"]);
        assert!(find("x*", "abc").is_empty());
        // Long runs (a 20 000-letter word) neither overflow the stack nor stall.
        let long = "q".repeat(20_000);
        assert_eq!(find("[a-z]@", &long).len(), 1);
        assert_eq!(find("q*q", &long).len(), 10_000);
        // A repeated group is bounded per match, and the matches still cover the run.
        let groups = find("(q)@", &long);
        assert!(groups.len() > 1);
        assert_eq!(groups.iter().map(String::len).sum::<usize>(), 20_000);
    }

    #[test]
    fn invalid_patterns_match_nothing() {
        for p in [
            "(ab", "ab)", "[ab", "a{2", "@a", "{2}", "a{3,1}", "[z-a]", "", "<@", "()",
        ] {
            assert!(Pattern::parse(p).is_none(), "{p}");
        }
    }

    #[test]
    fn groups_rearrange_the_replacement() {
        let t = "Smith John";
        let pat = Pattern::parse("(<*>) (<*>)").unwrap();
        let hits = pat.find_with_groups(t);
        assert_eq!(hits.len(), 1);
        let (range, groups) = &hits[0];
        assert_eq!(range, &(0..10));
        assert_eq!(expand_replacement("\\2 \\1", t, groups), "John Smith");
        assert_eq!(expand_replacement("a\\\\b\\9", t, groups), "a\\b");
    }

    #[test]
    fn runaway_patterns_stop() {
        let t = "a".repeat(5000) + "b";
        let pat = Pattern::parse("(a@)@c").unwrap();
        assert!(pat.find_all(&t).is_empty());
    }
}
