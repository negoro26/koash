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
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AssignHead {
    pub name: Name,
    pub index: Option<Word>,
    pub append: bool,
    pub head_parts: usize,
    pub value_start: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Tok {
    pub kind: TokenKind,
    pub start: usize,
    pub end: usize,
    pub head: Option<Box<AssignHead>>,
}

impl Tok {
    pub(crate) fn plain(kind: TokenKind, start: usize, end: usize) -> Self {
        Self {
            kind,
            start,
            end,
            head: None,
        }
    }
}

#[derive(Clone, Copy)]
enum Role {
    Plain,
    Target,
    Delimiter { strip_tabs: bool },
}

pub struct Lexer<'a> {
    parser: Parser<'a>,
    next_role: Role,
}

impl<'a> Lexer<'a> {
    pub fn new(src: &'a str) -> Self {
        Self {
            parser: Parser::new(src),
            next_role: Role::Plain,
        }
    }

    pub fn tokenize_all(&mut self) -> Result<Vec<Token>, SyntaxError> {
        let mut tokens = Vec::new();
        loop {
            let tok = self.next_token()?;
            let eof = tok.kind == TokenKind::Eof;
            tokens.push(tok);
            if eof {
                return Ok(tokens);
            }
        }
    }

    pub fn next_token(&mut self) -> Result<Token, SyntaxError> {
        let tok = self.parser.lex().map_err(|e| *e)?;
        let role = std::mem::replace(&mut self.next_role, Role::Plain);
        let mut redirect_target = false;
        match &tok.kind {
            TokenKind::Redirect {
                kind: RedirectKind::HereDoc,
                strip_tabs,
                ..
            } => {
                self.next_role = Role::Delimiter {
                    strip_tabs: *strip_tabs,
                }
            }
            TokenKind::Redirect { .. } => self.next_role = Role::Target,
            TokenKind::Word(_) => match role {
                Role::Plain => {}
                Role::Target => redirect_target = true,
                Role::Delimiter { strip_tabs } => {
                    redirect_target = true;
                    self.parser
                        .heredoc_range(tok.start, tok.end, strip_tabs)
                        .map_err(|e| *e)?;
                }
            },
            _ => {}
        }
        Ok(Token {
            span: self.parser.sp(tok.start, tok.end),
            kind: tok.kind,
            redirect_target,
        })
    }
}

fn redirect(kind: RedirectKind, strip_tabs: bool) -> TokenKind {
    TokenKind::Redirect {
        fd: None,
        kind,
        strip_tabs,
    }
}

impl<'a> Parser<'a> {
    pub(crate) fn blanks(&mut self, newlines: bool, comments: bool) {
        while let Some(b) = self.byte() {
            match b {
                b' ' | b'\t' | b'\r' => self.pos += 1,
                b'\n' if newlines => self.pos += 1,
                b'\\' if self.byte_at(self.pos + 1) == Some(b'\n') => self.pos += 2,
                b'#' if comments => {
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

    pub(crate) fn lex(&mut self) -> PResult<Tok> {
        let test = self.in_test;
        self.blanks(test, !test);
        let start = self.pos;
        let Some(b) = self.byte() else {
            return Ok(Tok::plain(TokenKind::Eof, start, start));
        };
        if b == b'\n' {
            self.pos += 1;
            let end = self.pos;
            if let Some(resume) = self.resume.take() {
                self.pos = resume;
            }
            return Ok(Tok::plain(TokenKind::Newline, start, end));
        }
        let at = if b.is_ascii_digit() && !test {
            start
                + self.bytes[start..]
                    .iter()
                    .take_while(|d| d.is_ascii_digit())
                    .count()
        } else {
            start
        };
        let op = match b {
            b'<' | b'>' | b'&' | b'|' | b';' | b'(' | b')' | b'0'..=b'9' => self
                .operator(at)
                .filter(|_| at == start || matches!(self.byte_at(at), Some(b'<' | b'>'))),
            _ => None,
        };
        let Some((mut len, mut kind)) = op else {
            if !test {
                self.reject_named_fd(start)?;
            }
            let (word, head) = self.word_parts(Mode::Command, !test)?;
            let span = self.sp(start, self.pos);
            let kind = TokenKind::Word(Word { parts: word, span });
            return Ok(Tok {
                kind,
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
        Ok(Tok::plain(kind, start, self.pos))
    }

    fn reject_named_fd(&mut self, start: usize) -> PResult<()> {
        let rest = self.bytes.get(start + 1..).unwrap_or_default();
        let n = rest
            .iter()
            .take_while(|b| b.is_ascii_alphanumeric() || **b == b'_')
            .count();
        if self.byte_at(start) != Some(b'{')
            || n == 0
            || !matches!(rest.get(n..), Some([b'}', b'<' | b'>', ..]))
            || rest.get(n + 2) == Some(&b'(')
            || Name::parse(self.slice(start + 1, start + 1 + n)).is_none()
        {
            return Ok(());
        }
        Err(self.err(
            false,
            Code::Unsupported,
            "named file descriptor redirection `{name}>` is not supported",
            (start, start + n + 2),
            "use an explicit descriptor number such as `3>file`, or run it with `bash -c '...'`",
        ))
    }
}

pub fn needs_more_input(src: &str) -> bool {
    let mut parser = Parser::new(src);
    match parser.parse_program() {
        Ok(_) => parser.dangling,
        Err(err) => err.at_eof,
    }
}
