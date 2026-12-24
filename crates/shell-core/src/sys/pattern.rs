mod extended;

pub use extended::{Matcher, opens_group};

type CharTest = fn(&char) -> bool;

const POSIX: [(&str, CharTest); 12] = [
    ("alpha", char::is_ascii_alphabetic),
    ("digit", char::is_ascii_digit),
    ("alnum", char::is_ascii_alphanumeric),
    ("upper", char::is_ascii_uppercase),
    ("lower", char::is_ascii_lowercase),
    ("space", |c| {
        matches!(c, ' ' | '\t' | '\n' | '\r' | '\u{b}' | '\u{c}')
    }),
    ("punct", char::is_ascii_punctuation),
    ("xdigit", char::is_ascii_hexdigit),
    ("blank", |c| matches!(c, ' ' | '\t')),
    ("cntrl", char::is_ascii_control),
    ("print", |c| (' '..='~').contains(c)),
    ("graph", char::is_ascii_graphic),
];

#[derive(Debug, Clone, PartialEq, Eq)]
struct Class {
    negated: bool,
    ranges: Vec<(char, char)>,
    posix: Vec<usize>,
}

impl Class {
    fn spans(&self, c: char) -> bool {
        self.ranges.iter().any(|&(from, to)| from <= c && c <= to)
    }

    fn contains(&self, c: char, fold: bool) -> bool {
        let hit = self.spans(c)
            || self.posix.iter().any(|&class| POSIX[class].1(&c))
            || (fold
                && (c.to_lowercase().any(|l| self.spans(l))
                    || c.to_uppercase().any(|u| self.spans(u))));
        hit != self.negated
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Token {
    Star,
    Any,
    Lit(char),
    Class(usize),
}

fn parse_class(chars: &[char], start: usize) -> Option<(Class, usize)> {
    let mut i = start + 1;
    let negated = matches!(chars.get(i), Some('!' | '^'));
    i += usize::from(negated);
    let mut class = Class {
        negated,
        ranges: Vec::new(),
        posix: Vec::new(),
    };
    let mut first = true;
    loop {
        let c = *chars.get(i)?;
        if c == ']' && !first {
            return Some((class, i + 1));
        }
        first = false;
        if c == '[' && chars.get(i + 1) == Some(&':') {
            let end = i + 2 + chars[i + 2..].iter().position(|&c| c == ':')?;
            if chars.get(end + 1) != Some(&']') {
                return None;
            }
            let name: String = chars[i + 2..end].iter().collect();
            class
                .posix
                .extend(POSIX.iter().position(|(known, _)| *known == name));
            i = end + 2;
            continue;
        }
        let (member, taken) = match chars.get(i + 1) {
            Some(&escaped) if c == '\\' => (escaped, 2),
            _ => (c, 1),
        };
        let to = match (chars.get(i + taken), chars.get(i + taken + 1)) {
            (Some('-'), Some(&to)) if to != ']' => Some(to),
            _ => None,
        };
        class.ranges.push((member, to.unwrap_or(member)));
        i += taken + 2 * usize::from(to.is_some());
    }
}

const PROBE: usize = 16;

fn probe(s: &str, ascending: bool, hit: impl Fn(usize) -> bool) -> Option<usize> {
    let starts = s.char_indices().map(|(i, _)| i);
    if ascending {
        starts.chain([s.len()]).take(PROBE).find(|&i| hit(i))
    } else {
        [s.len()]
            .into_iter()
            .chain(starts.rev())
            .take(PROBE)
            .find(|&i| hit(i))
    }
}

struct Frontier {
    live: Vec<usize>,
    tag: Vec<usize>,
}

impl Frontier {
    fn new(states: usize) -> Frontier {
        Frontier {
            live: Vec::with_capacity(states),
            tag: vec![usize::MAX; states],
        }
    }

    fn insert(&mut self, state: usize, tag: usize) {
        if self.tag[state] == usize::MAX {
            self.live.push(state);
        }
        self.tag[state] = self.tag[state].min(tag);
    }

    fn tag_of(&self, state: usize) -> Option<usize> {
        Some(self.tag[state]).filter(|&tag| tag != usize::MAX)
    }

    fn clear(&mut self) {
        for &state in &self.live {
            self.tag[state] = usize::MAX;
        }
        self.live.clear();
    }

    fn retain_upto(&mut self, bound: usize) {
        let tags = &mut self.tag;
        self.live.retain(|&state| {
            let keep = tags[state] <= bound;
            if !keep {
                tags[state] = usize::MAX;
            }
            keep
        });
    }
}

struct Walk<'a> {
    pattern: &'a Pattern,
    reverse: bool,
}

impl Walk<'_> {
    fn token(&self, state: usize) -> Option<Token> {
        let tokens = &self.pattern.tokens;
        if self.reverse {
            let last = tokens.len().checked_sub(state + 1)?;
            tokens.get(last).copied()
        } else {
            tokens.get(state).copied()
        }
    }

    fn close(&self, out: &mut Frontier, mut state: usize, tag: usize) {
        loop {
            out.insert(state, tag);
            if !matches!(self.token(state), Some(Token::Star)) {
                return;
            }
            state += 1;
        }
    }

