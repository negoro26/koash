use super::{Line, hashline_tag};

const TAG_VECTORS: &[(&str, &str)] = &[
    ("", "7zy"),
    ("alpha", "nnw"),
    ("fn main() {", "127"),
    ("    let x = 1;", "x6k"),
    ("\u{e9}t\u{e9} \u{20ac} \u{1f980}", "yf7"),
    ("trailing", "1dz"),
    ("trailing   ", "vp9"),
    ("\t", "w1w"),
];

#[test]
fn tags_match_independently_computed_vectors() {
    for (line, tag) in TAG_VECTORS {
        assert_eq!(hashline_tag(line), *tag, "{line:?}");
    }
}

#[test]
fn line_tags_keep_the_vectors_for_valid_text_with_any_ending() {
    for (line, tag) in TAG_VECTORS {
        assert_eq!(
            Line::new(line.as_bytes()).tag().as_slice(),
            tag.as_bytes(),
            "{line:?}"
        );
        for ending in ["\n", "\r\n", "\r"] {
            let mut raw = String::from(*line);
            raw.push_str(ending);
            assert_eq!(
                Line::new(raw.as_bytes()).tag().as_slice(),
                tag.as_bytes(),
                "{line:?} with {ending:?}"
            );
        }
    }
}

#[test]
fn line_terminators_do_not_change_the_tag() {
    assert_eq!(hashline_tag("line\r\n"), "ech");
    assert_eq!(hashline_tag("line\n"), "ech");
    assert_eq!(hashline_tag("line"), "ech");
    assert_eq!(hashline_tag("\n"), hashline_tag(""));
    assert_eq!(hashline_tag("a\r\r\n"), "znt");
}

#[test]
fn hashline_bytes_x4_matches_scalar() {
    let inputs: [&[u8]; 4] = [
        b"fn main() {\r\n",
        b"",
        b"    let x = 1;\n",
        b"\xc3\xa9t\xc3\xa9 \xe2\x82\xac \xf0\x9f\xa6\x80",
    ];
    let got = super::hashline_bytes_x4(inputs);
    let want = inputs.map(super::hashline_bytes);
    assert_eq!(got, want);
}
