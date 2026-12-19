use std::io;
use std::os::fd::AsFd;

use crossterm::event::{KeyCode, KeyModifiers};
use nix::errno::Errno;
use nix::poll::{PollFd, PollFlags, PollTimeout, poll};
use shell_core::value::{Code, StructuredDiagnostic};

const CHUNK: usize = 1024;
const SEQUENCE_WAIT_MS: u8 = 50;

pub struct Key {
    pub code: KeyCode,
    pub modifiers: KeyModifiers,
}

enum Parsed {
    Key(Key, usize),
    Skip(usize),
    More,
}

enum Fill {
    Data,
    Timeout,
    Eof,
}

#[derive(Default)]
pub struct KeyReader {
    pending: Vec<u8>,
}

impl KeyReader {
    pub fn read(&mut self) -> Result<Option<Key>, StructuredDiagnostic> {
        loop {
            match parse(&self.pending) {
                Parsed::Key(key, used) => {
                    self.pending.drain(..used);
                    return Ok(Some(key));
                }
                Parsed::Skip(used) => {
                    self.pending.drain(..used);
                }
                Parsed::More => {
                    let wait = (!self.pending.is_empty()).then_some(SEQUENCE_WAIT_MS);
                    match self.fill(wait)? {
                        Fill::Data => {}
                        Fill::Eof => return Ok(None),
                        Fill::Timeout => {
                            let lone_esc = self.pending == [0x1b];
                            self.pending.clear();
                            if lone_esc {
                                return Ok(Some(plain(KeyCode::Esc)));
                            }
                        }
                    }
                }
            }
        }
    }

    fn fill(&mut self, wait_ms: Option<u8>) -> Result<Fill, StructuredDiagnostic> {
        let stdin = io::stdin();
        let timeout = wait_ms.map_or(PollTimeout::NONE, PollTimeout::from);
        loop {
            let mut fds = [PollFd::new(stdin.as_fd(), PollFlags::POLLIN)];
            match poll(&mut fds, timeout) {
                Ok(0) => return Ok(Fill::Timeout),
                Ok(_) => break,
                Err(Errno::EINTR) => {}
                Err(e) => {
                    return Err(StructuredDiagnostic::from_io(
                        Code::TermPoll,
                        &e.into(),
                        None,
                    ));
                }
            }
        }
        let mut chunk = [0u8; CHUNK];
        loop {
            match nix::unistd::read(std::os::fd::AsRawFd::as_raw_fd(&stdin), &mut chunk) {
                Ok(0) | Err(Errno::EIO) => return Ok(Fill::Eof),
                Ok(n) => {
                    self.pending.extend_from_slice(&chunk[..n]);
                    return Ok(Fill::Data);
                }
                Err(Errno::EINTR) => {}
                Err(e) => {
                    return Err(StructuredDiagnostic::from_io(
                        Code::TermEvent,
                        &e.into(),
                        None,
                    ));
                }
            }
        }
    }
}

fn plain(code: KeyCode) -> Key {
    Key {
        code,
        modifiers: KeyModifiers::NONE,
    }
}

fn parse(bytes: &[u8]) -> Parsed {
    match bytes {
        [] => Parsed::More,
        [0x1b] => Parsed::More,
        [0x1b, 0x1b, ..] => Parsed::Key(plain(KeyCode::Esc), 1),
        [0x1b, b'[', rest @ ..] => parse_csi(rest),
        [0x1b, b'O', rest @ ..] => parse_ss3(rest),
        [0x1b, rest @ ..] => match parse(rest) {
            Parsed::Key(mut key, used) => {
                key.modifiers |= KeyModifiers::ALT;
                Parsed::Key(key, used + 1)
            }
            Parsed::Skip(used) => Parsed::Skip(used + 1),
            Parsed::More => Parsed::More,
        },
        [b'\r', ..] => Parsed::Key(plain(KeyCode::Enter), 1),
        [b'\t', ..] => Parsed::Key(plain(KeyCode::Tab), 1),
        [0x7f, ..] => Parsed::Key(plain(KeyCode::Backspace), 1),
        [b @ 0x01..=0x1a, ..] => Parsed::Key(
            Key {
                code: KeyCode::Char(char::from(b'a' + b - 1)),
                modifiers: KeyModifiers::CONTROL,
            },
            1,
        ),
        [0x00 | 0x1c..=0x1f, ..] => Parsed::Skip(1),
        [first, ..] => parse_char(bytes, utf8_len(*first)),
    }
}

fn utf8_len(first: u8) -> usize {
    match first {
        0xc0..=0xdf => 2,
        0xe0..=0xef => 3,
        0xf0..=0xf7 => 4,
        _ => 1,
    }
}

fn parse_char(bytes: &[u8], len: usize) -> Parsed {
    let Some(seq) = bytes.get(..len) else {
        return Parsed::More;
    };
    match std::str::from_utf8(seq).ok().and_then(|s| s.chars().next()) {
        Some(c) => Parsed::Key(plain(KeyCode::Char(c)), len),
        None => Parsed::Skip(1),
    }
}

fn parse_csi(rest: &[u8]) -> Parsed {
    let Some(end) = rest.iter().position(|b| (0x40..=0x7e).contains(b)) else {
        return Parsed::More;
    };
    let used = end + 3;
    let first_param = rest[..end]
        .split(|&b| b == b';')
        .next()
        .and_then(|p| std::str::from_utf8(p).ok())
        .and_then(|p| p.parse::<u8>().ok());
    let code = match (rest[end], first_param) {
        (b'A', _) => KeyCode::Up,
        (b'B', _) => KeyCode::Down,
        (b'C', _) => KeyCode::Right,
        (b'D', _) => KeyCode::Left,
        (b'H', _) | (b'~', Some(1 | 7)) => KeyCode::Home,
        (b'F', _) | (b'~', Some(4 | 8)) => KeyCode::End,
        (b'~', Some(3)) => KeyCode::Delete,
        _ => return Parsed::Skip(used),
    };
    Parsed::Key(plain(code), used)
}

fn parse_ss3(rest: &[u8]) -> Parsed {
    let code = match rest.first() {
        None => return Parsed::More,
        Some(b'A') => KeyCode::Up,
        Some(b'B') => KeyCode::Down,
        Some(b'C') => KeyCode::Right,
        Some(b'D') => KeyCode::Left,
        Some(b'H') => KeyCode::Home,
        Some(b'F') => KeyCode::End,
        Some(_) => return Parsed::Skip(3),
    };
    Parsed::Key(plain(code), 3)
}

#[cfg(test)]
mod tests {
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
        assert!(matches!(parse(b"\x1b["), Parsed::More));
        assert!(matches!(parse(b"\x1b"), Parsed::More));
    }
}
