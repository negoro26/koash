use std::collections::BTreeMap;

use super::super::Line;
use super::*;

static COLUMNS: &[Column] = &[Column::new("n"), Column::new("text").text()];

fn lines(raw: &[&[u8]], terminate: bool) -> RecordBatch {
    let mut rows = Rows::new(Schema::of(COLUMNS));
    for (n, raw) in raw.iter().enumerate() {
        rows.push_with(|sink| {
            sink.put(Datum::UInt(n as u64));
            let line = Line::new(raw);
            sink.put_line(&if terminate { line.terminated() } else { line });
        });
    }
    rows.finish()
}

fn text(batch: &RecordBatch) -> Vec<u8> {
    let mut out = Vec::new();
    batch.write_lines(&mut out);
    out
}

const MIXED: &[&[u8]] = &[
    b"a\r\n",
    b"b\n",
    b"\n",
    b"c\xff\xfe\r\n",
    b"d\x00e\n",
    b"tail\r",
];

#[test]
fn the_text_form_is_the_bytes_the_rows_were_built_from() {
    assert_eq!(text(&lines(MIXED, false)), MIXED.concat());
}

#[test]
fn the_display_column_has_no_ending_and_no_invalid_bytes() {
    let batch = lines(MIXED, false);
    let shown: Vec<_> = batch
        .rows()
        .map(|row| row.get(1).as_str().map(str::to_string))
        .collect();
    let want = ["a", "b", "", "c\u{fffd}\u{fffd}", "d\0e", "tail"].map(|s| Some(s.to_string()));
    assert_eq!(shown, want);
}

#[test]
fn rows_that_leave_their_place_end_their_open_line() {
    let open: &[&[u8]] = &[b"a\n", b"b"];
    let mut reversed = lines(open, false);
    reversed.reverse_rows();
    assert_eq!(text(&reversed), b"b\na\n");
    let mut kept = lines(&[b"x\n", b"y\n", b"z"], false);
    kept.retain_rows(|row| row.get(0) != Datum::UInt(1));
    assert_eq!(text(&kept), b"x\nz\n");
    let mut whole = lines(open, false);
    whole.retain_rows(|_| true);
    assert_eq!(text(&whole), b"a\nb");
}

#[test]
fn windows_of_rows_keep_the_endings_they_had() {
    let mut batch = lines(MIXED, false);
    batch.skip_rows(3);
    assert_eq!(text(&batch), MIXED[3..].concat());
    batch.truncate_rows(2);
    assert_eq!(text(&batch), MIXED[3..5].concat());
}

#[test]
fn redaction_masks_the_text_form_and_keeps_the_endings() {
    let redactor = Redactor::from_env(&BTreeMap::from([(
        "API_TOKEN".into(),
        "s3cr3t-value".into(),
    )]));
    let raw: &[&[u8]] = &[
        b"key s3cr3t-value\r\n",
        b"\xff s3cr3t-value\n",
        b"\xff plain\n",
    ];
    let mut batch = lines(raw, false);
    batch.redact(&redactor);
    let out = text(&batch);
    assert!(!String::from_utf8_lossy(&out).contains("s3cr3t"), "{out:?}");
    assert!(
        out.starts_with(b"key ") && out.windows(2).any(|w| w == b"\r\n"),
        "{out:?}"
    );
    assert!(out.ends_with(b"\xff plain\n"), "{out:?}");
}
