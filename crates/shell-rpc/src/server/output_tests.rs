#![expect(
    clippy::disallowed_methods,
    reason = "test fixtures are built in private temp dirs and helper programs are spawned directly"
)]
use std::collections::BTreeMap;
use std::sync::mpsc;
use std::time::{Duration, Instant, SystemTime};

use shell_builtins::Chunk;
use shell_kernel::spill::MAX_BYTES;
use shell_value::{RecordBatch, Records, Redactor};

use super::{Budget, CAPTURE_MAX, RpcServer, collect_chunks};

fn collected(chunks: Vec<Chunk>) -> super::RunOutput {
    let (tx, rx) = mpsc::channel();
    chunks.into_iter().for_each(|chunk| tx.send(chunk).unwrap());
    drop(tx);
    collect_chunks(rx)
}

#[test]
fn a_secret_split_across_stderr_chunks_is_redacted() {
    let secret = "pässwörd-é-1234";
    let redactor = Redactor::from_env(&BTreeMap::from([("A_TOKEN".into(), secret.into())]));
    let bytes = secret.as_bytes();
    let mid_codepoint = bytes.iter().position(|b| *b >= 0x80).unwrap() + 1;
    let mut out = collected(vec![
        Chunk::Stderr(bytes[..mid_codepoint].to_vec()),
        Chunk::Stderr(bytes[mid_codepoint..].to_vec()),
    ]);
    out.redact(&redactor);
    assert_eq!(String::from_utf8_lossy(&out.stderr.bytes), "[REDACTED]");
}

#[test]
fn collected_output_stops_at_the_spill_cap_and_says_so() {
    let mut out = collected(vec![
        Chunk::Stdout(vec![b'a'; MAX_BYTES]),
        Chunk::Stdout(b"past the cap".to_vec()),
        Chunk::Stderr(vec![b'e'; MAX_BYTES + 1]),
    ]);
    out.redact(&Redactor::default());
    let streams = [&out.stdout.bytes, &out.stderr.bytes];
    for kept in streams {
        assert!(kept.len() <= MAX_BYTES, "{} bytes kept", kept.len());
        assert!(String::from_utf8_lossy(kept).contains("truncated"));
        assert!(!String::from_utf8_lossy(kept).contains("past the cap"));
    }
}

#[test]
fn a_secret_cut_by_the_cap_leaves_no_prefix_behind() {
    let secret = "s3cr3t-value-0123456789";
    let redactor = Redactor::from_env(&BTreeMap::from([("A_TOKEN".into(), secret.into())]));
    let mut stdout = vec![b'a'; CAPTURE_MAX - 10];
    stdout.extend_from_slice(secret.as_bytes());
    let mut out = collected(vec![Chunk::Stdout(stdout)]);
    out.redact(&redactor);
    assert!(!String::from_utf8_lossy(&out.stdout.bytes).contains("s3cr3t"));
}

#[test]
fn the_ndjson_spill_buffer_stops_at_the_spill_cap() {
    let line = "x".repeat(1 << 20);
    let batches = vec![RecordBatch::from_maps(
        (0..70)
            .map(|_| BTreeMap::from([("k".to_string(), serde_json::json!(line))]))
            .collect(),
    )];
    let records = Records::of(&batches);
    let mut budget = Budget::Within { used: 0, kept: 0 };
    for line in records.json_lines() {
        budget.admit(&records, &line, 10);
    }
    let Budget::Spilling { buf, .. } = &budget else {
        panic!("the budget never spilled");
    };
    assert!(buf.len() <= MAX_BYTES, "{} bytes buffered", buf.len());
}

#[test]
fn the_reaper_sweeps_spills_that_went_stale_after_startup() {
    let server = RpcServer::new();
    server.sweep();
    let path = shell_kernel::spill::write(b"old", "log").unwrap();
    let file = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
    file.set_modified(SystemTime::now() - Duration::from_secs(2 * 3600))
        .unwrap();
    let until = Instant::now() + Duration::from_secs(5);
    while path.exists() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(!path.exists(), "{} survived the reaper", path.display());
    let _ = std::fs::remove_file(&path);
}
