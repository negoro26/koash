use super::*;

#[test]
fn a_regex_error_names_the_pattern_as_written() {
    let pattern = Pattern {
        text: r"a\|\(b".to_string(),
        ignore_case: false,
        fixed: false,
        extended: false,
        word: false,
    };
    let message = pattern.matcher().unwrap_err().to_string();
    assert!(message.contains(r"`a\|\(b`"), "{message}");
    assert!(!message.contains("a|(b"), "{message}");
}
