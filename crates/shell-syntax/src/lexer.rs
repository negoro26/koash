use std::fmt;

use serde::{Deserialize, Serialize};

use crate::ast::{CaseEnd, Name, RedirectKind, Word};
use crate::parser::Parser;
use crate::span::Span;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyntaxError {
    pub code: String,
    pub message: String,
    pub span: Span,
    pub hint: Option<String>,
}

impl SyntaxError {
    pub fn new(
        code: impl Into<String>,
        message: impl Into<String>,
        span: Span,
        hint: Option<String>,
    ) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            span,
            hint,
        }
    }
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
    pub head: Option<AssignHead>,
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

pub struct Lexer<'a> {
    parser: Parser<'a>,
    heredoc_pending: Option<bool>,
}

impl<'a> Lexer<'a> {
    pub fn new(src: &'a str) -> Self {
        Self {
            parser: Parser::new(src),
            heredoc_pending: None,
        }
    }

    pub fn tokenize_all(&mut self) -> Result<Vec<Token>, SyntaxError> {
        let mut tokens = Vec::new();
        loop {
            let tok = self.next_token()?;
            let is_eof = tok.kind == TokenKind::Eof;
            tokens.push(tok);
            if is_eof {
                break;
            }
        }
        Ok(tokens)
    }

    pub fn next_token(&mut self) -> Result<Token, SyntaxError> {
        self.next_boxed().map_err(|e| *e)
    }

    fn next_boxed(&mut self) -> PResult<Token> {
        let tok = self.parser.lex()?;
        match &tok.kind {
            TokenKind::Redirect {
                kind: RedirectKind::HereDoc,
                strip_tabs,
                ..
            } => self.heredoc_pending = Some(*strip_tabs),
            TokenKind::Word(_) => {
                if let Some(strip) = self.heredoc_pending.take() {
                    let (delim, _) = self.parser.heredoc_delimiter(tok.start, tok.end);
                    self.parser
                        .locate_heredoc(&delim, strip, tok.start, tok.end)?;
                }
            }
            _ => self.heredoc_pending = None,
        }
        Ok(Token {
            span: self.parser.sp(tok.start, tok.end),
            kind: tok.kind,
        })
    }
}

