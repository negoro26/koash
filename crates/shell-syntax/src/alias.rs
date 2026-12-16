use std::borrow::Cow;

use crate::ast::{Name, WordPart};
use crate::lexer::{Lexer, TokenKind};
use crate::reserved;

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
    let (text, _) = expander.scan(src);
    if text == src {
        Cow::Borrowed(src)
    } else {
        Cow::Owned(text)
    }
}

fn assignment_shaped(text: &str) -> bool {
    text.split_once('=')
        .is_some_and(|(name, _)| Name::parse(name.strip_suffix('+').unwrap_or(name)).is_some())
}

impl<L: Fn(&str) -> Option<String>> Expander<L> {
    fn scan(&mut self, src: &str) -> (String, bool) {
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
            let state = cases.last().copied();
            let in_patterns = matches!(state, Some(CaseState::Head | CaseState::Patterns));
            match token.kind {
                TokenKind::Eof => break,
                TokenKind::Pipe | TokenKind::PipeAmp | TokenKind::Newline | TokenKind::LParen
                    if in_patterns =>
                {
                    eligible = false;
                }
                TokenKind::Pipe
                | TokenKind::PipeAmp
                | TokenKind::AndIf
                | TokenKind::OrIf
                | TokenKind::Semi
                | TokenKind::Amp
                | TokenKind::Newline
                | TokenKind::LParen => (eligible, redirect_target) = (true, false),
                TokenKind::CaseEnd(_) => {
                    if let Some(state) = cases.last_mut() {
                        *state = CaseState::Patterns;
                    }
                    (eligible, redirect_target) = (false, false);
                }
                TokenKind::RParen => {
                    eligible = state == Some(CaseState::Patterns);
                    if eligible && let Some(state) = cases.last_mut() {
                        *state = CaseState::Body;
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
                    match (plain, state) {
                        (Some("in"), Some(CaseState::Head)) => {
                            cases.pop();
                            cases.push(CaseState::Patterns);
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
                    if !eligible || in_patterns || assignment_shaped(raw) {
                        continue;
                    }
                    let Some(name) = plain else {
                        eligible = false;
                        continue;
                    };
                    if let Some(reserved) = reserved::lookup(name) {
                        if name == "case" {
                            cases.push(CaseState::Head);
                        }
                        eligible = reserved.command_follows;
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
                    let (inner, next_eligible) = self.scan(&value);
                    self.active.pop();
                    eligible = next_eligible || inner.ends_with([' ', '\t']);
                    text.push_str(&inner);
                    copied = span.end;
                }
            }
        }
        text.push_str(&src[copied..]);
        (text, eligible)
    }
}
