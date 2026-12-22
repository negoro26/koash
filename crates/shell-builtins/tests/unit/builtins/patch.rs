use super::*;

fn argv(words: &[&str]) -> Vec<String> {
    words.iter().map(|s| (*s).to_string()).collect()
}

#[test]
fn unknown_long_flags_return_args_error_naming_the_flag() {
    let mut session = Session::new(false).unwrap();
    for case in [
        &["--bogus", "f.txt", "1:abc"][..],
        &["--bogus", "f.txt", "1:abc", "new"],
        &["--what-if", "--bogus", "f.txt", "1:abc", "new"],
        &["f.txt", "1:abc", "--delete", "--bogus"],
        &["f.txt", "1:abc", "new", "--bogus"],
        &["f.txt", "1:abc", "--stdin", "--bogus"],
        &["--bogus=1", "f.txt", "1:abc", "new"],
    ] {
        let Err(err) = run(&mut session, &argv(case), Value::Empty) else {
            panic!("{case:?}: expected error");
        };
        assert_eq!(err.code, Code::Args, "{case:?}: {err}");
        assert!(
            err.to_string().contains("--bogus"),
            "{case:?}: expected --bogus in {err}"
        );
    }
}

#[test]
fn dash_prefixed_replacement_text_is_preserved() {
    let args = argv(&["-x"]);
    let opts = parse_options(args.iter()).unwrap();
    assert_eq!(opts.text, Some("-x"));
    assert!(!opts.delete && !opts.stdin && !opts.what_if);
}
