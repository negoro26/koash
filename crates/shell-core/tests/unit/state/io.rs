use super::decimal;

#[test]
fn matches_display_at_the_edges() {
    for n in [0, 1, -1, 9, 10, -10, 12345, i64::MAX, i64::MIN] {
        assert_eq!(decimal(n, &mut [0; 20]), n.to_string());
    }
}
