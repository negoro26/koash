use super::*;

fn key(bytes: &[u8]) -> Option<(KeyCode, KeyModifiers, usize)> {
    match parse(bytes) {
        Parsed::Key(k, used) => Some((k.code, k.modifiers, used)),
        _ => None,
    }
}

#[test]
fn control_letters_and_enter() {
    assert_eq!(key(b"\r"), Some((KeyCode::Enter, KeyModifiers::NONE, 1)));
    assert_eq!(
        key(b"\n"),
        Some((KeyCode::Char('j'), KeyModifiers::CONTROL, 1))
    );
    assert_eq!(
        key(b"\x12first"),
        Some((KeyCode::Char('r'), KeyModifiers::CONTROL, 1))
    );
}

#[test]
fn arrows_delete_and_alt() {
    assert_eq!(key(b"\x1b[A"), Some((KeyCode::Up, KeyModifiers::NONE, 3)));
    assert_eq!(key(b"\x1bOD"), Some((KeyCode::Left, KeyModifiers::NONE, 3)));
    assert_eq!(
        key(b"\x1b[3~"),
        Some((KeyCode::Delete, KeyModifiers::NONE, 4))
    );
    assert_eq!(
        key(b"\x1b[1;5C"),
        Some((KeyCode::Right, KeyModifiers::NONE, 6))
    );
    assert_eq!(
        key(b"\x1bb"),
        Some((KeyCode::Char('b'), KeyModifiers::ALT, 2))
    );
}

#[test]
fn multibyte_char_waits_for_every_byte() {
    let euro = "€".as_bytes();
    assert!(matches!(parse(&euro[..2]), Parsed::More));
    assert_eq!(key(euro), Some((KeyCode::Char('€'), KeyModifiers::NONE, 3)));
}

#[test]
fn unknown_sequences_are_skipped_whole() {
    assert!(matches!(parse(b"\x1b[200~x"), Parsed::Skip(6)));
    assert!(matches!(parse(b"\x1b\xff"), Parsed::Skip(2)));
    assert!(matches!(parse(b"\x1b["), Parsed::More));
    assert!(matches!(parse(b"\x1b"), Parsed::More));
}
