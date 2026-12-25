use std::fmt;

use serde::Serialize;

use crate::ast::{Arith, CaseEnd, Name, RedirectKind, Word};
use crate::code::Code;
use crate::parser::Parser;
use crate::span::Span;
use crate::word::Mode;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SyntaxError {
    pub code: Code,
    pub message: String,
    pub span: Span,
    pub hint: Option<String>,
    #[serde(skip)]
    pub at_eof: bool,
    #[serde(skip)]
    pub delimiter: Option<String>,
    #[serde(skip)]
    pub effects: Option<Box<Arith>>,
}

impl fmt::Display for SyntaxError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for SyntaxError {}

pub(crate) type PResult<T> = Result<T, Box<SyntaxError>>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TokenKind {
    Word(Word),
    Pipe,
    PipeAmp,
    AndIf,
    OrIf,
    Semi,
    Amp,
    Newline,
    LParen,
    RParen,
    CaseEnd(CaseEnd),
    Redirect {
        fd: Option<u32>,
        kind: RedirectKind,
        strip_tabs: bool,
    },
    Eof,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Token {
    pub kind: TokenKind,
    pub span: Span,
    pub redirect_target: bool,
    pub(crate) start: usize,
    pub(crate) end: usize,
    pub(crate) head: Option<Box<AssignHead>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AssignHead {
    pub name: Name,
    pub index: Option<Word>,
    pub append: bool,
    pub head_parts: usize,
    pub value_start: usize,
}

#[derive(Clone, Copy, Default)]
pub(crate) enum NextWordRole {
    #[default]
    Plain,
    Target,
    Delimiter {
        strip_tabs: bool,
    },
}

fn redirect(kind: RedirectKind, strip_tabs: bool) -> TokenKind {
    TokenKind::Redirect {
        fd: None,
        kind,
        strip_tabs,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Skip {
    Newlines,
    Comments,
    NewlinesAndComments,
}

impl<'a> Parser<'a> {
    pub(crate) fn token(&self, kind: TokenKind, start: usize, end: usize) -> Token {
        Token {
            kind,
            span: self.sp(start, end),
            redirect_target: false,
            start,
            end,
            head: None,
        }
    }

    pub(crate) fn next_token(&mut self) -> Result<Token, SyntaxError> {
        let mut tok = self.lex().map_err(|e| *e)?;
        let role = std::mem::take(&mut self.next_role);
        match &tok.kind {
            TokenKind::Redirect {
                kind: RedirectKind::HereDoc,
                strip_tabs,
                ..
            } => {
                self.next_role = NextWordRole::Delimiter {
                    strip_tabs: *strip_tabs,
                };
            }
            TokenKind::Redirect { .. } => self.next_role = NextWordRole::Target,
            TokenKind::Word(word) => match role {
                NextWordRole::Plain => {}
                NextWordRole::Target => tok.redirect_target = true,
                NextWordRole::Delimiter { strip_tabs } => {
                    tok.redirect_target = true;
                    self.heredoc_range(word, (tok.start, tok.end), strip_tabs)
                        .map_err(|e| *e)?;
                }
            },
            _ => {}
        }
        Ok(tok)
    }

    pub fn tokenize(src: &'a str) -> Result<Vec<Token>, SyntaxError> {
        let mut parser = Self::new(src);
        let mut tokens = Vec::new();
        loop {
            let tok = parser.next_token()?;
            let eof = tok.kind == TokenKind::Eof;
            tokens.push(tok);
            if eof {
                return Ok(tokens);
            }
        }
    }
    pub(crate) fn blanks(&mut self, skip: Skip) {
        while let Some(b) = self.byte() {
            match b {
                b' ' | b'\t' | b'\r' => self.pos += 1,
                b'\n' if skip != Skip::Comments => self.pos += 1,
                b'\\' if self.byte_at(self.pos + 1) == Some(b'\n') => self.pos += 2,
                b'#' if skip != Skip::Newlines => {
                    while self.byte().is_some_and(|c| c != b'\n') {
                        self.pos += 1;
                    }
                }
                _ => break,
            }
        }
    }

    pub(crate) fn eat(&mut self, text: &[u8]) -> bool {
        let matched = self
            .bytes
            .get(self.pos..)
            .is_some_and(|rest| rest.starts_with(text));
        self.pos += if matched { text.len() } else { 0 };
        matched
    }

    fn operator(&self, at: usize) -> Option<(usize, TokenKind)> {
        use RedirectKind::*;
        let r = |len, kind, tabs| Some((len, redirect(kind, tabs)));
        match self.bytes.get(at..)? {
            [b'<' | b'>', b'(', ..] => None,
            [b'&', b'>', b'>', ..] => r(3, AppendBoth, false),
            [b'&', b'>', ..] => r(2, WriteBoth, false),
            [b'<', b'<', b'<', ..] => r(3, HereString, false),
            [b'<', b'<', b'-', ..] => r(3, HereDoc, true),
            [b'<', b'<', ..] => r(2, HereDoc, false),
            [b'<', b'&', ..] => r(2, DupRead, false),
            [b'<', b'>', ..] => r(2, ReadWrite, false),
            [b'<', ..] => r(1, Read, false),
            [b'>', b'>', ..] => r(2, Append, false),
            [b'>', b'&', ..] => r(2, DupWrite, false),
            [b'>', b'|', ..] => r(2, Clobber, false),
            [b'>', ..] => r(1, Write, false),
            [b'&', b'&', ..] => Some((2, TokenKind::AndIf)),
            [b'|', b'|', ..] => Some((2, TokenKind::OrIf)),
            [b'|', b'&', ..] => Some((2, TokenKind::PipeAmp)),
            [b';', b';', b'&', ..] => Some((3, TokenKind::CaseEnd(CaseEnd::TestNext))),
            [b';', b';', ..] => Some((2, TokenKind::CaseEnd(CaseEnd::Break))),
            [b';', b'&', ..] => Some((2, TokenKind::CaseEnd(CaseEnd::FallThrough))),
            [b'|', ..] => Some((1, TokenKind::Pipe)),
            [b'&', ..] => Some((1, TokenKind::Amp)),
            [b';', ..] => Some((1, TokenKind::Semi)),
            [b'(', ..] => Some((1, TokenKind::LParen)),
            [b')', ..] => Some((1, TokenKind::RParen)),
            _ => None,
        }
    }

    pub(crate) fn lex(&mut self) -> PResult<Token> {
        let test = self.in_test;
        self.blanks(if test { Skip::Newlines } else { Skip::Comments });
        let start = self.pos;
        let Some(b) = self.byte() else {
            return Ok(self.token(TokenKind::Eof, start, start));
        };
        if b == b'\n' {
            self.pos += 1;
            let end = self.pos;
            if let Some(resume) = self.resume.take() {
                self.pos = resume;
            }
            return Ok(self.token(TokenKind::Newline, start, end));
        }
        let word = self.lex_solid(start, b, test);
        self.leads = false;
        word
    }

    fn lex_solid(&mut self, start: usize, b: u8, test: bool) -> PResult<Token> {
        let at = if b.is_ascii_digit() && !test {
            start
                + self.bytes[start..]
                    .iter()
                    .take_while(|d| d.is_ascii_digit())
                    .count()
        } else if b == b'{' && !test {
            self.named_fd(start).unwrap_or(start)
        } else {
            start
        };
        let op = match b {
            b'{' if at > start => self.operator(at),
            b'<' | b'>' | b'&' | b'|' | b';' | b'(' | b')' | b'0'..=b'9' => self
                .operator(at)
                .filter(|_| at == start || matches!(self.byte_at(at), Some(b'<' | b'>'))),
            _ => None,
        };
        let Some((mut len, mut kind)) = op else {
            let (word, head) = self.word_parts(Mode::Command, !test)?;
            let span = self.sp(start, self.pos);
            let kind = TokenKind::Word(Word { parts: word, span });
            return Ok(Token {
                kind,
                span,
                redirect_target: false,
                start,
                end: self.pos,
                head: head.map(Box::new),
            });
        };
        if test {
            match (&kind, b) {
                (TokenKind::AndIf | TokenKind::OrIf | TokenKind::LParen | TokenKind::RParen, _) => {
                }
                (TokenKind::Redirect { .. }, b'<' | b'>') => {
                    let read = if b == b'<' {
                        RedirectKind::Read
                    } else {
                        RedirectKind::Write
                    };
                    (len, kind) = (1, redirect(read, false));
                }
                _ => {
                    return Err(self.err(
                        false,
                        Code::UnexpectedToken,
                        format!("unexpected `{}` inside `[[ ]]`", b as char),
                        (start, start + 1),
                        "use `&&` or `||` to combine tests",
                    ));
                }
            }
        }
        if let TokenKind::Redirect { fd, .. } = &mut kind
            && at > start
            && b != b'{'
        {
            let digits = self.slice(start, at);
            *fd = Some(digits.parse().map_err(|_| {
                self.err(
                    false,
                    Code::BadFd,
                    "file descriptor number is too large",
                    (start, at),
                    "",
                )
            })?);
        }
        self.pos = at + len;
        Ok(self.token(kind, start, self.pos))
    }

    fn named_fd(&self, start: usize) -> Option<usize> {
        let rest = self.bytes.get(start + 1..).unwrap_or_default();
        let n = rest
            .iter()
            .take_while(|b| b.is_ascii_alphanumeric() || **b == b'_')
            .count();
        let closes = match rest.get(n) {
            Some(b'[') => {
                n + rest[n..]
                    .iter()
                    .take_while(|b| !b" \t\n\"'`(){}<>|&;".contains(b))
                    .count()
            }
            _ => n,
        };
        let opens = self.byte_at(start) == Some(b'{')
            && (closes == n || closes > n + 2 && rest[closes - 1] == b']')
            && matches!(rest.get(closes..), Some([b'}', b'<' | b'>', ..]))
            && rest.get(closes + 2) != Some(&b'(');
        (opens && Name::parse(self.slice(start + 1, start + 1 + n)).is_some())
            .then_some(start + closes + 2)
    }
}

pub fn needs_more_input(src: &str) -> bool {
    let mut parser = Parser::new(src);
    match parser.parse_program() {
        Ok(_) => parser.dangling,
        Err(err) => err.at_eof,
    }
}
