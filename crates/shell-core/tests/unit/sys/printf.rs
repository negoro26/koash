use super::*;

fn run(fmt: &str, args: &[&str]) -> Printed {
    let owned: Vec<String> = args.iter().map(|s| (*s).to_string()).collect();
    format(fmt, &owned, Clock::default())
}

#[test]
fn utf8_text_is_cut_by_bytes_and_quoted_as_text() {
    assert_eq!(
        run("%.3s|%5s|", &["h\u{e9}llo", "\u{e9}"]).bytes,
        b"h\xC3\xA9|   \xC3\xA9|"
    );
    assert_eq!(run("%c", &["\u{e9}"]).bytes, [0xC3]);
    assert_eq!(
        run("%q", &["h\u{e9}llo \u{4e2d}"]).bytes,
        "h\u{e9}llo\\ \u{4e2d}".as_bytes()
    );
    assert_eq!(run("%q", &["\u{85}"]).bytes, b"$'\\302\\205'");
}

#[test]
fn a_bad_argument_or_conversion_is_named() {
    for (fmt, arg, error) in [
        ("%d", "12x", "12x: invalid number"),
        ("%d", "09", "09: invalid octal number"),
        ("%d", "0x", "0x: invalid hex number"),
        (
            "%d",
            "99999999999999999999",
            "99999999999999999999: Result too large",
        ),
        ("%z", "5", "`%z': missing format character"),
        ("%zy", "5", "`y': invalid format character"),
    ] {
        assert_eq!(run(fmt, &[arg]).errors, [format!("printf: {error}")]);
    }
}

#[test]
fn a_negative_precision_counts_as_none() {
    assert_eq!(run("%.-2f|", &["1.5"]).bytes, b"1.500000|");
}

#[test]
fn widths_precisions_and_totals_over_the_output_cap_are_refused() {
    let over = format!("printf: output over the limit of {OUTPUT_CAP} bytes");
    for (fmt, args) in [
        ("%.*f", vec!["99999999999", "1"]),
        ("%.*d", vec!["99999999999", "1"]),
        ("%*s", vec!["99999999999", "a"]),
        ("%99999999999s", vec!["a"]),
        ("%33554432s%33554432s%1s", vec!["a", "b", "c"]),
    ] {
        let printed = run(fmt, &args);
        assert_eq!(printed.errors, std::slice::from_ref(&over), "{fmt}");
        assert!(printed.stop && printed.bytes.len() <= OUTPUT_CAP, "{fmt}");
    }
    assert_eq!(
        run("%33554432s%33554432s", &["a", "b"]).bytes.len(),
        OUTPUT_CAP
    );
}

#[test]
fn precision_beyond_the_formatter_limit_pads_the_exact_expansion_with_zeros() {
    let long = |fmt: &str, arg: &str| String::from_utf8(run(fmt, &[arg]).bytes).unwrap();
    let wide = long("%.70000f", "1");
    assert_eq!(wide.len(), 70_002);
    assert!(wide.starts_with("1.0") && wide.ends_with('0'));
    let tenth = long("%.70000f", "0.1");
    assert!(tenth.starts_with("0.1000000000000000055511151231257827"));
    assert_eq!(tenth.len(), 70_002);
    assert_eq!(
        long("%.70000f", "0.1"),
        format!("{}{}", &tenth[..1102], "0".repeat(70_000 - 1100))
    );
    let sci = long("%.70000e", "1");
    assert_eq!(sci.len(), 70_006);
    assert!(sci.ends_with("0e+00"));
    assert_eq!(long("%.70000g", "1"), "1");
    assert_eq!(long("%#.70000g", "1").len(), 70_001);
}
