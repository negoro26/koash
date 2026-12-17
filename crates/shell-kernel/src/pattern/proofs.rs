use super::{Class, Pattern, Token};

const LETTERS: [char; 3] = ['a', 'b', '\u{e9}'];

fn any_token() -> Token {
    match kani::any::<u8>() % 7 {
        0 => Token::Star,
        1 => Token::Any,
        2 => Token::Lit('a'),
        3 => Token::Lit('b'),
        4 => Token::Lit('\u{e9}'),
        5 => Token::Class(0),
        _ => Token::Class(1),
    }
}

fn any_pattern<const TOKENS: usize>() -> Pattern {
    let mut tokens = Vec::new();
    for _ in 0..TOKENS {
        tokens.push(any_token());
    }
    let classes = vec![
        Class {
            negated: false,
            ranges: vec![('a', 'b')],
            posix: Vec::new(),
        },
        Class {
            negated: true,
            ranges: vec![('a', 'a')],
            posix: Vec::new(),
        },
    ];
    Pattern { tokens, classes }
}

fn any_subject<const CHARS: usize>() -> String {
    let mut subject = String::new();
    for _ in 0..CHARS {
        subject.push(LETTERS[usize::from(kani::any::<u8>() % 3)]);
    }
    subject
}

fn prefix<const TOKENS: usize, const CHARS: usize>() {
    let pattern = any_pattern::<TOKENS>();
    let subject = any_subject::<CHARS>();
    let longest: bool = kani::any();
    assert_eq!(
        pattern.match_prefix(&subject, longest),
        pattern.spec_prefix(&subject, longest)
    );
}

fn suffix<const TOKENS: usize, const CHARS: usize>() {
    let pattern = any_pattern::<TOKENS>();
    let subject = any_subject::<CHARS>();
    let longest: bool = kani::any();
    assert_eq!(
        pattern.match_suffix(&subject, longest),
        pattern.spec_suffix(&subject, longest)
    );
}

fn find<const TOKENS: usize, const CHARS: usize>() {
    let pattern = any_pattern::<TOKENS>();
    let subject = any_subject::<CHARS>();
    let from: usize = kani::any();
    kani::assume(from <= subject.len() + 1);
    assert_eq!(
        pattern.find(&subject, from),
        pattern.spec_find(&subject, from)
    );
}

fn greedy<const TOKENS: usize, const CHARS: usize>() {
    let pattern = any_pattern::<TOKENS>();
    let subject = any_subject::<CHARS>();
    assert_eq!(pattern.matches(&subject), pattern.spec_relation(&subject));
}

macro_rules! harnesses {
    ($($name:ident: $check:ident<$tokens:literal, $chars:literal> unwind $unwind:literal;)*) => {
        $(
            #[kani::proof]
            #[kani::unwind($unwind)]
            fn $name() {
                $check::<$tokens, $chars>();
            }
        )*
    };
}

harnesses! {
    prefix_1_2: prefix<1, 2> unwind 10;
    prefix_2_2: prefix<2, 2> unwind 10;
    suffix_1_2: suffix<1, 2> unwind 10;
    find_1_2: find<1, 2> unwind 10;
    greedy_1_2: greedy<1, 2> unwind 10;
}
