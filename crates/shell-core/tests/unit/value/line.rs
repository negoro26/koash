use super::*;

#[test]
fn a_line_splits_into_text_and_the_terminator_it_had() {
    let cases: [(&[u8], &str, End); 7] = [
        (b"a\n", "a", End::Lf),
        (b"a\r\n", "a", End::CrLf),
        (b"a", "a", End::None),
        (b"a\r", "a", End::Cr),
        (b"a\r\r\n", "a\r", End::CrLf),
        (b"\n", "", End::Lf),
        (b"", "", End::None),
    ];
    for (raw, text, end) in cases {
        let line = Line::new(raw);
        assert_eq!((line.text(), line.end()), (text, end), "{raw:?}");
        assert!(line.body_if_lossy().is_none());
    }
}

#[test]
fn invalid_utf8_keeps_its_bytes_beside_the_display_text() {
    let line = Line::new(b"a\xff\r\n");
    assert_eq!(line.text(), "a\u{fffd}");
    assert_eq!(line.body_if_lossy(), Some(&b"a\xff"[..]));
    assert_eq!(line.end(), End::CrLf);
}

#[test]
fn termination_gives_an_open_line_its_newline() {
    assert_eq!(Line::new(b"a").terminated().end(), End::Lf);
    assert_eq!(Line::new(b"a\r").terminated().end(), End::CrLf);
    assert_eq!(Line::new(b"a\r\n").terminated().end(), End::CrLf);
}

#[test]
fn the_tag_covers_the_raw_bytes_of_a_line_and_not_its_ending() {
    assert_eq!(Line::new(b"alpha\r\n").tag(), *b"nnw");
    assert_eq!(Line::new(b"alpha").tag(), Line::new(b"alpha\n").tag());
    assert_ne!(Line::new(b"a\xff").tag(), Line::new(b"a\xfe").tag());
    assert_ne!(
        Line::new(b"a\xff").tag(),
        Line::new("a\u{fffd}".as_bytes()).tag()
    );
}
