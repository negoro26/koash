use std::borrow::Cow;

use crate::ast::{Name, WordPart};
use crate::code::Code;
use crate::lexer::{PResult, SyntaxError, TokenKind};
use crate::parser::Parser;
use crate::reserved;

const MAX_CHAIN: usize = 1000;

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

pub fn expand_aliases<'a>(
    src: &'a str,
    lookup: impl Fn(&str) -> Option<String>,
) -> Result<Cow<'a, str>, SyntaxError> {
    let mut expander = Expander {
        lookup,
        active: Vec::new(),
    };
    let (text, _) = expander.scan(src).map_err(|e| *e)?;
    Ok(if text == src {
        Cow::Borrowed(src)
    } else {
        Cow::Owned(text)
    })
}

fn assignment_shaped(text: &str) -> bool {
    text.split_once('=')
        .is_some_and(|(name, _)| Name::parse(name.strip_suffix('+').unwrap_or(name)).is_some())
}

impl<L: Fn(&str) -> Option<String>> Expander<L> {
    fn scan(&mut self, src: &str) -> PResult<(String, bool)> {
        let mut parser = Parser::new(src);
        let mut text = String::with_capacity(src.len());
        let mut copied = 0;
        let mut eligible = true;
        let mut cases: Vec<CaseState> = Vec::new();
        loop {
            let Ok(token) = parser.next_token() else {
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
                | TokenKind::LParen => eligible = true,
                TokenKind::CaseEnd(_) => {
                    if let Some(state) = cases.last_mut() {
                        *state = CaseState::Patterns;
                    }
                    eligible = false;
                }
                TokenKind::RParen => {
                    eligible = state == Some(CaseState::Patterns);
                    if eligible && let Some(state) = cases.last_mut() {
                        *state = CaseState::Body;
                    }
                }
                TokenKind::Redirect { .. } => {}
                TokenKind::Word(word) => {
                    if token.redirect_target {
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
                    if self.active.len() >= MAX_CHAIN {
                        return Err(parser.err(
                            false,
                            Code::Nesting,
                            "aliases are nested too deeply",
                            (token.start, token.end),
                            "",
                        ));
                    }
                    text.push_str(&src[copied..span.start]);
                    self.active.push(name.to_string());
                    let (inner, next_eligible) = self.scan(&value)?;
                    self.active.pop();
                    eligible = next_eligible || inner.ends_with([' ', '\t']);
                    text.push_str(&inner);
                    copied = span.end;
                }
            }
        }
        text.push_str(&src[copied..]);
        Ok((text, eligible))
    }
}