impl<'a> Parser<'a> {
    pub(crate) fn skip_blanks(&mut self) {
        while let Some(b) = self.byte() {
            match b {
                b' ' | b'\t' | b'\r' => self.pos += 1,
                b'\\' if self.byte_at(self.pos + 1) == Some(b'\n') => self.pos += 2,
                b'#' => {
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
        if matched {
            self.pos += text.len();
        }
        matched
    }

    pub(crate) fn lex(&mut self) -> PResult<Tok> {
        if self.in_test {
            return self.lex_test();
        }
        self.skip_blanks();
        let start = self.pos;
        let Some(b) = self.byte() else {
            return Ok(Tok::plain(TokenKind::Eof, start, start));
        };
        let kind = match b {
            b'\n' => {
                self.pos += 1;
                let end = self.pos;
                if let Some(resume) = self.resume.take() {
                    self.pos = resume;
                }
                return Ok(Tok::plain(TokenKind::Newline, start, end));
            }
            b'|' => {
                if self.eat(b"||") {
                    TokenKind::OrIf
                } else if self.eat(b"|&") {
                    TokenKind::PipeAmp
                } else {
                    self.pos += 1;
                    TokenKind::Pipe
                }
            }
            b'&' => {
                if self.eat(b"&&") {
                    TokenKind::AndIf
                } else if self.eat(b"&>>") {
                    redirect(None, RedirectKind::AppendBoth, false)
                } else if self.eat(b"&>") {
                    redirect(None, RedirectKind::WriteBoth, false)
                } else {
                    self.pos += 1;
                    TokenKind::Amp
                }
            }
            b';' => {
                if self.eat(b";;&") {
                    TokenKind::CaseEnd(CaseEnd::TestNext)
                } else if self.eat(b";;") {
                    TokenKind::CaseEnd(CaseEnd::Break)
                } else if self.eat(b";&") {
                    TokenKind::CaseEnd(CaseEnd::FallThrough)
                } else {
                    self.pos += 1;
                    TokenKind::Semi
                }
            }
            b'(' => {
                self.pos += 1;
                TokenKind::LParen
            }
            b')' => {
                self.pos += 1;
                TokenKind::RParen
            }
            b'<' | b'>' if self.byte_at(self.pos + 1) != Some(b'(') => self.lex_redirect(None),
            b'0'..=b'9' => match self.fd_prefix() {
                Some((fd, op_pos)) => {
                    self.pos = op_pos;
                    let fd = fd.ok_or_else(|| {
                        self.err(
                            "E_BAD_FD",
                            "file descriptor number is too large",
                            start,
                            op_pos,
                            None,
                        )
                    })?;
                    self.lex_redirect(Some(fd))
                }
                None => return self.lex_word_token(start),
            },
            _ => return self.lex_word_token(start),
        };
        Ok(Tok::plain(kind, start, self.pos))
    }

    fn fd_prefix(&self) -> Option<(Option<u32>, usize)> {
        let mut end = self.pos;
        while self.byte_at(end).is_some_and(|b| b.is_ascii_digit()) {
            end += 1;
        }
        let op = self.byte_at(end)?;
        if !matches!(op, b'<' | b'>') || self.byte_at(end + 1) == Some(b'(') {
            return None;
        }
        let fd = self.slice(self.pos, end).parse::<u32>().ok();
        Some((fd, end))
    }

    fn lex_redirect(&mut self, fd: Option<u32>) -> TokenKind {
        if self.byte() == Some(b'<') {
            if self.eat(b"<<<") {
                redirect(fd, RedirectKind::HereString, false)
            } else if self.eat(b"<<-") {
                redirect(fd, RedirectKind::HereDoc, true)
            } else if self.eat(b"<<") {
                redirect(fd, RedirectKind::HereDoc, false)
            } else if self.eat(b"<&") {
                redirect(fd, RedirectKind::DupRead, false)
            } else if self.eat(b"<>") {
                redirect(fd, RedirectKind::ReadWrite, false)
            } else {
                self.pos += 1;
                redirect(fd, RedirectKind::Read, false)
            }
        } else if self.eat(b">>") {
            redirect(fd, RedirectKind::Append, false)
        } else if self.eat(b">&") {
            redirect(fd, RedirectKind::DupWrite, false)
        } else if self.eat(b">|") {
            redirect(fd, RedirectKind::Clobber, false)
        } else {
            self.pos += 1;
            redirect(fd, RedirectKind::Write, false)
        }
    }

    fn lex_word_token(&mut self, start: usize) -> PResult<Tok> {
        self.reject_named_fd(start)?;
        let (word, head) = self.lex_command_word()?;
        Ok(Tok {
            kind: TokenKind::Word(word),
            start,
            end: self.pos,
            head,
        })
    }

    fn reject_named_fd(&self, start: usize) -> PResult<()> {
        if self.lenient || self.byte_at(start) != Some(b'{') {
            return Ok(());
        }
        let mut end = start + 1;
        while self
            .byte_at(end)
            .is_some_and(|b| b == b'_' || b.is_ascii_alphanumeric())
        {
            end += 1;
        }
        let named = end > start + 1
            && self.byte_at(end) == Some(b'}')
            && matches!(self.byte_at(end + 1), Some(b'<' | b'>'))
            && self.byte_at(end + 2) != Some(b'(')
            && Name::parse(self.slice(start + 1, end)).is_some();
        if named {
            return Err(self.err(
                "E_UNSUPPORTED",
                "named file descriptor redirection `{name}>` is not supported",
                start,
                end + 1,
                Some("use an explicit descriptor number such as `3>file`, or run it with `bash -c '...'`"),
            ));
        }
        Ok(())
    }

    fn lex_test(&mut self) -> PResult<Tok> {
        while let Some(b) = self.byte() {
            match b {
                b' ' | b'\t' | b'\r' | b'\n' => self.pos += 1,
                b'\\' if self.byte_at(self.pos + 1) == Some(b'\n') => self.pos += 2,
                _ => break,
            }
        }
        let start = self.pos;
        let Some(b) = self.byte() else {
            return Ok(Tok::plain(TokenKind::Eof, start, start));
        };
        let kind = match b {
            b'&' if self.eat(b"&&") => TokenKind::AndIf,
            b'|' if self.eat(b"||") => TokenKind::OrIf,
            b'(' => {
                self.pos += 1;
                TokenKind::LParen
            }
            b')' => {
                self.pos += 1;
                TokenKind::RParen
            }
            b'<' | b'>' if self.byte_at(self.pos + 1) != Some(b'(') => {
                self.pos += 1;
                let kind = if b == b'<' {
                    RedirectKind::Read
                } else {
                    RedirectKind::Write
                };
                redirect(None, kind, false)
            }
            b'&' | b'|' | b';' => {
                return Err(self.err(
                    "E_UNEXPECTED_TOKEN",
                    format!("unexpected `{}` inside `[[ ]]`", b as char),
                    start,
                    start + 1,
                    Some("use `&&` or `||` to combine tests"),
                ));
            }
            _ => {
                let word = self.lex_test_word()?;
                return Ok(Tok {
                    kind: TokenKind::Word(word),
                    start,
                    end: self.pos,
                    head: None,
                });
            }
        };
        Ok(Tok::plain(kind, start, self.pos))
    }
}

fn redirect(fd: Option<u32>, kind: RedirectKind, strip_tabs: bool) -> TokenKind {
    TokenKind::Redirect {
        fd,
        kind,
        strip_tabs,
    }
}

pub fn line_continues(line: &str) -> bool {
    let mut parser = Parser::new(line);
    match parser.parse_program() {
        Ok(_) => parser.dangling,
        Err(_) => parser.incomplete,
    }
}
