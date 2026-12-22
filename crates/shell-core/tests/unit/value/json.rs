use super::*;
use crate::value::{Column, Rows, Schema};

#[test]
fn write_json_str_swar_matches_serde_across_all_bytes_and_alignments() {
    for pad in 0..16 {
        let prefix = "a".repeat(pad);
        for b in 0u8..=127 {
            let s = format!("{prefix}{}tail0123456789", b as char);
            let expected = serde_json::to_string(&s).unwrap();
            let mut actual = Vec::new();
            write_json_str(&mut actual, &s).unwrap();
            assert_eq!(
                String::from_utf8(actual).unwrap(),
                expected,
                "pad={pad} byte={b:#x}"
            );
        }
    }
    for s in ["", "abcdefgh", "héllo 🌍 世界", "a\"b\\c\nd\x00e\x1ff"] {
        let expected = serde_json::to_string(s).unwrap();
        let mut actual = Vec::new();
        write_json_str(&mut actual, s).unwrap();
        assert_eq!(String::from_utf8(actual).unwrap(), expected);
    }
}

#[test]
fn write_pretty_and_compact_json_match_serde_json_byte_for_byte() {
    let mut rows = Rows::new(Schema::from(vec![
        Column::new("text"),
        Column::new("n"),
        Column::new("flag"),
        Column::new("nested"),
        Column::new("dup"),
        Column::new("dup"),
    ]));
    rows.push_with(|out| {
        out.put_str("plain \"quoted\" \\ \n\t\x07 café");
        out.put(Datum::Int(-42));
        out.put(Datum::Bool(true));
        out.put(Datum::Json("{\"a\":1,\"b\":[2,3]}"));
        out.put_str("first");
        out.put(Datum::Null);
    });
    rows.push_with(|out| {
        out.put(Datum::Null);
        out.put(Datum::Null);
        out.put(Datum::Null);
        out.put(Datum::Null);
        out.put(Datum::Null);
        out.put(Datum::Null);
    });
    rows.push_with(|out| {
        out.put_str("simple");
        out.put(Datum::UInt(123456789));
        out.put(Datum::Bool(false));
        out.put(Datum::Float(3.5));
        out.put_str("first");
        out.put_str("second");
    });
    let batch = rows.finish();
    let mut expected_pretty = serde_json::to_string_pretty(&batch.records()).unwrap();
    expected_pretty.push('\n');
    let mut actual_pretty = Vec::new();
    batch.write_pretty_json(&mut actual_pretty).unwrap();
    assert_eq!(String::from_utf8(actual_pretty).unwrap(), expected_pretty);

    let mut expected_compact = serde_json::to_string(&batch.records()).unwrap();
    expected_compact.push('\n');
    let mut actual_compact = Vec::new();
    batch.write_compact_json(&mut actual_compact).unwrap();
    assert_eq!(String::from_utf8(actual_compact).unwrap(), expected_compact);

    let empty = RecordBatch::empty();
    let mut empty_actual = Vec::new();
    empty.write_pretty_json(&mut empty_actual).unwrap();
    assert_eq!(String::from_utf8(empty_actual).unwrap(), "[]\n");
    let mut empty_compact = Vec::new();
    empty.write_compact_json(&mut empty_compact).unwrap();
    assert_eq!(String::from_utf8(empty_compact).unwrap(), "[]\n");
}

#[test]
fn write_toon_formats_uniform_tables_and_quotes_special_cells() {
    let mut rows = Rows::new(Schema::from(vec![
        Column::new("line"),
        Column::new("hash"),
        Column::new("text"),
    ]));
    rows.push_with(|out| {
        out.put(Datum::UInt(1));
        out.put_str("abc");
        out.put_str("plain text");
    });
    rows.push_with(|out| {
        out.put(Datum::UInt(2));
        out.put_str("def");
        out.put_str("has, comma: and \"quote\"");
    });
    let batch = rows.finish();
    let mut out = Vec::new();
    batch.write_toon(&mut out).unwrap();
    assert_eq!(
        String::from_utf8(out).unwrap(),
        "[2]{line,hash,text}:\n  1,abc,plain text\n  2,def,\"has, comma: and \\\"quote\\\"\"\n"
    );
    let mut empty = Vec::new();
    RecordBatch::empty().write_toon(&mut empty).unwrap();
    assert_eq!(String::from_utf8(empty).unwrap(), "[0]:\n");
}
