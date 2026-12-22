use super::*;

#[test]
fn parse_count_supports_gnu_suffixes_and_rejects_overflow() {
    assert_eq!(parse_count("0"), Some(0));
    assert_eq!(parse_count("42"), Some(42));
    assert_eq!(parse_count("b"), Some(512));
    assert_eq!(parse_count("2b"), Some(1_024));
    assert_eq!(parse_count("kB"), Some(1_000));
    assert_eq!(parse_count("K"), Some(1_024));
    assert_eq!(parse_count("3KiB"), Some(3_072));
    assert_eq!(parse_count("2MB"), Some(2_000_000));
    assert_eq!(parse_count("2M"), Some(2 * 1_024 * 1_024));
    assert_eq!(parse_count("2MiB"), Some(2 * 1_024 * 1_024));
    assert_eq!(parse_count("4GB"), Some(4_000_000_000));
    assert_eq!(parse_count("4G"), Some(4 * 1_024_u64.pow(3)));
    assert_eq!(parse_count("4GiB"), Some(4 * 1_024_u64.pow(3)));
    assert_eq!(parse_count("T"), Some(1_024_u64.pow(4)));
    assert_eq!(parse_count("TB"), Some(1_000_u64.pow(4)));
    assert_eq!(parse_count("TiB"), Some(1_024_u64.pow(4)));
    assert_eq!(parse_count("P"), Some(1_024_u64.pow(5)));
    assert_eq!(parse_count("PB"), Some(1_000_u64.pow(5)));
    assert_eq!(parse_count("PiB"), Some(1_024_u64.pow(5)));
    assert_eq!(parse_count("15E"), Some(15 * 1_024_u64.pow(6)));
    assert_eq!(parse_count("EB"), Some(1_000_u64.pow(6)));
    assert_eq!(parse_count("EiB"), Some(1_024_u64.pow(6)));
    assert_eq!(parse_count("16E"), None);
    assert_eq!(parse_count("19EB"), None);
    assert_eq!(parse_count(""), None);
    assert_eq!(parse_count("1x"), None);
    assert_eq!(parse_count("+K"), None);
}

#[test]
fn trims_from_end_detects_negative_suffixed_counts() {
    static SIG: Signature = Signature {
        name: "head",
        flags: &FLAGS,
        ..Signature::BASE
    };
    let args = ["-c".to_string(), "-1K".to_string()];
    assert_eq!(trims_from_end(&SIG, &args).as_deref(), Some("-c -1K"));
    let bad = ["-c".to_string(), "-1Z".to_string()];
    assert_eq!(trims_from_end(&SIG, &bad), None);
}
