use std::borrow::Cow;

use crate::ast::WordPart;
use crate::lexer::{Lexer, TokenKind};
use crate::reserved;

struct Scan {
    text: String,
    next_eligible: bool,
}

struct Expander<L> {
    lookup: L,
    active: Vec<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CaseState {
    Head,
    Patterns,
    Body,
}

pub fn expand_aliases<'a>(src: &'a str, lookup: impl Fn(&str) -> Option<String>) -> Cow<'a, str> {
    let mut expander = Expander {
        lookup,
        active: Vec::new(),
    };
    let scan = expander.scan(src);
    if scan.text == src {
        Cow::Borrowed(src)
    } else {
        Cow::Owned(scan.text)
    }
}

fn is_blank(c: char) -> bool {
    c == ' ' || c == '\t'
}

fn assignment_shaped(text: &str) -> bool {
    let Some((name, _)) = text.split_once('=') else {
        return false;
    };
    let name = name.strip_suffix('+').unwrap_or(name);
    let mut bytes = name.bytes();
    bytes
        .next()
        .is_some_and(|b| b == b'_' || b.is_ascii_alphabetic())
        && bytes.all(|b| b == b'_' || b.is_ascii_alphanumeric())
}

impl<L: Fn(&str) -> Option<String>> Expander<L> {
    fn scan(&mut self, src: &str) -> Scan {
        let mut lexer = Lexer::new(src);
        let mut text = String::with_capacity(src.len());
        let mut copied = 0;
        let mut eligible = true;
        let mut redirect_target = false;
        let mut cases: Vec<CaseState> = Vec::new();
        loop {
            let Ok(token) = lexer.next_token() else {
                eligible = false;
                break;
            };
            let span = token.span;
            let in_patterns = matches!(cases.last(), Some(CaseState::Head | CaseState::Patterns));
            match token.kind {
                TokenKind::Eof => break,
                TokenKind::Pipe | TokenKind::PipeAmp | TokenKind::Newline if in_patterns => {
                    eligible = false;
                }
                TokenKind::LParen if in_patterns => eligible = false,
                TokenKind::Pipe
                | TokenKind::PipeAmp
                | TokenKind::AndIf
                | TokenKind::OrIf
                | TokenKind::Semi
                | TokenKind::Amp
                | TokenKind::Newline
                | TokenKind::LParen => {
                    eligible = true;
                    redirect_target = false;
                }
                TokenKind::CaseEnd(_) => {
                    if let Some(state) = cases.last_mut() {
                        *state = CaseState::Patterns;
                    }
                    eligible = false;
                    redirect_target = false;
                }
                TokenKind::RParen => {
                    if let Some(state) = cases.last_mut()
                        && *state == CaseState::Patterns
                    {
                        *state = CaseState::Body;
                        eligible = true;
                    } else {
                        eligible = false;
                    }
                }
                TokenKind::Redirect { .. } => redirect_target = true,
                TokenKind::Word(word) => {
                    if std::mem::take(&mut redirect_target) {
                        continue;
                    }
                    let raw = span.slice(src);
                    let plain = match word.parts.as_slice() {
                        [WordPart::Literal { text, .. }] if text == raw => Some(text.as_str()),
                        _ => None,
                    };
                    match (plain, cases.last().copied()) {
                        (Some("in"), Some(CaseState::Head)) => {
                            if let Some(state) = cases.last_mut() {
                                *state = CaseState::Patterns;
                            }
                            eligible = false;
                            continue;
                        }
                        (Some("esac"), Some(_)) if eligible || in_patterns => {
                            cases.pop();
                            eligible = false;
                            continue;
                        }
                        _ => {}
                    }
                    if !eligible || in_patterns {
                        continue;
                    }
                    if assignment_shaped(raw) {
                        continue;
                    }
                    let Some(name) = plain else {
                        eligible = false;
                        continue;
                    };
                    if reserved::lookup(name).is_some() {
                        if name == "case" {
                            cases.push(CaseState::Head);
                        }
                        eligible = reserved::command_follows(name);
                        continue;
                    }
                    let value =
                        (self.lookup)(name).filter(|_| !self.active.iter().any(|a| a == name));
                    let Some(value) = value else {
                        eligible = false;
                        continue;
                    };
                    text.push_str(&src[copied..span.start]);
                    self.active.push(name.to_string());
                    let inner = self.scan(&value);
                    self.active.pop();
                    eligible = inner.next_eligible || inner.text.ends_with(is_blank);
                    text.push_str(&inner.text);
                    copied = span.end;
                }
            }
        }
        text.push_str(&src[copied..]);
        Scan {
            text,
            next_eligible: eligible,
        }
    }
}
