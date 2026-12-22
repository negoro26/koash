#![expect(
    clippy::disallowed_methods,
    reason = "test fixtures are built in private temp dirs and helper programs are spawned directly"
)]
use super::*;

#[test]
fn a_spill_past_the_cap_is_cut_and_ends_in_a_truncation_marker() {
    let path = write(&vec![b'a'; MAX_BYTES + 10], "log").unwrap();
    let spilled = std::fs::read(&path).unwrap();
    std::fs::remove_file(&path).unwrap();
    let tail = String::from_utf8_lossy(&spilled[spilled.len() - 80..]).into_owned();
    assert!(tail.contains("truncated"), "{tail:?}");
    assert!(spilled.len() < MAX_BYTES + 200);
}
