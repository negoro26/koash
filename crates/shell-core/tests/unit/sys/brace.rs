use super::*;
use crate::state::budget::MAX_ITEMS;
use shell_syntax::ast::Command;

fn argument(script: &str) -> Word {
    let program = shell_syntax::parse(script).unwrap();
    match &program.items[0].pipeline.commands[0] {
        Command::Simple(simple) => simple.words[1].clone(),
        _ => unreachable!(),
    }
}

fn texts(braced: &Braced) -> Vec<String> {
    braced
        .words()
        .map(|word| {
            word.parts
                .iter()
                .map(|part| match part {
                    WordPart::Literal { text, .. } => text.clone(),
                    WordPart::Escaped { ch, .. } => ch.to_string(),
                    _ => String::new(),
                })
                .collect()
        })
        .collect()
}

#[test]
fn a_product_over_the_word_limit_is_refused_before_it_is_built() {
    for script in [
        "echo {1..1000000}{1..1000000}",
        "echo {a,b}{1..4194304}",
        "echo {a,b}{1..524289}",
        "echo {1..1048577}",
        "echo {1..4194305}",
        "echo {1..9223372036854775807}",
        "echo {a..z}{a..z}{a..z}{a..z}{a..z}{a..z}{a..z}{a..z}{a..z}{a..z}",
    ] {
        let err = expand(&mut Budget::default(), &argument(script)).unwrap_err();
        assert!(
            matches!(err.unit, "words" | "characters"),
            "{script}: {err}"
        );
    }
}

#[test]
fn a_product_inside_the_limit_expands_in_bash_order() {
    let word = argument("echo x{1..3}{a,b}");
    let words = expand(&mut Budget::default(), &word).unwrap().unwrap();
    assert_eq!(
        texts(&words),
        ["x1a", "x1b", "x2a", "x2b", "x3a", "x3b"].map(String::from)
    );
    let word = argument("echo {1..200}{1..200}");
    let many = expand(&mut Budget::default(), &word).unwrap().unwrap();
    assert_eq!(many.words().count(), 40_000);
}

#[test]
fn bounds_beyond_i64_are_not_a_sequence() {
    for script in [
        "echo {1..99999999999999999999}",
        "echo {1..5..99999999999999999999}",
    ] {
        assert!(
            expand(&mut Budget::default(), &argument(script))
                .unwrap()
                .is_none(),
            "{script}"
        );
    }
    let word = argument("echo {-9223372036854775808..-9223372036854775806}");
    let words = expand(&mut Budget::default(), &word).unwrap().unwrap();
    assert_eq!(words.words().count(), 3);
}

#[test]
fn a_padded_sequence_is_charged_its_width_before_any_string_is_built() {
    let zeros = "0".repeat(1000);
    let word = argument(&format!("echo {{{zeros}1..100000}}"));
    let err = expand(&mut Budget::default(), &word).unwrap_err();
    assert_eq!(err.limit, MAX_ITEMS);
}

#[test]
fn widths_beyond_the_formatter_limit_pad_like_bash() {
    let zeros = "0".repeat(70_000);
    let word = argument(&format!("echo {{{zeros}1..2}}"));
    let words = expand(&mut Budget::default(), &word).unwrap().unwrap();
    assert_eq!(texts(&words), [format!("{zeros}1"), format!("{zeros}2")]);
    let word = argument("echo {-01..01}");
    let negative = expand(&mut Budget::default(), &word).unwrap().unwrap();
    assert_eq!(texts(&negative), ["-01", "000", "001"].map(String::from));
}

#[test]
fn a_quoted_part_is_charged_its_size_once_per_word() {
    let big = "x".repeat(1 << 20);
    let many = argument(&format!("echo {{1..50}}'{big}'"));
    let err = expand(&mut Budget::default(), &many).unwrap_err();
    assert_eq!(err.limit, MAX_ITEMS);
    let few = argument(&format!("echo {{1..8}}'{big}'"));
    assert!(expand(&mut Budget::default(), &few).is_ok());
}

#[test]
fn words_of_one_command_draw_on_one_allowance() {
    let word = argument("echo {1..200000}");
    let mut budget = Budget::default();
    let mut refused_at = None;
    for n in 1..=30 {
        if expand(&mut budget, &word).is_err() {
            refused_at = Some(n);
            break;
        }
    }
    assert!(matches!(refused_at, Some(2..=6)), "{refused_at:?}");
    assert!(expand(&mut Budget::default(), &word).is_ok());
}

#[test]
fn a_word_without_braces_costs_nothing() {
    let text = "a".repeat(1 << 20);
    let word = argument(&format!("echo {text}"));
    let mut budget = Budget::default();
    for _ in 0..80 {
        assert!(expand(&mut budget, &word).unwrap().is_none());
    }
    assert_eq!(budget.scanned(), 0);
}
