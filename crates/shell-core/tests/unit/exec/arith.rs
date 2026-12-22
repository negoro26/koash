use super::*;

#[test]
fn power_wraps_and_rejects_negative_exponents() {
    assert_eq!(pow(2, 63).ok(), Some(i64::MIN));
    assert_eq!(pow(3, 0).ok(), Some(1));
    assert!(pow(2, -1).is_err());
}
