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
    fn contains(&self, c: char) -> bool {
        let hit = self.ranges.iter().any(|&(from, to)| from <= c && c <= to)
            || self.posix.iter().any(|&class| POSIX[class].1(&c));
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

impl Token {
    fn matches(&self, c: char) -> bool {
        match self {
            Token::Star => false,
            Token::Any => true,
            Token::Lit(letter) => *letter == c,
            Token::Class(class) => class.contains(c),
        }
    }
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

fn cut(s: &str, from_start: bool, hit: impl Fn(usize) -> bool) -> Option<usize> {
    let mut cuts = s.char_indices().map(|(i, _)| i).chain([s.len()]);
    if from_start {
        cuts.find(|&i| hit(i))
    } else {
        cuts.rfind(|&i| hit(i))
    }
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
                            Token::Class(class)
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
        Pattern { tokens }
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
                Some(token) if token.matches(c) => {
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

    pub fn match_prefix(&self, s: &str, longest: bool) -> Option<usize> {
        cut(s, !longest, |end| self.matches(&s[..end]))
    }

    pub fn match_suffix(&self, s: &str, longest: bool) -> Option<usize> {
        cut(s, longest, |begin| self.matches(&s[begin..]))
    }

    pub fn find(&self, s: &str, from: usize) -> Option<(usize, usize)> {
        let mut starts = (from..=s.len()).filter(|&i| s.is_char_boundary(i));
        starts.find_map(|start| {
            let end = self.match_prefix(&s[start..], true)?;
            Some((start, start + end))
        })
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
        let pattern = Pattern::compile(&[("a\\", true)]);
        yes(&pattern, "a\\");
        let empty: &[(&str, bool)] = &[];
        let pattern = Pattern::compile(empty);
        yes(&pattern, "");
        no(&pattern, "a");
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
