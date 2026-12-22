use super::*;

fn redactor() -> Redactor {
    Redactor::from_env(&BTreeMap::from([
        ("API_TOKEN".into(), "s3cr3t-value".into()),
        ("SHORT_KEY".into(), "short".into()),
        ("PLAIN".into(), "not-a-secret-name".into()),
    ]))
}

#[test]
fn a_secret_is_masked_in_text_bytes_and_json_but_nothing_else_is() {
    let r = redactor();
    assert_eq!(
        r.text("a s3cr3t-value b short not-a-secret-name"),
        "a [REDACTED] b short not-a-secret-name"
    );
    assert_eq!(
        r.bytes(b"x s3cr3t-valuey s3cr3t-value".to_vec()),
        b"x [REDACTED]y [REDACTED]"
    );
    assert_eq!(
        r.json_text(r#"{"s3cr3t-value":["s3cr3t-value",1]}"#),
        r#"{"[REDACTED]":["[REDACTED]",1]}"#
    );
}

#[test]
fn a_secret_with_json_escapes_is_masked_inside_json_text() {
    let r = Redactor::from_env(&BTreeMap::from([(
        "A_TOKEN".into(),
        "pa\"ss\\word1".into(),
    )]));
    let raw = serde_json::json!({"k": "pa\"ss\\word1"}).to_string();
    assert_eq!(r.json_text(&raw), r#"{"k":"[REDACTED]"}"#);
}

#[test]
fn a_secret_is_masked_in_every_form_the_serializers_write_it() {
    let secret = "-----BEGIN-----\nab\"cd\\ef|gh\t-----END-----";
    let r = Redactor::from_env(&BTreeMap::from([("K_KEY".into(), secret.into())]));
    let json = serde_json::to_string(secret)
        .unwrap()
        .trim_matches('"')
        .to_string();
    for written in [
        secret.to_string(),
        json,
        secret.replace('"', "\"\""),
        secret
            .replace('\\', "\\\\")
            .replace('|', "\\|")
            .replace('\n', " "),
        secret
            .replace('\\', "\\\\")
            .replace('\n', "\\n")
            .replace('\t', "\\t"),
    ] {
        let line = format!("x={written};");
        assert_eq!(r.text(&line), "x=[REDACTED];", "{line}");
    }
}

#[test]
fn every_line_of_a_multi_line_secret_is_masked_on_its_own() {
    let r = Redactor::from_env(&BTreeMap::from([(
        "K_KEY".into(),
        "-----BEGIN-----\nabcdefgh1\nxy\nijklmnop2\r\n".into(),
    )]));
    assert_eq!(
        r.text("a: abcdefgh1 b: ijklmnop2 c: xy"),
        "a: [REDACTED] b: [REDACTED] c: xy"
    );
}

#[test]
fn a_secret_of_a_hundred_thousand_lines_builds_a_bounded_needle_set() {
    let secret: String = (0..100_000).map(|n| format!("line-{n:08}\n")).collect();
    let started = std::time::Instant::now();
    let r = Redactor::from_env(&BTreeMap::from([("BIG_KEY".into(), secret.clone())]));
    assert!(started.elapsed() < std::time::Duration::from_secs(60));
    assert!(r.needles.len() < 1024, "{} needles", r.needles.len());
    assert!(r.needles.iter().any(|needle| needle == secret.trim_end()));
    assert_eq!(r.text("x line-00000000 y"), "x [REDACTED] y");
}

#[test]
fn blank_and_padding_lines_are_not_needles_and_a_trimmed_line_is() {
    let secret = format!("{}\n  abcdefgh12  \nabcdefgh12\n", " ".repeat(12));
    let r = Redactor::from_env(&BTreeMap::from([("PAD_KEY".into(), secret)]));
    let padded = format!("a{}b", " ".repeat(12));
    assert_eq!(r.text(&padded), padded);
    assert_eq!(r.text("x abcdefgh12 y"), "x [REDACTED] y");
}

#[test]
fn a_line_with_invalid_bytes_is_masked_in_raw_output() {
    let secret = b"first-\xff-line-aaaa\nsecond-\xfe-line-bbbb\n";
    let r = Redactor::from_values([secret.as_slice()]);
    assert_eq!(
        r.bytes(b"x first-\xff-line-aaaa y".to_vec()),
        b"x [REDACTED] y"
    );
}

#[test]
fn short_rows_of_a_crlf_secret_are_masked_without_eating_the_row_end() {
    let r = Redactor::from_values([b"zqx\r\nwvu\r\ncte\r\nvrk\r\n".as_slice()]);
    assert_eq!(
        r.joined_rows("line\nzqx\nwvu\ncte\nvrk\nafter\n".to_string()),
        "line\n[REDACTED]\nafter\n"
    );
}

#[test]
fn a_large_junk_secret_does_not_starve_the_line_needles_of_a_real_one() {
    let junk: String = (0..600).map(|n| format!("junk-line-{n:06}\n")).collect();
    let real = "-----BEGIN-----\nrealline-aaaa1\nrealline-bbbb2\n-----END-----\n";
    let r = Redactor::from_values([junk.as_bytes(), real.as_bytes()]);
    assert_eq!(
        r.text("a realline-aaaa1 b realline-bbbb2 c"),
        "a [REDACTED] b [REDACTED] c"
    );
}

#[test]
fn scanning_a_value_of_one_repeated_line_is_bounded() {
    let secret = "repeated-line-0\n".repeat(2_000_000);
    let (mut budget, mut needles, mut raw) = (LineBudget::default(), Vec::new(), Vec::new());
    let mut cursor = LineCursor::new(secret.as_bytes(), Cow::Borrowed(&secret));
    let started = std::time::Instant::now();
    while !cursor.done {
        cursor.step(&mut budget, &mut needles, &mut raw);
    }
    assert!(started.elapsed() < std::time::Duration::from_secs(60));
    assert_eq!(needles, ["repeated-line-0"]);
}

#[test]
fn a_mask_never_eats_the_row_end_around_a_secret() {
    let r = Redactor::from_values([b"\nzqx\nwvu\ncte\nvrk\n".as_slice()]);
    assert_eq!(
        r.bytes(b"before\nzqx\nwvu\ncte\nvrk\nafter".to_vec()),
        b"before\n[REDACTED]\nafter"
    );
    assert_eq!(
        r.joined_rows("-----\nzqx\nwvu\ncte\nvrk\nafter\n".to_string()),
        "-----\n[REDACTED]\nafter\n"
    );
}

#[test]
fn the_short_lines_of_a_mixed_secret_are_masked_once_its_long_lines_are() {
    let r = Redactor::from_values([b"user\nLongPassword123\nok".as_slice()]);
    let cells = r.text("user\nLongPassword123\nok");
    assert_eq!(cells, "[REDACTED]");
    let rows = ["user", &r.text("LongPassword123"), "ok", "next"].join("\n");
    assert_eq!(r.joined_rows(rows), "[REDACTED]\nnext");
}

#[test]
fn a_line_of_fewer_than_three_distinct_bytes_is_not_a_needle() {
    let r = Redactor::from_values([b"--------\n========\nrealline-aaaa1\n".as_slice()]);
    assert_eq!(r.text("--------=========="), "--------==========");
    assert_eq!(r.text("x realline-aaaa1"), "x [REDACTED]");
}

#[test]
fn the_masked_row_needle_of_a_huge_value_is_not_built() {
    let mut secret: String = (0..512)
        .map(|n| format!("admitted-line-{n:04}\n"))
        .collect();
    secret.push_str(&"filler-line-of-the-value-1234567890\n".repeat(1 << 19));
    let (mut budget, mut needles, mut raw) = (LineBudget::default(), Vec::new(), Vec::new());
    let mut cursor = LineCursor::new(secret.as_bytes(), Cow::Borrowed(secret.trim_end()));
    while budget.room() && !cursor.done {
        cursor.step(&mut budget, &mut needles, &mut raw);
    }
    let started = std::time::Instant::now();
    let rows = cursor.rows();
    assert!(started.elapsed() < std::time::Duration::from_secs(2));
    assert_eq!(rows.len(), 1);
}

#[test]
fn expensive_lines_of_other_values_do_not_cut_a_secrets_share() {
    let expensive = |value: usize| -> String {
        (0..51)
            .map(|n| format!("a\"b\\c|d$e\tf-\u{e9}-{value}-{n:03}\n"))
            .collect()
    };
    let junk: Vec<String> = (0..5).map(expensive).collect();
    let real: String = (0..51).map(|n| format!("realline-{n:03}-xyz\n")).collect();
    let mut values: Vec<&[u8]> = junk.iter().map(|j| j.as_bytes()).collect();
    values.push(real.as_bytes());
    let r = Redactor::from_values(values);
    let kept = (0..51)
        .filter(|n| r.text(&format!("realline-{n:03}-xyz")) == MASK)
        .count();
    assert_eq!(kept, 51);
}

#[test]
fn an_unrelated_masked_row_is_not_fused_with_the_row_after_it() {
    let r = Redactor::from_values([b"a-long-line-1234\nshort".as_slice()]);
    let rows = "KEY\u{a6}[REDACTED]\nshort\u{a6}x".to_string();
    assert_eq!(r.joined_rows(rows.clone()), rows);
    assert_eq!(
        r.joined_rows("x\n[REDACTED]\nshort\ny".to_string()),
        "x\n[REDACTED]\ny"
    );
}

#[test]
fn short_rows_of_a_carriage_return_secret_are_masked_once_split_on_it() {
    let r = Redactor::from_values([b"abc\rdef\rghi\rjkl".as_slice()]);
    assert_eq!(
        r.joined_rows("line\nabc\ndef\nghi\njkl\nafter".to_string()),
        "line\n[REDACTED]\nafter"
    );
}

#[test]
fn a_value_is_a_secret_by_its_trimmed_length() {
    assert!(!Redactor::is_secret(b"A_KEY", b"abcdefg\n"));
    assert!(Redactor::is_secret(b"A_KEY", b"abcdefgh\n"));
}

#[test]
fn a_server_secret_keeps_its_lines_against_session_created_junk() {
    let server: String = (0..200).map(|n| format!("serverline-{n:04}-x\n")).collect();
    let junk: Vec<String> = (0..10)
        .map(|v| {
            (0..100)
                .map(|n| format!("junk-{v}-line-{n:04}\n"))
                .collect()
        })
        .collect();
    let r = Redactor::from_tiers(
        [server.as_bytes()],
        junk.iter().map(|value| value.as_bytes()),
    );
    let kept = (0..200)
        .filter(|n| r.text(&format!("serverline-{n:04}-x")) == MASK)
        .count();
    assert_eq!(kept, 200);
}

#[test]
fn a_number_that_prints_as_a_secret_is_masked_in_json_and_others_stay() {
    let r = Redactor::from_env(&BTreeMap::from([("DB_PASSWORD".into(), "48151623".into())]));
    let mut value = serde_json::json!([48151623, 4815162, "48151623"]);
    r.json(&mut value);
    assert_eq!(
        value,
        serde_json::json!(["[REDACTED]", 4815162, "[REDACTED]"])
    );
}

#[test]
fn json_without_a_secret_keeps_its_original_text() {
    let r = redactor();
    let original = r#"{"b":1,"a":18446744073709551617}"#;
    assert_eq!(r.json_text(original), original);
    assert!(matches!(r.json_text(original), Cow::Borrowed(_)));
}

#[test]
fn json_whose_number_text_holds_a_secret_never_comes_back_verbatim() {
    let r = Redactor::from_env(&BTreeMap::from([(
        "DB_PASSWORD".into(),
        "18446744073709551617".into(),
    )]));
    assert!(
        !r.json_text(r#"{"a":18446744073709551617}"#)
            .contains("18446744073709551617")
    );
}

fn masked_when_written_as(secret: &str, written: &[&str]) {
    let r = Redactor::from_env(&BTreeMap::from([("K_KEY".into(), secret.into())]));
    for form in written {
        assert_eq!(r.text(&format!("x={form};")), "x=[REDACTED];", "{form}");
        assert_eq!(
            r.bytes(format!("x={form};").into_bytes()),
            b"x=[REDACTED];",
            "{form}"
        );
    }
}

#[test]
fn a_secret_is_masked_in_the_quoting_the_shell_writes_it_in() {
    masked_when_written_as(
        "ab$cd`ef\"gh!ij'kl mn\\op",
        &[
            r#"ab\$cd\`ef\"gh!ij'kl mn\\op"#,
            r#"ab$cd`ef"gh!ij'\''kl mn\op"#,
            r#"ab\$cd\`ef\"gh\!ij\'kl\ mn\\op"#,
        ],
    );
    masked_when_written_as(
        "ab\tcd'ef\\gh\u{1}ij\u{80}k",
        &[
            "ab\\tcd\\'ef\\\\gh\\001ij\u{80}k",
            "ab\\tcd\\'ef\\\\gh\\001ij\\302\\200k",
        ],
    );
    masked_when_written_as(
        "stra\u{df}e-\u{1f600}-secret",
        &["stra\\u00dfe-\\ud83d\\ude00-secret"],
    );
    masked_when_written_as("line-one\nline-two\\x", &["line-one\\nline-two\\x"]);
}

#[test]
fn a_form_that_shrinks_below_the_minimum_is_not_a_needle() {
    let carriage_returns =
        Redactor::from_env(&BTreeMap::from([("X_TOKEN".into(), "\r".repeat(8))]));
    assert_eq!(carriage_returns.bytes(b"plain".to_vec()), b"plain");
    assert_eq!(carriage_returns.text("plain"), "plain");
    let padded = Redactor::from_env(&BTreeMap::from([(
        "X_TOKEN".into(),
        "ab\r\r\r\r\r\r".into(),
    )]));
    assert_eq!(padded.text("ab cab"), "ab cab");
}

#[test]
fn the_longest_needle_goes_first_so_a_shorter_one_cannot_split_it() {
    let both = Redactor::from_values([&b"abcdefgh"[..], &b"abcdefghij"[..]]);
    assert_eq!(both.text("abcdefghij abcdefgh"), "[REDACTED] [REDACTED]");
    assert_eq!(both.overhang(), 9);
}

#[test]
fn a_value_that_is_not_utf8_is_masked_as_bytes_and_as_the_text_koa_decodes_it_to() {
    let r = Redactor::from_values([&b"\xffraw-secret-bytes"[..]]);
    assert_eq!(
        r.bytes(b"x=\xffraw-secret-bytes;".to_vec()),
        b"x=[REDACTED];"
    );
    assert_eq!(r.text("x=\u{fffd}raw-secret-bytes;"), "x=[REDACTED];");
}

#[test]
fn a_name_that_is_not_an_identifier_still_marks_a_secret() {
    assert!(Redactor::is_secret(b"my-svc_token", b"12345678"));
    assert!(Redactor::is_secret(b"\xffa_PASSWORD", b"12345678"));
    assert!(!Redactor::is_secret(b"TOKEN", b"12345678"));
    assert!(!Redactor::is_secret(b"A_TOKEN", b"1234567"));
}

#[test]
fn debug_output_names_the_needle_count_and_never_a_secret() {
    let shown = format!("{:?}", redactor());
    assert!(!shown.contains("s3cr3t"), "{shown}");
    assert!(shown.contains("needles"), "{shown}");
}

#[test]
fn remembered_secrets_are_capped_by_count_and_by_bytes_dropping_the_oldest() {
    let values: Vec<String> = (0..SeenSecrets::MAX_VALUES + 5)
        .map(|n| format!("value-{n:04}"))
        .collect();
    let mut seen = SeenSecrets::default();
    seen.remember(values.iter().map(|v| v.as_bytes()));
    let kept: Vec<&[u8]> = seen.iter().collect();
    assert_eq!(kept.len(), SeenSecrets::MAX_VALUES);
    assert_eq!(kept[0], b"value-0005");
    assert_eq!(kept.last(), Some(&&b"value-0260"[..]));

    let big = vec![b'x'; SeenSecrets::MAX_BYTES / 2 + 1];
    let other = vec![b'y'; SeenSecrets::MAX_BYTES / 2 + 1];
    let mut seen = SeenSecrets::default();
    seen.remember([&big[..], &other[..]]);
    assert_eq!(seen.iter().collect::<Vec<_>>(), [&other[..]]);
}

#[test]
fn remembering_a_value_twice_keeps_one_copy_in_its_first_place() {
    let mut seen = SeenSecrets::default();
    seen.remember([
        &b"first-value"[..],
        &b"second-value"[..],
        &b"first-value"[..],
    ]);
    seen.remember([&b"second-value"[..], &b"third-value"[..]]);
    assert_eq!(
        seen.iter().collect::<Vec<_>>(),
        [
            &b"first-value"[..],
            &b"second-value"[..],
            &b"third-value"[..]
        ]
    );
}
