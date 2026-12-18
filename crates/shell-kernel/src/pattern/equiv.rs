#![expect(
    clippy::disallowed_methods,
    reason = "test fixtures are built in private temp dirs and helper programs are spawned directly"
)]
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};

use super::{POSIX, Pattern, Token};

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
}

const PIECES: &[&str] = &[
    "a",
    "b",
    "c",
    "\u{e9}",
    "*",
    "*",
    "?",
    "?",
    "[",
    "]",
    "!",
    "^",
    "-",
    "\\",
    "[a-c]",
    "[!a]",
    "[^b]",
    "[[:alpha:]]",
    "[b-]",
    "[]a]",
    "[\u{e9}-\u{ff}]",
];

const LETTERS: &[char] = &[
    'a', 'b', 'c', 'a', 'b', '\u{e9}', '-', ']', '!', '\\', '[', 'A', '1', ' ', '\u{65e5}',
];

const FOLD_PIECES: &[&str] = &[
    "A",
    "B",
    "\u{c9}",
    "\u{df}",
    "\u{1e9e}",
    "\u{3c3}",
    "\u{3c2}",
    "[A-C]",
    "[!A]",
    "[[:upper:]]",
    "[[:lower:]]",
    "[\u{c9}-\u{d6}]",
];

const FOLD_LETTERS: &[char] = &[
    'B', 'C', 'b', 'a', 'A', '\u{c9}', '\u{df}', '\u{1e9e}', '\u{130}', 'i', '\u{3a3}', '\u{3c3}',
    '\u{3c2}',
];

struct Alphabet {
    pieces: Vec<&'static str>,
    letters: Vec<char>,
    fold: bool,
}

impl Alphabet {
    fn plain() -> Alphabet {
        Alphabet {
            pieces: PIECES.to_vec(),
            letters: LETTERS.to_vec(),
            fold: false,
        }
    }

    fn folded() -> Alphabet {
        Alphabet {
            pieces: PIECES.iter().chain(FOLD_PIECES).copied().collect(),
            letters: LETTERS.iter().chain(FOLD_LETTERS).copied().collect(),
            fold: true,
        }
    }
}

struct Case {
    segments: Vec<(String, bool)>,
    subject: String,
    starts: Vec<usize>,
    fold: bool,
}

impl Case {
    fn random(rng: &mut Rng, alphabet: &Alphabet) -> Case {
        let segments = (0..1 + rng.below(3))
            .map(|_| {
                let text: String = (0..rng.below(5))
                    .map(|_| alphabet.pieces[rng.below(alphabet.pieces.len())])
                    .collect();
                (text, rng.below(4) == 0)
            })
            .collect();
        let long = rng.below(128) == 0;
        let len = rng.below(if long { 24 } else { 8 });
        let subject: String = (0..len)
            .map(|_| alphabet.letters[rng.below(alphabet.letters.len())])
            .collect();
        let starts = (0..2).map(|_| rng.below(subject.len() + 3)).collect();
        Case {
            segments,
            subject,
            starts,
            fold: alphabet.fold,
        }
    }

    fn pattern(&self) -> Pattern {
        self.pattern_with(self.fold)
    }

    fn pattern_with(&self, fold: bool) -> Pattern {
        let segments: Vec<(&str, bool)> = self
            .segments
            .iter()
            .map(|(text, quoted)| (text.as_str(), *quoted))
            .collect();
        Pattern::compile(&segments).folded(fold)
    }
}

fn show(offset: Option<usize>) -> String {
    offset.map_or("-".to_string(), |n| n.to_string())
}

fn show_pair(pair: Option<(usize, usize)>) -> String {
    pair.map_or("-".to_string(), |(a, b)| format!("{a} {b}"))
}

