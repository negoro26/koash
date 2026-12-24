use super::Matcher;
use std::time::{Duration, Instant};

fn matcher(text: &str) -> Matcher {
    Matcher::compile(&[(text, false)], true, false)
}

enum Node {
    Char(char),
    Any,
    Star,
    Group(char, Vec<Vec<Node>>),
}

fn sequence(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) -> Vec<Node> {
    let mut nodes = Vec::new();
    while let Some(&c) = chars.peek() {
        if matches!(c, '|' | ')') {
            break;
        }
        chars.next();
        if "?*+@!".contains(c) && chars.next_if_eq(&'(').is_some() {
            let mut bodies = vec![sequence(chars)];
            while chars.next() == Some('|') {
                bodies.push(sequence(chars));
            }
            nodes.push(Node::Group(c, bodies));
            continue;
        }
        nodes.push(match c {
            '*' => Node::Star,
            '?' => Node::Any,
            c => Node::Char(c),
        });
    }
    nodes
}

fn whole(nodes: &[Node], s: &[char]) -> bool {
    let Some((first, rest)) = nodes.split_first() else {
        return s.is_empty();
    };
    let splits = |least: usize, head: &dyn Fn(&[char]) -> bool| {
        (least..=s.len()).any(|at| head(&s[..at]) && whole(rest, &s[at..]))
    };
    match first {
        Node::Char(c) => s.first() == Some(c) && whole(rest, &s[1..]),
        Node::Any => !s.is_empty() && whole(rest, &s[1..]),
        Node::Star => splits(0, &|_| true),
        Node::Group(kind, bodies) => {
            let one = |part: &[char]| bodies.iter().any(|body| whole(body, part));
            match kind {
                '?' => splits(0, &|part| part.is_empty() || one(part)),
                '@' => splits(0, &one),
                '!' => splits(0, &|part| !one(part)),
                '*' => splits(0, &|part| part.is_empty() || repeats(&one, part)),
                _ => splits(0, &|part| repeats(&one, part)),
            }
        }
    }
}

fn repeats(one: &dyn Fn(&[char]) -> bool, s: &[char]) -> bool {
    one(s) || (1..s.len()).any(|at| one(&s[..at]) && repeats(one, &s[at..]))
}

const PIECES: [&str; 17] = [
    "",
    "a",
    "b",
    "*",
    "?",
    "?(a)",
    "*(ab|b)",
    "+(a|)",
    "@(a|ab)",
    "!(a)",
    "!(a*|b)",
    "!()",
    "!(!(b))",
    "+(!(a))",
    "@(a!(b)|?)",
    "!(*(a)b)",
    "*(+(a)|b)",
];

fn subjects() -> Vec<String> {
    let mut all = vec![String::new()];
    let mut last = all.clone();
    for _ in 0..4 {
        last = last
            .iter()
            .flat_map(|s| ["a", "b"].map(|c| format!("{s}{c}")))
            .collect();
        all.extend(last.iter().cloned());
    }
    all
}

#[test]
fn agrees_with_the_definition_on_every_small_input() {
    let subjects = subjects();
    for (left, right) in PIECES.iter().flat_map(|l| PIECES.map(|r| (*l, r))) {
        let text = format!("{left}{right}");
        let nodes = sequence(&mut text.chars().peekable());
        let pattern = matcher(&text);
        for s in &subjects {
            let chars: Vec<char> = s.chars().collect();
            let spans = |from: usize, to: usize| whole(&nodes, &chars[from..to]);
            let n = chars.len();
            assert_eq!(pattern.matches(s), spans(0, n), "{text:?} on {s:?}");
            for longest in [false, true] {
                let mut ends: Vec<usize> = (0..=n).filter(|&end| spans(0, end)).collect();
                let mut begins: Vec<usize> = (0..=n).filter(|&at| spans(at, n)).collect();
                if longest {
                    ends.reverse();
                } else {
                    begins.reverse();
                }
                assert_eq!(
                    pattern.match_prefix(s, longest),
                    ends.first().copied(),
                    "prefix of {s:?} by {text:?}, longest {longest}"
                );
                assert_eq!(
                    pattern.match_suffix(s, longest),
                    begins.first().copied(),
                    "suffix of {s:?} by {text:?}, longest {longest}"
                );
            }
            let mut finder = pattern.finder(s);
            for from in 0..=n {
                let found = (from..=n)
                    .find_map(|at| (at..=n).rev().find(|&to| spans(at, to)).map(|to| (at, to)));
                assert_eq!(finder.find(from), found, "{text:?} in {s:?} from {from}");
            }
        }
    }
}

#[test]
fn repeated_and_nested_groups_stay_fast_on_long_subjects() {
    let run = "a".repeat(2000);
    let subject = format!("{run}b");
    let started = Instant::now();
    for text in [
        "+(a|aa)",
        "*(*(a|aa)|+(a))",
        "+(+(a)|!(b*))c",
        "*!(*)!(a)",
        "+(*a|a*)c",
        "!(!(+(a|aa)))",
    ] {
        assert!(!matcher(text).matches(&subject), "{text}");
    }
    assert_eq!(matcher("+(a|aa)").match_prefix(&subject, true), Some(2000));
    assert_eq!(matcher("+(a|aa)b").match_suffix(&subject, true), Some(0));
    assert!(started.elapsed() < Duration::from_secs(2));
}

#[test]
fn deep_nesting_does_not_use_the_stack() {
    let depth = 20_000;
    let text = format!("{}a{}", "!(".repeat(depth), ")".repeat(depth));
    assert!(matcher(&text).matches("a"));
    assert!(!matcher(&text).matches("b"));
}
