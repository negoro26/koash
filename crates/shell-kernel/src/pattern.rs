#[derive(Debug, Clone, PartialEq, Eq)]
enum Item {
    Char(char),
    Range(char, char),
    Posix(PosixClass),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PosixClass {
    Alpha,
    Digit,
    Alnum,
    Upper,
    Lower,
    Space,
    Punct,
    Xdigit,
    Blank,
    Cntrl,
    Print,
    Graph,
}

impl PosixClass {
    fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "alpha" => Self::Alpha,
            "digit" => Self::Digit,
            "alnum" => Self::Alnum,
            "upper" => Self::Upper,
            "lower" => Self::Lower,
            "space" => Self::Space,
            "punct" => Self::Punct,
            "xdigit" => Self::Xdigit,
            "blank" => Self::Blank,
            "cntrl" => Self::Cntrl,
            "print" => Self::Print,
            "graph" => Self::Graph,
            _ => return None,
        })
    }

    fn matches(self, c: char) -> bool {
        match self {
            Self::Alpha => c.is_ascii_alphabetic(),
            Self::Digit => c.is_ascii_digit(),
            Self::Alnum => c.is_ascii_alphanumeric(),
            Self::Upper => c.is_ascii_uppercase(),
            Self::Lower => c.is_ascii_lowercase(),
            Self::Space => matches!(c, ' ' | '\t' | '\n' | '\r' | '\u{b}' | '\u{c}'),
            Self::Punct => c.is_ascii_graphic() && !c.is_ascii_alphanumeric(),
            Self::Xdigit => c.is_ascii_hexdigit(),
            Self::Blank => c == ' ' || c == '\t',
            Self::Cntrl => c < ' ' || c == '\u{7f}',
            Self::Print => ('\u{20}'..='\u{7e}').contains(&c),
            Self::Graph => ('\u{21}'..='\u{7e}').contains(&c),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Class {
    negated: bool,
    items: Vec<Item>,
}

impl Class {
    fn contains(&self, c: char) -> bool {
        let hit = self.items.iter().any(|item| match item {
            Item::Char(member) => *member == c,
            Item::Range(from, to) => *from <= c && c <= *to,
            Item::Posix(class) => class.matches(c),
        });
        hit != self.negated
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Token {
    Star,
    Any,
    Lit(char),
    Class(Class),
}

fn token_matches(token: &Token, c: char) -> bool {
    match token {
        Token::Any => true,
        Token::Lit(letter) => *letter == c,
        Token::Class(class) => class.contains(c),
        Token::Star => false,
    }
}

fn posix_token(chars: &[char], start: usize) -> Option<(usize, Option<PosixClass>)> {
    let mut end = start + 2;
    while end < chars.len() && chars[end] != ':' {
        end += 1;
    }
    if chars.get(end) != Some(&':') || chars.get(end + 1) != Some(&']') {
        return None;
    }
    let name: String = chars[start + 2..end].iter().copied().collect();
    Some((end + 2, PosixClass::from_name(&name)))
}

fn escaped(chars: &[char], at: usize) -> Option<(char, usize)> {
    if chars.get(at) != Some(&'\\') {
        return None;
    }
    let next = *chars.get(at + 1)?;
    Some((next, 2))
}

fn parse_class(chars: &[char], start: usize) -> Option<(Class, usize)> {
    let mut i = start + 1;
    let mut negated = false;
    if matches!(chars.get(i), Some('!') | Some('^')) {
        negated = true;
        i += 1;
    }
    let mut items: Vec<Item> = Vec::new();
    if chars.get(i) == Some(&']') {
        items.push(Item::Char(']'));
        i += 1;
    }
    loop {
        match chars.get(i) {
            None => return None,
            Some(']') => {
                i += 1;
                break;
            }
            Some('[') if chars.get(i + 1) == Some(&':') => match posix_token(chars, i) {
                Some((next, class)) => {
                    if let Some(class) = class {
                        items.push(Item::Posix(class));
                    }
                    i = next;
                }
                None => return None,
            },
            Some(&c) => {
                let (member, taken) = escaped(chars, i).unwrap_or((c, 1));
                let dash = i + taken;
                let range_to = if chars.get(dash) == Some(&'-') {
                    chars.get(dash + 1).copied().filter(|&to| to != ']')
                } else {
                    None
                };
                match range_to {
                    Some(to) => {
                        items.push(Item::Range(member, to));
                        i = dash + 2;
                    }
                    None => {
                        items.push(Item::Char(member));
                        i += taken;
                    }
                }
            }
        }
    }
    Some((Class { negated, items }, i))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pattern {
    tokens: Vec<Token>,
}

impl Pattern {
    pub fn compile(segments: &[(&str, bool)]) -> Pattern {
        let mut tokens: Vec<Token> = Vec::new();
        for (text, quoted) in segments {
            if *quoted {
                tokens.extend(text.chars().map(Token::Lit));
                continue;
            }
            let chars: Vec<char> = text.chars().collect();
            let mut i = 0;
            while i < chars.len() {
                match chars[i] {
                    '*' => {
                        if !matches!(tokens.last(), Some(Token::Star)) {
                            tokens.push(Token::Star);
                        }
                        i += 1;
                    }
                    '?' => {
                        tokens.push(Token::Any);
                        i += 1;
                    }
                    '[' => match parse_class(&chars, i) {
                        Some((class, next)) => {
                            tokens.push(Token::Class(class));
                            i = next;
                        }
                        None => {
                            tokens.push(Token::Lit('['));
                            i += 1;
                        }
                    },
                    '\\' => match chars.get(i + 1) {
                        Some(&next) => {
                            tokens.push(Token::Lit(next));
                            i += 2;
                        }
                        None => {
                            tokens.push(Token::Lit('\\'));
                            i += 1;
                        }
                    },
                    c => {
                        tokens.push(Token::Lit(c));
                        i += 1;
                    }
                }
            }
        }
        Pattern { tokens }
    }

    pub fn is_literal(&self) -> bool {
        self.tokens
            .iter()
            .all(|token| matches!(token, Token::Lit(_)))
    }

    pub fn matches(&self, s: &str) -> bool {
        let tokens = &self.tokens;
        let mut p = 0;
        let mut si = 0;
        let mut star: Option<(usize, usize)> = None;
        loop {
            if si >= s.len() {
                return tokens[p..].iter().all(|token| matches!(token, Token::Star));
            }
            if p < tokens.len() {
                if let Token::Star = tokens[p] {
                    star = Some((p, si));
                    p += 1;
                    continue;
                }
                if let Some(c) = s[si..].chars().next()
                    && token_matches(&tokens[p], c)
                {
                    p += 1;
                    si += c.len_utf8();
                    continue;
                }
            }
            let Some((star_p, star_s)) = star else {
                return false;
            };
            let Some(c) = s[star_s..].chars().next() else {
                return false;
            };
            let next = star_s + c.len_utf8();
            star = Some((star_p, next));
            si = next;
            p = star_p + 1;
        }
    }

    pub fn match_prefix(&self, s: &str, longest: bool) -> Option<usize> {
        let mut found: Option<usize> = None;
        let mut pos = 0;
        loop {
            if self.matches(&s[..pos]) {
                if !longest {
                    return Some(pos);
                }
                found = Some(pos);
            }
            let Some(c) = s[pos..].chars().next() else {
                return found;
            };
            pos += c.len_utf8();
        }
    }

    pub fn match_suffix(&self, s: &str, longest: bool) -> Option<usize> {
        let mut found: Option<usize> = None;
        let mut pos = s.len();
        loop {
            if self.matches(&s[pos..]) {
                if !longest {
                    return Some(pos);
                }
                found = Some(pos);
            }
            if pos == 0 {
                return found;
            }
            let Some(c) = s[..pos].chars().next_back() else {
                return found;
            };
            pos -= c.len_utf8();
        }
    }

    pub fn find(&self, s: &str, from: usize) -> Option<(usize, usize)> {
        if from > s.len() {
            return None;
        }
        let mut start = from;
        while !s.is_char_boundary(start) {
            start += 1;
        }
        loop {
            if let Some(end) = self.match_prefix(&s[start..], true) {
                return Some((start, start + end));
            }
            let c = s[start..].chars().next()?;
            start += c.len_utf8();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::Pattern;

    fn pat(text: &str) -> Pattern {
        Pattern::compile(&[(text, false)])
    }

    fn yes(pattern: &Pattern, s: &str) {
        assert!(pattern.matches(s), "expected match: {s:?}");
    }

    fn no(pattern: &Pattern, s: &str) {
        assert!(!pattern.matches(s), "expected no match: {s:?}");
    }

    #[test]
    fn star_matches_empty_and_anything() {
        let pattern = pat("*");
        yes(&pattern, "");
        yes(&pattern, "/");
        yes(&pattern, "a/b/c");
        yes(&pattern, "everything else");
        let pattern = pat("a*b");
        yes(&pattern, "ab");
        yes(&pattern, "a/b");
        yes(&pattern, "axxxb");
        no(&pattern, "a");
        no(&pattern, "ba");
        no(&pattern, "");
    }

    #[test]
    fn qmark_matches_exactly_one_scalar() {
        let pattern = pat("a?c");
        yes(&pattern, "abc");
        yes(&pattern, "a c");
        no(&pattern, "ac");
        no(&pattern, "abbc");
        no(&pattern, "");
        let pattern = pat("???");
        yes(&pattern, "abc");
        no(&pattern, "ab");
    }

    #[test]
    fn bracket_sets_ranges_and_negation() {
        let pattern = pat("[abc]");
        yes(&pattern, "a");
        yes(&pattern, "b");
        yes(&pattern, "c");
        no(&pattern, "d");
        no(&pattern, "");
        let pattern = pat("[a-z]x");
        yes(&pattern, "qx");
        no(&pattern, "Qx");
        let pattern = pat("[!a]");
        yes(&pattern, "b");
        no(&pattern, "a");
        let pattern = pat("[^a]");
        yes(&pattern, "b");
        no(&pattern, "a");
        yes(&pat("[!]]"), "x");
        no(&pat("[!]]"), "]");
        yes(&pat("[]]x"), "]x");
        no(&pat("[]]x"), "ax");
        let pattern = pat("[a-]");
        yes(&pattern, "a");
        yes(&pattern, "-");
        no(&pattern, "b");
        yes(&pat("[-a]"), "-");
        yes(&pat("[-a]"), "a");
    }

    #[test]
    fn posix_classes() {
        let checks: &[(&str, &str, bool)] = &[
            ("[[:alpha:]]", "q", true),
            ("[[:alpha:]]", "1", false),
            ("[[:digit:]]", "7", true),
            ("[[:digit:]]", "a", false),
            ("[[:alnum:]]", "a", true),
            ("[[:alnum:]]", "7", true),
            ("[[:alnum:]]", "_", false),
            ("[[:upper:]]", "Q", true),
            ("[[:upper:]]", "q", false),
            ("[[:lower:]]", "q", true),
            ("[[:lower:]]", "Q", false),
            ("[[:space:]]", " ", true),
            ("[[:space:]]", "\t", true),
            ("[[:space:]]", "a", false),
            ("[[:punct:]]", ".", true),
            ("[[:punct:]]", "/", true),
            ("[[:punct:]]", "a", false),
            ("[[:xdigit:]]", "f", true),
            ("[[:xdigit:]]", "F", true),
            ("[[:xdigit:]]", "g", false),
            ("[[:blank:]]", " ", true),
            ("[[:blank:]]", "\t", true),
            ("[[:blank:]]", "\n", false),
            ("[[:cntrl:]]", "\n", true),
            ("[[:cntrl:]]", " ", false),
            ("[[:print:]]", " ", true),
            ("[[:print:]]", "~", true),
            ("[[:print:]]", "\n", false),
            ("[[:graph:]]", "!", true),
            ("[[:graph:]]", " ", false),
            ("[x[:digit:]y]", "5", true),
            ("[x[:digit:]y]", "x", true),
            ("[x[:digit:]y]", "z", false),
        ];
        for &(pattern, subject, want) in checks {
            assert_eq!(
                pat(pattern).matches(subject),
                want,
                "pattern {pattern:?} vs {subject:?}"
            );
        }
    }

    #[test]
    fn backslash_escapes_in_unquoted_text() {
        let pattern = pat(r"a\*b");
        yes(&pattern, "a*b");
        no(&pattern, "axb");
        assert!(pattern.is_literal());
        let pattern = pat("a\\");
        yes(&pattern, "a\\");
        no(&pattern, "a");
        yes(&pat(r"\["), "[");
        no(&pat(r"\["), "x");
    }

    #[test]
    fn backslash_inside_brackets() {
        yes(&pat(r"[\]]"), "]");
        no(&pat(r"[\]]"), "a");
        let pattern = pat(r"[a\]b]");
        yes(&pattern, "a");
        yes(&pattern, "]");
        yes(&pattern, "b");
        no(&pattern, "c");
        no(&pattern, "ab]");
    }

    #[test]
    fn unterminated_bracket_is_literal() {
        let pattern = pat("[abc");
        yes(&pattern, "[abc");
        no(&pattern, "[ab");
        assert!(pattern.is_literal());
        let pattern = pat("[!]");
        yes(&pattern, "[!]");
        no(&pattern, "x");
    }

    #[test]
    fn quoted_segments_match_literally() {
        let pattern = Pattern::compile(&[("a", false), ("*", true), ("b", false)]);
        yes(&pattern, "a*b");
        no(&pattern, "ab");
        no(&pattern, "axb");
        let pattern = Pattern::compile(&[("*", true)]);
        yes(&pattern, "*");
        no(&pattern, "");
        no(&pattern, "anything");
        let pattern = Pattern::compile(&[("?", true), ("[a-z]", true)]);
        yes(&pattern, "?[a-z]");
        assert!(pattern.is_literal());
        let pattern = Pattern::compile(&[("a\\", true)]);
        yes(&pattern, "a\\");
        let empty: &[(&str, bool)] = &[];
        let pattern = Pattern::compile(empty);
        yes(&pattern, "");
        no(&pattern, "a");
        assert!(pattern.is_literal());
    }

    #[test]
    fn empty_pattern_matches_only_empty() {
        let pattern = pat("");
        yes(&pattern, "");
        no(&pattern, "a");
    }

    #[test]
    fn trim_prefix_shortest_and_longest() {
        let s = "a/b/c";
        let pattern = pat("*/");
        assert_eq!(pattern.match_prefix(s, false), Some(2));
        assert_eq!(pattern.match_prefix(s, true), Some(4));
        let pattern = pat("a*");
        assert_eq!(pattern.match_prefix(s, false), Some(1));
        assert_eq!(pattern.match_prefix(s, true), Some(5));
        let pattern = pat("zzz");
        assert_eq!(pattern.match_prefix(s, false), None);
        assert_eq!(pattern.match_prefix(s, true), None);
    }

    #[test]
    fn trim_suffix_shortest_and_longest() {
        let s = "a/b/c";
        let pattern = pat("/*");
        assert_eq!(pattern.match_suffix(s, false), Some(3));
        assert_eq!(pattern.match_suffix(s, true), Some(1));
        let pattern = pat("c");
        assert_eq!(pattern.match_suffix(s, false), Some(4));
        assert_eq!(pattern.match_suffix(s, true), Some(4));
        let pattern = pat("*c");
        assert_eq!(pattern.match_suffix(s, false), Some(4));
        assert_eq!(pattern.match_suffix(s, true), Some(0));
    }

    #[test]
    fn find_leftmost_longest_match() {
        let pattern = pat("b");
        assert_eq!(pattern.find("abracadabra", 0), Some((1, 2)));
        assert_eq!(pattern.find("abracadabra", 2), Some((8, 9)));
        assert_eq!(pattern.find("abracadabra", 9), None);
        let pattern = pat("a*");
        assert_eq!(pattern.find("abcabc", 0), Some((0, 6)));
        let pattern = pat("b*");
        assert_eq!(pattern.find("abab", 0), Some((1, 4)));
        let pattern = pat("z");
        assert_eq!(pattern.find("abc", 0), None);
        assert_eq!(pattern.find("abc", 4), None);
    }

    #[test]
    fn unicode_scalars() {
        let pattern = pat("a?c");
        yes(&pattern, "a\u{e9}c");
        no(&pattern, "ac");
        let pattern = pat("???");
        yes(&pattern, "\u{65e5}\u{672c}\u{8a9e}");
        no(&pattern, "\u{65e5}\u{672c}");
        let pattern = pat("[\u{e9}-\u{ff}]");
        yes(&pattern, "\u{ff}");
        yes(&pattern, "\u{e9}");
        no(&pattern, "a");
        let pattern = pat("*\u{e9}*");
        yes(&pattern, "xx\u{e9}yy");
        let pattern = pat("a?c");
        assert_eq!(pattern.find("xa\u{e9}cy", 0), Some((1, 5)));
        assert_eq!(pattern.find("a\u{e9}c", 2), None);
        let pattern = pat("?");
        assert_eq!(pattern.find("a\u{e9}c", 2), Some((3, 4)));
    }

    #[test]
    fn many_stars_stay_fast() {
        let s = "a".repeat(5_000);
        let pattern = pat("*a*a*a*a*a*a*a*a*b");
        let started = Instant::now();
        let matched = pattern.matches(&s);
        let elapsed = started.elapsed();
        assert!(!matched);
        assert!(elapsed.as_millis() < 50, "matches took {elapsed:?}");
    }
}