fn tokens_text(pattern: &Pattern, universe: &[char]) -> String {
    let words: Vec<String> = pattern
        .tokens
        .iter()
        .map(|token| match token {
            Token::Star => "S".to_string(),
            Token::Any => "A".to_string(),
            token @ (Token::Lit(_) | Token::Class(_)) if pattern.fold => {
                let ranges: Vec<String> = universe
                    .iter()
                    .filter(|&&c| pattern.accepts(*token, c))
                    .map(|&c| format!("{0}-{0}", c as u32))
                    .collect();
                format!("C0:{}", ranges.join(","))
            }
            Token::Lit(c) => format!("L{}", *c as u32),
            Token::Class(index) => {
                let class = &pattern.classes[*index];
                let mut ranges: Vec<String> = class
                    .ranges
                    .iter()
                    .map(|&(from, to)| format!("{}-{}", from as u32, to as u32))
                    .collect();
                for code in 0u8..128 {
                    let c = char::from(code);
                    if class.posix.iter().any(|&p| POSIX[p].1(&c)) {
                        ranges.push(format!("{code}-{code}"));
                    }
                }
                format!("C{}:{}", u8::from(class.negated), ranges.join(","))
            }
        })
        .collect();
    words.join(" ")
}

fn subject_text(subject: &str) -> String {
    let codes: Vec<String> = subject.chars().map(|c| (c as u32).to_string()).collect();
    codes.join(" ")
}

fn check(case: &Case) {
    let pattern = case.pattern();
    let s = case.subject.as_str();
    let ctx = format!("{:?} vs {s:?}", case.segments);
    let matched = pattern.matches(s);
    assert_eq!(matched, pattern.spec_relation(s), "matches {ctx}");
    for longest in [false, true] {
        assert_eq!(
            pattern.nfa_prefix(s, longest),
            pattern.spec_prefix(s, longest),
            "nfa prefix longest={longest} {ctx}"
        );
        assert_eq!(
            pattern.nfa_suffix(s, longest),
            pattern.spec_suffix(s, longest),
            "nfa suffix longest={longest} {ctx}"
        );
        assert_eq!(
            pattern.match_prefix(s, longest),
            pattern.spec_prefix(s, longest),
            "prefix longest={longest} {ctx}"
        );
        assert_eq!(
            pattern.match_suffix(s, longest),
            pattern.spec_suffix(s, longest),
            "suffix longest={longest} {ctx}"
        );
    }
    let from = case.starts[0];
    assert_eq!(
        pattern.find(s, from),
        pattern.spec_find(s, from),
        "find from={from} {ctx}"
    );
}

fn pairs_from_env(var: &str, default: usize) -> usize {
    std::env::var(var)
        .ok()
        .and_then(|n| n.parse().ok())
        .unwrap_or(default)
}

#[test]
fn fast_equals_spec_on_random_pairs() {
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    let alphabet = Alphabet::plain();
    for _ in 0..pairs_from_env("KOA_PAIRS", 100_000) {
        check(&Case::random(&mut rng, &alphabet));
    }
}

#[test]
fn folded_fast_equals_spec_on_random_pairs() {
    let mut rng = Rng(0x51ed_270b_cafe_f00d);
    let alphabet = Alphabet::folded();
    let pairs = pairs_from_env("KOA_PAIRS", 100_000) / 2;
    let mut folding_mattered = 0;
    for _ in 0..pairs {
        let case = Case::random(&mut rng, &alphabet);
        check(&case);
        let s = case.subject.as_str();
        folding_mattered +=
            usize::from(case.pattern().matches(s) != case.pattern_with(false).matches(s));
    }
    assert!(
        folding_mattered * 1000 > pairs,
        "folding changed only {folding_mattered} of {pairs} results; the fold alphabet no longer exercises it"
    );
}

fn enqueue(case: &Case, universe: &[char], requests: &mut Vec<String>, expected: &mut Vec<String>) {
    let pattern = case.pattern();
    let s = case.subject.as_str();
    let head = format!("{}\t{}", tokens_text(&pattern, universe), subject_text(s));
    let mut push = |op: &str, arg: usize, want: String| {
        let (tokens, subject) = head.split_once('\t').unwrap_or_default();
        requests.push(format!("{op}\t{tokens}\t{subject}\t{arg}"));
        expected.push(want);
    };
    push("m", 0, u8::from(pattern.matches(s)).to_string());
    push("ps", 0, show(pattern.match_prefix(s, false)));
    push("pl", 0, show(pattern.match_prefix(s, true)));
    push("ss", 0, show(pattern.match_suffix(s, false)));
    push("sl", 0, show(pattern.match_suffix(s, true)));
    for &from in &case.starts {
        push("f", from, show_pair(pattern.find(s, from)));
    }
}

