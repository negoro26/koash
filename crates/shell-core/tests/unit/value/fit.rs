use super::*;

#[test]
fn shrunk_columns_fill_the_width_and_only_the_wide_ones_lose() {
    assert_eq!(shrink(&[10, 3, 10], 20), [9, 3, 8]);
    assert_eq!(shrink(&[10, 3, 10], 23), [10, 3, 10]);
    assert_eq!(shrink(&[4, 30, 4], 12), [4, 4, 4]);
}