    fn step(&self, from: &Frontier, c: char, to: &mut Frontier) {
        to.clear();
        for &state in &from.live {
            let tag = from.tag[state];
            match self.token(state) {
                Some(Token::Star) => self.close(to, state, tag),
                Some(token) if self.pattern.accepts(token, c) => self.close(to, state + 1, tag),
                _ => {}
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pattern {
    tokens: Vec<Token>,
    classes: Vec<Class>,
    fold: bool,
}

impl Pattern {
    pub fn compile(segments: &[(&str, bool)]) -> Pattern {
        let mut tokens: Vec<Token> = Vec::new();
        let mut classes: Vec<Class> = Vec::new();
        for (text, quoted) in segments {
            if *quoted {
                tokens.extend(text.chars().map(Token::Lit));
                continue;
            }
            let chars: Vec<char> = text.chars().collect();
            let mut i = 0;
            while i < chars.len() {
                let mut taken = 1;
                let token = match chars[i] {
                    '*' if matches!(tokens.last(), Some(Token::Star)) => {
                        i += 1;
                        continue;
                    }
                    '*' => Token::Star,
                    '?' => Token::Any,
                    '[' => match parse_class(&chars, i) {
                        Some((class, next)) => {
                            taken = next - i;
                            classes.push(class);
                            Token::Class(classes.len() - 1)
                        }
                        None => Token::Lit('['),
                    },
                    '\\' if i + 1 < chars.len() => {
                        taken = 2;
                        Token::Lit(chars[i + 1])
                    }
                    c => Token::Lit(c),
                };
                tokens.push(token);
                i += taken;
            }
        }
        Pattern {
            tokens,
            classes,
            fold: false,
        }
    }

    pub fn folded(mut self, fold: bool) -> Pattern {
        self.fold = fold;
        self
    }

    fn accepts(&self, token: Token, c: char) -> bool {
        match token {
            Token::Star => false,
            Token::Any => true,
            Token::Lit(letter) => {
                letter == c || (self.fold && letter.to_lowercase().eq(c.to_lowercase()))
            }
            Token::Class(class) => self.classes[class].contains(c, self.fold),
        }
    }

    pub fn matches(&self, s: &str) -> bool {
        let tokens = &self.tokens;
        let (mut p, mut si) = (0, 0);
        let mut star: Option<(usize, usize)> = None;
        loop {
            let Some(c) = s[si..].chars().next() else {
                return tokens[p..].iter().all(|token| matches!(token, Token::Star));
            };
            match tokens.get(p) {
                Some(Token::Star) => {
                    star = Some((p, si));
                    p += 1;
                    continue;
                }
                Some(&token) if self.accepts(token, c) => {
                    p += 1;
                    si += c.len_utf8();
                    continue;
                }
                _ => {}
            }
            let Some((star_p, star_s)) = star else {
                return false;
            };
            si = star_s + s[star_s..].chars().next().map_or(0, char::len_utf8);
            star = Some((star_p, si));
            p = star_p + 1;
        }
    }

    fn scan(
        &self,
        reverse: bool,
        mut chars: impl Iterator<Item = (usize, char)>,
        origin: usize,
        longest: bool,
    ) -> Option<usize> {
        let walk = Walk {
            pattern: self,
            reverse,
        };
        let accept = self.tokens.len();
        let mut cur = Frontier::new(accept + 1);
        let mut next = Frontier::new(accept + 1);
        walk.close(&mut cur, 0, 0);
        let mut at = origin;
        let mut best = None;
        loop {
            if cur.tag_of(accept).is_some() {
                best = Some(at);
                if !longest {
                    return best;
                }
            }
            if cur.live.is_empty() {
                return best;
            }
            let Some((offset, c)) = chars.next() else {
                return best;
            };
            walk.step(&cur, c, &mut next);
            std::mem::swap(&mut cur, &mut next);
            at = offset;
        }
    }

    fn nfa_prefix(&self, s: &str, longest: bool) -> Option<usize> {
        let chars = s.char_indices().map(|(i, c)| (i + c.len_utf8(), c));
        self.scan(false, chars, 0, longest)
    }

    fn nfa_suffix(&self, s: &str, longest: bool) -> Option<usize> {
        self.scan(true, s.char_indices().rev(), s.len(), longest)
    }

    pub fn match_prefix(&self, s: &str, longest: bool) -> Option<usize> {
        probe(s, !longest, |end| self.matches(&s[..end])).or_else(|| self.nfa_prefix(s, longest))
    }

    pub fn match_suffix(&self, s: &str, longest: bool) -> Option<usize> {
        probe(s, longest, |begin| self.matches(&s[begin..])).or_else(|| self.nfa_suffix(s, longest))
    }

    pub fn find(&self, s: &str, from: usize) -> Option<(usize, usize)> {
        let mut at = from;
        if at > s.len() {
            return None;
        }
        while !s.is_char_boundary(at) {
            at += 1;
        }
        let walk = Walk {
            pattern: self,
            reverse: false,
        };
        let accept = self.tokens.len();
        let mut cur = Frontier::new(accept + 1);
        let mut next = Frontier::new(accept + 1);
        let mut best: Option<(usize, usize)> = None;
        let origin = at;
        let mut chars = s[origin..]
            .char_indices()
            .map(|(i, c)| (origin + i + c.len_utf8(), c));
        loop {
            if best.is_none() {
                walk.close(&mut cur, 0, at);
            }
            if let Some(tag) = cur.tag_of(accept)
                && best.is_none_or(|(first, _)| tag <= first)
            {
                best = Some((tag, at));
            }
            if let Some((first, _)) = best {
                cur.retain_upto(first);
            }
            if cur.live.is_empty() {
                return best;
            }
            let Some((offset, c)) = chars.next() else {
                return best;
            };
            walk.step(&cur, c, &mut next);
            std::mem::swap(&mut cur, &mut next);
            at = offset;
        }
    }
}

#[cfg(test)]
#[path = "../../tests/unit/sys/pattern/matching.rs"]
mod tests;

#[cfg(test)]
#[path = "../../tests/unit/sys/pattern/spec.rs"]
mod spec;

#[cfg(test)]
#[path = "../../tests/unit/sys/pattern/equiv.rs"]
mod equiv;