#[test]
fn lean_reference_agrees_when_available() {
    let Ok(binary) = std::env::var("KOA_LEAN_REF") else {
        return;
    };
    let pairs = pairs_from_env("KOA_LEAN_PAIRS", 200_000);
    let mut requests = Vec::new();
    let mut expected = Vec::new();
    let mut rng = Rng(0x2545_f491_4f6c_dd1d);
    let plain = Alphabet::plain();
    for _ in 0..pairs {
        let case = Case::random(&mut rng, &plain);
        enqueue(&case, &plain.letters, &mut requests, &mut expected);
    }
    let mut rng = Rng(0x7a3c_91e5_0b6d_42f1);
    let folded = Alphabet::folded();
    for _ in 0..pairs / 2 {
        let case = Case::random(&mut rng, &folded);
        enqueue(&case, &folded.letters, &mut requests, &mut expected);
    }
    let mut child = Command::new(binary)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("spawn lean reference");
    let stdin = child.stdin.take().expect("stdin");
    let stdout = child.stdout.take().expect("stdout");
    let sent = &requests;
    let answers: Vec<String> = std::thread::scope(|scope| {
        scope.spawn(move || {
            let mut stdin = stdin;
            for line in sent {
                writeln!(stdin, "{line}").expect("write request");
            }
        });
        BufReader::new(stdout)
            .lines()
            .map(|line| line.expect("read answer"))
            .collect()
    });
    assert!(child.wait().expect("wait").success());
    assert_eq!(answers.len(), expected.len());
    for (n, (got, want)) in answers.iter().zip(&expected).enumerate() {
        assert_eq!(got, want, "request {n}: {}", requests[n]);
    }
}

fn matches_with(text: &str, subject: &str, fold: bool) -> bool {
    Pattern::compile(&[(text, false)])
        .folded(fold)
        .matches(subject)
}

#[test]
fn fold_agrees_with_bash_nocasematch_where_koa_matches_it() {
    let rows: &[(&str, &str, bool, bool)] = &[
        ("a", "A", true, false),
        ("A", "a", true, false),
        ("\u{e9}", "\u{c9}", true, false),
        ("\u{df}", "\u{1e9e}", true, false),
        ("\u{3c3}", "\u{3c2}", false, false),
        ("\u{3a3}", "\u{3c3}", true, false),
        ("\u{130}", "i", false, false),
        ("[a-c]", "B", true, false),
        ("[A-C]", "b", true, false),
        ("[!a]", "A", false, true),
        ("[^A]", "a", false, true),
        ("[b-c]", "A", false, false),
        ("a*", "AB", true, false),
        ("?B", "xb", true, false),
        ("[[:upper:]]", "A", true, true),
        ("[[:lower:]]", "a", true, true),
        ("[\u{e9}-\u{f6}]", "\u{c9}", true, false),
    ];
    for &(pattern, subject, folded, plain) in rows {
        assert_eq!(
            matches_with(pattern, subject, true),
            folded,
            "folded {pattern:?} vs {subject:?}"
        );
        assert_eq!(
            matches_with(pattern, subject, false),
            plain,
            "plain {pattern:?} vs {subject:?}"
        );
    }
}

#[test]
#[ignore = "open: bash's nocasematch folds literals and ranges but tests [[:upper:]] and [[:lower:]] on the character as written; Class::contains folds POSIX classes too"]
fn fold_leaves_posix_classes_unfolded_like_bash() {
    assert!(!matches_with("[[:upper:]]", "a", true));
    assert!(!matches_with("[[:lower:]]", "A", true));
    assert!(matches_with("[^[:upper:]]", "a", true));
    assert!(matches_with("[^[:lower:]]", "A", true));
}
