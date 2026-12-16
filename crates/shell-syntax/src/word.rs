use crate::ast::{
    Arith, ArrayElement, DefaultKind, ListItem, Name, Param, ParamExpansion, ParamOp, ReplaceMode,
    Special, Subscript, Word, WordPart,
};
use crate::lexer::{AssignHead, PResult, SyntaxError};
use crate::parser::{Coords, Op, Parser, Stop};
use crate::scan;
use crate::span::Span;

pub(crate) fn plain_text(word: &Word) -> Option<&str> {
    match word.parts.as_slice() {
        [WordPart::Literal { text, .. }] => Some(text),
        _ => None,
    }
}

pub(crate) fn merge_literals(parts: &mut Vec<WordPart>) {
    parts.dedup_by(|cur, prev| match (cur, prev) {
        (
            WordPart::Literal { text, span },
            WordPart::Literal {
                text: prev_text,
                span: prev_span,
            },
        ) => {
            prev_text.push_str(text);
            *prev_span = prev_span.merge(*span);
            true
        }
        _ => false,
    });
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mode {
    Command,
    Regex,
    Elem,
    Index,
    Subscript,
    AssignSubscript,
    Arith,
    Operand { dq: bool, slash: bool },
}

impl Mode {
    fn stops(self, b: u8) -> bool {
        match self {
            Mode::Command => matches!(
                b,
                b' ' | b'\t' | b'\r' | b'\n' | b'|' | b'&' | b';' | b'(' | b')' | b'<' | b'>'
            ),
            Mode::Index => matches!(
                b,
                b' ' | b'\t'
                    | b'\r'
                    | b'\n'
                    | b'|'
                    | b'&'
                    | b';'
                    | b'('
                    | b')'
                    | b'<'
                    | b'>'
                    | b']'
            ),
            Mode::Regex => matches!(b, b' ' | b'\t' | b'\r' | b'\n'),
            Mode::Elem => matches!(b, b' ' | b'\t' | b'\r' | b'\n' | b')'),
            Mode::Subscript => b == b']',
            Mode::AssignSubscript => false,
            Mode::Arith => matches!(
                b,
                b' ' | b'\t'
                    | b'\r'
                    | b'\n'
                    | b'+'
                    | b'-'
                    | b'*'
                    | b'/'
                    | b'%'
                    | b'<'
                    | b'>'
                    | b'='
                    | b'!'
                    | b'&'
                    | b'|'
                    | b'^'
                    | b'~'
                    | b'?'
                    | b':'
                    | b','
                    | b')'
                    | b'}'
            ),
            Mode::Operand { slash, .. } => b == b'}' || (slash && b == b'/'),
        }
    }

    fn in_dq(self) -> bool {
        matches!(self, Mode::Operand { dq: true, .. })
    }

    fn special(self, b: u8, colon: bool) -> bool {
        self.stops(b)
            || matches!(b, b'\\' | b'$' | b'`' | b'"' | b'(')
            || (b == b'\'' && !self.in_dq())
            || (colon && b == b':')
            || (self == Mode::Regex && b == b')')
            || (self == Mode::AssignSubscript && matches!(b, b'[' | b']'))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DqEnd {
    Quote,
    Heredoc,
}

fn push_literal(parts: &mut Vec<WordPart>, floor: usize, text: &str, span: Span) {
    if text.is_empty() {
        return;
    }
    if parts.len() > floor
        && let Some(WordPart::Literal {
            text: prev,
            span: prev_span,
        }) = parts.last_mut()
    {
        prev.push_str(text);
        *prev_span = prev_span.merge(span);
        return;
    }
    parts.push(WordPart::Literal {
        text: text.to_string(),
        span,
    });
}

fn push_part(parts: &mut Vec<WordPart>, floor: usize, part: WordPart) {
    match part {
        WordPart::Literal { text, span } => push_literal(parts, floor, &text, span),
        other => parts.push(other),
    }
}

fn is_name_byte(b: u8) -> bool {
    b == b'_' || b.is_ascii_alphanumeric()
}

impl<'a> Parser<'a> {
    pub(crate) fn lex_command_word(&mut self) -> PResult<(Word, Option<AssignHead>)> {
        let start = self.pos;
        let (parts, head) = self.word_parts(Mode::Command, true)?;
        let span = self.sp(start, self.pos);
        Ok((Word { parts, span }, head))
    }

    pub(crate) fn lex_test_word(&mut self) -> PResult<Word> {
        let start = self.pos;
        let (parts, _) = self.word_parts(Mode::Command, false)?;
        let span = self.sp(start, self.pos);
        Ok(Word { parts, span })
    }

    pub(crate) fn lex_regex_word(&mut self) -> PResult<Word> {
        while self
            .byte()
            .is_some_and(|b| matches!(b, b' ' | b'\t' | b'\r' | b'\n'))
        {
            self.pos += 1;
        }
        let start = self.pos;
        let (parts, _) = self.word_parts(Mode::Regex, false)?;
        if parts.is_empty() {
            return Err(self.err(
                "E_TEST_SYNTAX",
                "expected a regular expression after `=~`",
                start,
                start,
                None,
            ));
        }
        let span = self.sp(start, self.pos);
        Ok(Word { parts, span })
    }

    fn assign_head(&mut self, parts: &mut Vec<WordPart>) -> PResult<Option<AssignHead>> {
        let start = self.pos;
        let mut name_end = start;
        if !self
            .byte_at(name_end)
            .is_some_and(|b| b == b'_' || b.is_ascii_alphabetic())
        {
            return Ok(None);
        }
        while self.byte_at(name_end).is_some_and(is_name_byte) {
            name_end += 1;
        }
        let Some(name) = Name::parse(self.slice(start, name_end)) else {
            return Ok(None);
        };
        match self.byte_at(name_end) {
            Some(b'=') | Some(b'+') => {
                let append = self.byte_at(name_end) == Some(b'+');
                let eq = name_end + usize::from(append);
                if self.byte_at(eq) != Some(b'=') {
                    return Ok(None);
                }
                self.pos = eq + 1;
                parts.push(WordPart::Literal {
                    text: self.slice(start, self.pos).to_string(),
                    span: self.sp(start, self.pos),
                });
                let value_start = self.pos;
                if self.byte() == Some(b'(') {
                    let array = self.lex_array()?;
                    parts.push(array);
                }
                Ok(Some(AssignHead {
                    name,
                    index: None,
                    append,
                    head_parts: 1,
                    value_start,
                }))
            }
            Some(b'[') => {
                self.pos = name_end + 1;
                parts.push(WordPart::Literal {
                    text: self.slice(start, self.pos).to_string(),
                    span: self.sp(start, self.pos),
                });
                let index_start = self.pos;
                if let Some(close) = scan::bracket_close(self.bytes, index_start, 0)
                    && close > index_start
                {
                    let append = self.bytes.get(close + 1) == Some(&b'+')
                        && self.bytes.get(close + 2) == Some(&b'=');
                    let eq = close + 1 + usize::from(append);
                    if self.bytes.get(eq) == Some(&b'=') {
                        let (index_parts, _) = self.word_parts(Mode::AssignSubscript, false)?;
                        let index = Word {
                            parts: index_parts.clone(),
                            span: self.sp(index_start, self.pos),
                        };
                        parts.extend(index_parts);
                        let tail_start = self.pos;
                        self.pos = eq + 1;
                        parts.push(WordPart::Literal {
                            text: self.slice(tail_start, self.pos).to_string(),
                            span: self.sp(tail_start, self.pos),
                        });
                        return Ok(Some(AssignHead {
                            name,
                            index: Some(index),
                            append,
                            head_parts: parts.len(),
                            value_start: self.pos,
                        }));
                    }
                }
                let (index_parts, _) = self.word_parts(Mode::Index, false)?;
                let index_end = self.pos;
                let closes = self.byte() == Some(b']');
                let append = closes && self.byte_at(self.pos + 1) == Some(b'+');
                let eq = self.pos + 1 + usize::from(append);
                let assignment =
                    closes && !index_parts.is_empty() && self.byte_at(eq) == Some(b'=');
                if !assignment {
                    for part in index_parts {
                        push_part(parts, 0, part);
                    }
                    if closes {
                        self.pos += 1;
                        let at = self.pos - 1;
                        push_literal(parts, 0, "]", self.sp(at, self.pos));
                    }
                    return Ok(None);
                }
                let index = Word {
                    parts: index_parts.clone(),
                    span: self.sp(index_start, index_end),
                };
                parts.extend(index_parts);
                let tail_start = self.pos;
                self.pos = eq + 1;
                parts.push(WordPart::Literal {
                    text: self.slice(tail_start, self.pos).to_string(),
                    span: self.sp(tail_start, self.pos),
                });
                Ok(Some(AssignHead {
                    name,
                    index: Some(index),
                    append,
                    head_parts: parts.len(),
                    value_start: self.pos,
                }))
            }
            _ => Ok(None),
        }
    }

    fn try_tilde(&mut self, mode: Mode, colon: bool) -> Option<WordPart> {
        if self.byte() != Some(b'~')
            || !matches!(
                mode,
                Mode::Command | Mode::Elem | Mode::Operand { dq: false, .. }
            )
        {
            return None;
        }
        let start = self.pos;
        let mut end = start + 1;
        while self
            .byte_at(end)
            .is_some_and(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'+'))
        {
            end += 1;
        }
        let valid = match self.byte_at(end) {
            None | Some(b'/') => true,
            Some(b':') => colon,
            Some(b) => mode.stops(b),
        };
        if !valid {
            return None;
        }
        let user = self.slice(start + 1, end);
        self.pos = end;
        Some(WordPart::Tilde {
            user: (!user.is_empty()).then(|| user.to_string()),
            span: self.sp(start, end),
        })
    }

    fn check_extglob(&self, at: usize, literal_end: usize) -> PResult<()> {
        let glob_byte = at
            .checked_sub(1)
            .and_then(|i| self.byte_at(i))
            .is_some_and(|b| matches!(b, b'?' | b'*' | b'+' | b'@' | b'!'));
        if self.lenient || !glob_byte || literal_end != at {
            return Ok(());
        }
        Err(self.err(
            "E_UNSUPPORTED",
            "extglob patterns such as `@(a|b)` are not supported",
            at - 1,
            at + 1,
            Some("use a `case` with several patterns, or run it explicitly with `bash -c '...'`"),
        ))
    }

    pub(crate) fn word_parts(
        &mut self,
        mode: Mode,
        assign: bool,
    ) -> PResult<(Vec<WordPart>, Option<AssignHead>)> {
        let mut parts: Vec<WordPart> = Vec::new();
        let mut head = None;
        let mut floor = 0;
        let mut literal_end = usize::MAX;
        let mut regex_depth = 0usize;
        let mut sub_depth = 0usize;
        let mut colon = false;
        if assign {
            head = self.assign_head(&mut parts)?;
            if head.is_some() {
                floor = parts.len();
                colon = true;
                if matches!(parts.last(), Some(WordPart::Array { .. })) {
                    return Ok((parts, head));
                }
            }
        }
        if (parts.is_empty() || head.is_some())
            && let Some(tilde) = self.try_tilde(mode, colon)
        {
            parts.push(tilde);
            floor = parts.len();
        }
        loop {
            let run = self.pos;
            while let Some(b) = self.byte() {
                if mode.special(b, colon) {
                    break;
                }
                self.pos += 1;
            }
            if self.pos > run {
                let span = self.sp(run, self.pos);
                push_literal(&mut parts, floor, self.slice(run, self.pos), span);
                literal_end = self.pos;
            }
            let Some(b) = self.byte() else { break };
            let at = self.pos;
            match b {
                b'\\' => self.lex_escape(mode, &mut parts, floor),
                b'\'' => {
                    let part = self.lex_single_quoted()?;
                    parts.push(part);
                }
                b'"' => {
                    self.pos += 1;
                    let inner = self.dq_parts(at, DqEnd::Quote)?;
                    parts.push(WordPart::DoubleQuoted {
                        parts: inner,
                        span: self.sp(at, self.pos),
                    });
                }
                b'$' => {
                    let part = self.lex_dollar(mode.in_dq())?;
                    push_part(&mut parts, floor, part);
                }
                b'`' => {
                    let part = self.lex_backtick(mode.in_dq())?;
                    parts.push(part);
                }
                b':' if colon => {
                    self.pos += 1;
                    let span = self.sp(at, self.pos);
                    push_literal(&mut parts, floor, ":", span);
                    literal_end = self.pos;
                    if let Some(tilde) = self.try_tilde(mode, colon) {
                        parts.push(tilde);
                        floor = parts.len();
                    }
                }
                b'<' | b'>' if mode == Mode::Command && self.byte_at(at + 1) == Some(b'(') => {
                    let part = self.lex_process_subst(b == b'>')?;
                    parts.push(part);
                }
                b'(' if mode == Mode::Regex => {
                    regex_depth += 1;
                    self.pos += 1;
                    push_literal(&mut parts, floor, "(", self.sp(at, self.pos));
                    literal_end = self.pos;
                }
                b')' if mode == Mode::Regex => {
                    regex_depth = regex_depth.saturating_sub(1);
                    self.pos += 1;
                    push_literal(&mut parts, floor, ")", self.sp(at, self.pos));
                    literal_end = self.pos;
                }
                b'(' => {
                    self.check_extglob(at, literal_end)?;
                    if mode.stops(b) {
                        break;
                    }
                    self.pos += 1;
                    push_literal(&mut parts, floor, "(", self.sp(at, self.pos));
                    literal_end = self.pos;
                }
                b'[' if mode == Mode::AssignSubscript => {
                    sub_depth += 1;
                    self.pos += 1;
                    push_literal(&mut parts, floor, "[", self.sp(at, self.pos));
                    literal_end = self.pos;
                }
                b']' if mode == Mode::AssignSubscript => {
                    if sub_depth == 0 {
                        break;
                    }
                    sub_depth -= 1;
                    self.pos += 1;
                    push_literal(&mut parts, floor, "]", self.sp(at, self.pos));
                    literal_end = self.pos;
                }
                _ if mode.stops(b) && !(mode == Mode::Regex && regex_depth > 0) => break,
                _ => {
                    let len = self.char_at(at).map_or(1, char::len_utf8);
                    self.pos += len;
                    let span = self.sp(at, self.pos);
                    push_literal(&mut parts, floor, self.slice(at, self.pos), span);
                    literal_end = self.pos;
                }
            }
        }
        Ok((parts, head))
    }

    fn lex_escape(&mut self, mode: Mode, parts: &mut Vec<WordPart>, floor: usize) {
        let at = self.pos;
        match self.byte_at(at + 1) {
            None => {
                self.dangling |= mode == Mode::Command;
                self.pos += 1;
                push_literal(parts, floor, "\\", self.sp(at, self.pos));
            }
            Some(b'\n') => self.pos += 2,
            Some(_) => {
                let ch = self.char_at(at + 1).unwrap_or('\\');
                if mode.in_dq() && !matches!(ch, '$' | '`' | '"' | '\\' | '}') {
                    self.pos += 1;
                    push_literal(parts, floor, "\\", self.sp(at, self.pos));
                } else {
                    self.pos = at + 1 + ch.len_utf8();
                    parts.push(WordPart::Escaped {
                        ch,
                        span: self.sp(at, self.pos),
                    });
                }
            }
        }
    }

    fn lex_single_quoted(&mut self) -> PResult<WordPart> {
        let start = self.pos;
        let body = start + 1;
        let close = self
            .bytes
            .get(body..)
            .and_then(|rest| rest.iter().position(|&b| b == b'\''));
        let Some(offset) = close else {
            self.pos = self.bytes.len();
            return Err(self.eof_err(
                "E_UNCLOSED_SINGLE_QUOTE",
                "unterminated single-quoted string",
                start,
                start + 1,
                Some("add a closing `'`"),
            ));
        };
        self.pos = body + offset + 1;
        Ok(WordPart::SingleQuoted {
            text: self.slice(body, body + offset).to_string(),
            span: self.sp(start, self.pos),
        })
    }

    pub(crate) fn dq_parts(&mut self, open: usize, end: DqEnd) -> PResult<Vec<WordPart>> {
        let mut parts = Vec::new();
        loop {
            let run = self.pos;
            while let Some(b) = self.byte() {
                if matches!(b, b'$' | b'`' | b'\\') || (end == DqEnd::Quote && b == b'"') {
                    break;
                }
                self.pos += 1;
            }
            if self.pos > run {
                let span = self.sp(run, self.pos);
                push_literal(&mut parts, 0, self.slice(run, self.pos), span);
            }
            let at = self.pos;
            match self.byte() {
                None => {
                    if end == DqEnd::Heredoc {
                        return Ok(parts);
                    }
                    return Err(self.eof_err(
                        "E_UNCLOSED_DOUBLE_QUOTE",
                        "unterminated double-quoted string",
                        open,
                        open + 1,
                        Some("add a closing `\"`"),
                    ));
                }
                Some(b'"') => {
                    self.pos += 1;
                    return Ok(parts);
                }
                Some(b'$') => {
                    let part = self.lex_dollar(true)?;
                    push_part(&mut parts, 0, part);
                }
                Some(b'`') => {
                    let part = self.lex_backtick(true)?;
                    parts.push(part);
                }
                _ => match self.byte_at(at + 1) {
                    Some(b'\n') => self.pos += 2,
                    Some(c)
                        if matches!(c, b'$' | b'`' | b'\\')
                            || (end == DqEnd::Quote && c == b'"') =>
                    {
                        self.pos += 2;
                        parts.push(WordPart::Escaped {
                            ch: char::from(c),
                            span: self.sp(at, self.pos),
                        });
                    }
                    _ => {
                        self.pos += 1;
                        push_literal(&mut parts, 0, "\\", self.sp(at, self.pos));
                    }
                },
            }
        }
    }

    pub(crate) fn lex_dollar(&mut self, in_dq: bool) -> PResult<WordPart> {
        let start = self.pos;
        self.pos += 1;
        let literal = |p: &Self| WordPart::Literal {
            text: "$".to_string(),
            span: p.sp(start, start + 1),
        };
        let Some(b) = self.byte() else {
            return Ok(literal(self));
        };
        match b {
            b'(' => {
                if self.byte_at(self.pos + 1) == Some(b'(') && self.arith_closes(self.pos + 2) {
                    self.pos += 2;
                    let expr = self.nested(|p| {
                        let expr = p.arith_or_zero()?;
                        p.arith_blanks();
                        if p.eat(b"))") {
                            Ok(expr)
                        } else {
                            Err(p.arith_error("expected `))` to close `$((`"))
                        }
                    })?;
                    Ok(WordPart::Arith {
                        expr,
                        span: self.sp(start, self.pos),
                    })
                } else {
                    self.pos += 1;
                    let body = self.comsub_body(start)?;
                    Ok(WordPart::CommandSubst {
                        body,
                        span: self.sp(start, self.pos),
                    })
                }
            }
            b'{' => {
                self.pos += 1;
                self.nested(|p| p.brace_body(start, in_dq))
            }
            b'\'' if !in_dq => self.lex_ansi_c(start),
            b'"' if !in_dq => {
                self.pos += 1;
                let parts = self.dq_parts(start + 1, DqEnd::Quote)?;
                Ok(WordPart::DoubleQuoted {
                    parts,
                    span: self.sp(start, self.pos),
                })
            }
            b'@' | b'*' | b'#' | b'?' | b'-' | b'$' | b'!' => {
                self.pos += 1;
                Ok(self.simple_param(Self::special_for(b), start))
            }
            b'0'..=b'9' => {
                self.pos += 1;
                let param = if b == b'0' {
                    Param::Special(Special::ShellName)
                } else {
                    Param::Positional(u32::from(b - b'0'))
                };
                Ok(self.simple_param(param, start))
            }
            _ if b == b'_' || b.is_ascii_alphabetic() => {
                let name_start = self.pos;
                while self.byte().is_some_and(is_name_byte) {
                    self.pos += 1;
                }
                match Name::parse(self.slice(name_start, self.pos)) {
                    Some(name) => Ok(self.simple_param(Param::Named(name), start)),
                    None => Ok(literal(self)),
                }
            }
            _ => Ok(literal(self)),
        }
    }

    fn special_for(b: u8) -> Param {
        Param::Special(match b {
            b'@' => Special::All,
            b'*' => Special::Joined,
            b'#' => Special::Count,
            b'?' => Special::Status,
            b'-' => Special::Flags,
            b'$' => Special::ShellPid,
            _ => Special::LastBackground,
        })
    }

    fn simple_param(&self, param: Param, start: usize) -> WordPart {
        WordPart::Param(Box::new(ParamExpansion {
            param,
            op: ParamOp::Get,
            span: self.sp(start, self.pos),
        }))
    }

    fn comsub_body(&mut self, start: usize) -> PResult<Vec<ListItem>> {
        self.nested(|p| {
            let items = p.parse_items(Stop::RPAREN)?;
            if p.look()?.op == Op::RParen {
                p.bump();
                return Ok(items);
            }
            Err(p.eof_err(
                "E_UNCLOSED_SUBST",
                "unterminated command substitution",
                start,
                start + 2,
                Some("add a closing `)`"),
            ))
        })
    }

    fn lex_process_subst(&mut self, output: bool) -> PResult<WordPart> {
        let start = self.pos;
        self.pos += 2;
        let body = self.comsub_body(start)?;
        Ok(WordPart::ProcessSubst {
            output,
            body,
            span: self.sp(start, self.pos),
        })
    }

    fn lex_backtick(&mut self, in_dq: bool) -> PResult<WordPart> {
        let start = self.pos;
        self.pos += 1;
        let mut text = String::new();
        let mut map: Vec<usize> = Vec::new();
        loop {
            let at = self.pos;
            match self.byte() {
                None => {
                    return Err(self.eof_err(
                        "E_UNCLOSED_BACKTICK",
                        "unterminated backtick command substitution",
                        start,
                        start + 1,
                        Some("add a closing `` ` ``"),
                    ));
                }
                Some(b'`') => break,
                Some(b'\\')
                    if self.byte_at(at + 1).is_some_and(|c| {
                        matches!(c, b'\\' | b'$' | b'`') || (in_dq && c == b'"')
                    }) =>
                {
                    text.push(char::from(self.byte_at(at + 1).unwrap_or(b'\\')));
                    map.push(self.coords.at(at + 1));
                    self.pos += 2;
                }
                Some(_) => {
                    let ch = self.char_at(at).unwrap_or('\0');
                    text.push(ch);
                    for i in 0..ch.len_utf8() {
                        map.push(self.coords.at(at + i));
                    }
                    self.pos += ch.len_utf8();
                }
            }
        }
        map.push(self.coords.at(self.pos));
        self.pos += 1;
        let mut child = self.child(&text, Coords::Map(map));
        let result = child.parse_items(Stop::NONE);
        self.incomplete |= child.incomplete;
        Ok(WordPart::CommandSubst {
            body: result?,
            span: self.sp(start, self.pos),
        })
    }

    fn lex_ansi_c(&mut self, start: usize) -> PResult<WordPart> {
        self.pos += 1;
        let mut out: Vec<u8> = Vec::new();
        loop {
            let Some(b) = self.byte() else {
                return Err(self.unclosed_ansi(start));
            };
            self.pos += 1;
            match b {
                b'\'' => break,
                b'\\' => {
                    let Some(c) = self.byte() else {
                        return Err(self.unclosed_ansi(start));
                    };
                    self.pos += 1;
                    self.ansi_escape(c, &mut out);
                }
                _ => out.push(b),
            }
        }
        if let Some(nul) = out.iter().position(|&b| b == 0) {
            out.truncate(nul);
        }
        let text = match String::from_utf8(out) {
            Ok(text) => text,
            Err(err) => String::from_utf8_lossy(err.as_bytes()).into_owned(),
        };
        Ok(WordPart::SingleQuoted {
            text,
            span: self.sp(start, self.pos),
        })
    }

    fn unclosed_ansi(&mut self, start: usize) -> Box<SyntaxError> {
        self.pos = self.bytes.len();
        self.eof_err(
            "E_UNCLOSED_SINGLE_QUOTE",
            "unterminated `$'...'` string",
            start,
            start + 2,
            Some("add a closing `'`"),
        )
    }

    fn hex_run(&mut self, max: usize) -> Option<u32> {
        let mut value = 0u32;
        let mut count = 0;
        while count < max
            && let Some(digit) = self.byte().and_then(|b| char::from(b).to_digit(16))
        {
            value = value.wrapping_mul(16).wrapping_add(digit);
            self.pos += 1;
            count += 1;
        }
        (count > 0).then_some(value)
    }

    fn ansi_escape(&mut self, c: u8, out: &mut Vec<u8>) {
        match c {
            b'n' => out.push(b'\n'),
            b't' => out.push(b'\t'),
            b'a' => out.push(7),
            b'b' => out.push(8),
            b'e' | b'E' => out.push(27),
            b'f' => out.push(12),
            b'r' => out.push(b'\r'),
            b'v' => out.push(11),
            b'\\' | b'\'' | b'"' | b'?' => out.push(c),
            b'x' => match self.hex_run(2) {
                Some(v) => out.push(v as u8),
                None => out.extend_from_slice(b"\\x"),
            },
            b'u' | b'U' => {
                let max = if c == b'u' { 4 } else { 8 };
                match self.hex_run(max) {
                    Some(v) => {
                        let ch = char::from_u32(v).unwrap_or(char::REPLACEMENT_CHARACTER);
                        let mut buf = [0u8; 4];
                        out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
                    }
                    None => {
                        out.push(b'\\');
                        out.push(c);
                    }
                }
            }
            b'0'..=b'7' => {
                let mut value = u32::from(c - b'0');
                let mut count = 1;
                while count < 3
                    && let Some(d) = self.byte().filter(|b| matches!(b, b'0'..=b'7'))
                {
                    value = value * 8 + u32::from(d - b'0');
                    self.pos += 1;
                    count += 1;
                }
                out.push(value as u8);
            }
            b'c' => match self.byte() {
                Some(next) => {
                    self.pos += 1;
                    out.push(next & 0x1f);
                }
                None => out.extend_from_slice(b"\\c"),
            },
            _ => {
                out.push(b'\\');
                out.push(c);
            }
        }
    }

    fn unclosed_brace(&mut self, start: usize) -> Box<SyntaxError> {
        self.eof_err(
            "E_UNCLOSED_BRACE",
            "unterminated `${...}` expansion",
            start,
            start + 2,
            Some("add a closing `}`"),
        )
    }

    fn bad_subst(&self, start: usize) -> Box<SyntaxError> {
        let end = self
            .char_at(self.pos)
            .map_or(self.pos, |c| self.pos + c.len_utf8());
        self.err(
            "E_BAD_SUBST",
            "bad substitution",
            start,
            end,
            Some("check the parameter name and the operator after it"),
        )
    }

    fn unsupported_param(&self, start: usize, what: &str, hint: &str) -> Box<SyntaxError> {
        self.err(
            "E_UNSUPPORTED",
            what,
            start,
            self.pos.max(start),
            Some(hint),
        )
    }

    fn brace_body(&mut self, start: usize, in_dq: bool) -> PResult<WordPart> {
        let mut length = false;
        let mut indirect = false;
        match self.byte() {
            None => return Err(self.unclosed_brace(start)),
            Some(b'#')
                if self.byte_at(self.pos + 1).is_some_and(|n| {
                    n.is_ascii_alphanumeric() || matches!(n, b'_' | b'@' | b'*')
                }) =>
            {
                self.pos += 1;
                length = true;
            }
            Some(b'!')
                if self
                    .byte_at(self.pos + 1)
                    .is_some_and(|n| n == b'_' || n.is_ascii_alphanumeric()) =>
            {
                self.pos += 1;
                indirect = true;
            }
            _ => {}
        }
        let param = self.brace_param(start)?;
        let op = if length {
            self.expect_close_brace(start)?;
            ParamOp::Length
        } else if indirect {
            let keys = matches!(
                param,
                Param::Element {
                    index: Subscript::All | Subscript::Joined,
                    ..
                }
            );
            match self.byte() {
                Some(b'}') => {
                    self.pos += 1;
                    if keys {
                        ParamOp::Keys
                    } else {
                        ParamOp::Indirect
                    }
                }
                None => return Err(self.unclosed_brace(start)),
                Some(b'*' | b'@') => {
                    return Err(self.unsupported_param(
                        start,
                        "`${!prefix*}` name listing is not supported",
                        "list variables with `compgen -v prefix` or run it explicitly with `bash -c '...'`",
                    ));
                }
                Some(_) => {
                    return Err(self.unsupported_param(
                        start,
                        "an operator after `${!name` is not supported",
                        "expand the indirection into a variable first, then apply the operator",
                    ));
                }
            }
        } else {
            self.brace_op(start, in_dq)?
        };
        Ok(WordPart::Param(Box::new(ParamExpansion {
            param,
            op,
            span: self.sp(start, self.pos),
        })))
    }

    fn expect_close_brace(&mut self, start: usize) -> PResult<()> {
        match self.byte() {
            Some(b'}') => {
                self.pos += 1;
                Ok(())
            }
            None => Err(self.unclosed_brace(start)),
            Some(_) => Err(self.bad_subst(start)),
        }
    }

    fn brace_param(&mut self, start: usize) -> PResult<Param> {
        let Some(b) = self.byte() else {
            return Err(self.unclosed_brace(start));
        };
        if b == b'_' || b.is_ascii_alphabetic() {
            let name_start = self.pos;
            while self.byte().is_some_and(is_name_byte) {
                self.pos += 1;
            }
            let Some(name) = Name::parse(self.slice(name_start, self.pos)) else {
                return Err(self.bad_subst(start));
            };
            if self.byte() == Some(b'[') {
                let index = self.subscript(start)?;
                return Ok(Param::Element { name, index });
            }
            return Ok(Param::Named(name));
        }
        if b.is_ascii_digit() {
            let digits_start = self.pos;
            while self.byte().is_some_and(|c| c.is_ascii_digit()) {
                self.pos += 1;
            }
            return match self.slice(digits_start, self.pos).parse::<u32>() {
                Ok(0) => Ok(Param::Special(Special::ShellName)),
                Ok(n) => Ok(Param::Positional(n)),
                Err(_) => Err(self.bad_subst(start)),
            };
        }
        if matches!(b, b'@' | b'*' | b'#' | b'?' | b'-' | b'$' | b'!') {
            self.pos += 1;
            return Ok(Self::special_for(b));
        }
        Err(self.bad_subst(start))
    }

    fn subscript(&mut self, start: usize) -> PResult<Subscript> {
        self.pos += 1;
        if matches!(self.byte(), Some(b'@' | b'*')) && self.byte_at(self.pos + 1) == Some(b']') {
            let all = self.byte() == Some(b'@');
            self.pos += 2;
            return Ok(if all {
                Subscript::All
            } else {
                Subscript::Joined
            });
        }
        let key_start = self.pos;
        let (parts, _) = self.word_parts(Mode::Subscript, false)?;
        match self.byte() {
            Some(b']') if !parts.is_empty() => {
                let span = self.sp(key_start, self.pos);
                self.pos += 1;
                Ok(Subscript::Key(Word { parts, span }))
            }
            None => Err(self.unclosed_brace(start)),
            Some(_) => Err(self.bad_subst(start)),
        }
    }

    fn operand(&mut self, start: usize, in_dq: bool, slash: bool) -> PResult<Word> {
        let word_start = self.pos;
        let (parts, _) = self.word_parts(Mode::Operand { dq: in_dq, slash }, false)?;
        let span = self.sp(word_start, self.pos);
        if self.byte().is_none() {
            return Err(self.unclosed_brace(start));
        }
        Ok(Word { parts, span })
    }

    fn operand_close(&mut self, start: usize, in_dq: bool) -> PResult<Word> {
        let word = self.operand(start, in_dq, false)?;
        self.pos += 1;
        Ok(word)
    }

    fn brace_op(&mut self, start: usize, in_dq: bool) -> PResult<ParamOp> {
        let Some(b) = self.byte() else {
            return Err(self.unclosed_brace(start));
        };
        let default_kind = |c: u8| match c {
            b'-' => DefaultKind::Use,
            b'=' => DefaultKind::Assign,
            b'?' => DefaultKind::Error,
            _ => DefaultKind::Alternative,
        };
        match b {
            b'}' => {
                self.pos += 1;
                Ok(ParamOp::Get)
            }
            b':' => match self.byte_at(self.pos + 1) {
                Some(c @ (b'-' | b'=' | b'?' | b'+')) => {
                    self.pos += 2;
                    let word = self.operand_close(start, in_dq)?;
                    Ok(ParamOp::Default {
                        kind: default_kind(c),
                        null_too: true,
                        word,
                    })
                }
                _ => {
                    self.pos += 1;
                    let offset = self.arith_or_zero()?;
                    self.arith_blanks();
                    let length = if self.byte() == Some(b':') {
                        self.pos += 1;
                        Some(self.arith_or_zero()?)
                    } else {
                        None
                    };
                    self.arith_blanks();
                    self.expect_close_brace(start)?;
                    Ok(ParamOp::Slice { offset, length })
                }
            },
            b'-' | b'=' | b'?' | b'+' => {
                self.pos += 1;
                let word = self.operand_close(start, in_dq)?;
                Ok(ParamOp::Default {
                    kind: default_kind(b),
                    null_too: false,
                    word,
                })
            }
            b'#' | b'%' => {
                self.pos += 1;
                let longest = self.eat(&[b]);
                let pattern = self.operand_close(start, in_dq)?;
                Ok(if b == b'#' {
                    ParamOp::TrimPrefix { longest, pattern }
                } else {
                    ParamOp::TrimSuffix { longest, pattern }
                })
            }
            b'/' => {
                self.pos += 1;
                let mode = match self.byte() {
                    Some(b'/') => {
                        self.pos += 1;
                        ReplaceMode::All
                    }
                    Some(b'#') => {
                        self.pos += 1;
                        ReplaceMode::Prefix
                    }
                    Some(b'%') => {
                        self.pos += 1;
                        ReplaceMode::Suffix
                    }
                    _ => ReplaceMode::First,
                };
                let pattern = self.operand(start, in_dq, true)?;
                let replacement = if self.byte() == Some(b'/') {
                    self.pos += 1;
                    self.operand_close(start, in_dq)?
                } else {
                    self.pos += 1;
                    Word {
                        parts: Vec::new(),
                        span: self.sp(self.pos - 1, self.pos - 1),
                    }
                };
                Ok(ParamOp::Replace {
                    mode,
                    pattern,
                    replacement,
                })
            }
            b'^' | b',' => {
                self.pos += 1;
                let all = self.eat(&[b]);
                match self.byte() {
                    Some(b'}') => {
                        self.pos += 1;
                        Ok(ParamOp::Case {
                            upper: b == b'^',
                            all,
                        })
                    }
                    None => Err(self.unclosed_brace(start)),
                    Some(_) => Err(self.unsupported_param(
                        start,
                        "a pattern after `^` or `,` in `${...}` is not supported",
                        "apply the case change to the whole value, or run it explicitly with `bash -c '...'`",
                    )),
                }
            }
            b'@' => {
                self.pos += 1;
                match (self.byte(), self.byte_at(self.pos + 1)) {
                    (Some(b'Q'), Some(b'}')) => {
                        self.pos += 2;
                        Ok(ParamOp::Quote)
                    }
                    (None, _) => Err(self.unclosed_brace(start)),
                    _ => Err(self.unsupported_param(
                        start,
                        "only the `@Q` transformation is supported in `${...}`",
                        "run the other transformation explicitly with `bash -c '...'`",
                    )),
                }
            }
            _ => Err(self.bad_subst(start)),
        }
    }

    fn lex_array(&mut self) -> PResult<WordPart> {
        let start = self.pos;
        self.pos += 1;
        let elements = self.nested(|p| {
            let mut elements: Vec<ArrayElement> = Vec::new();
            loop {
                p.skip_array_blanks();
                match p.byte() {
                    None => {
                        return Err(p.eof_err(
                            "E_UNEXPECTED_EOF",
                            "unterminated array literal",
                            start,
                            start + 1,
                            Some("add a closing `)`"),
                        ));
                    }
                    Some(b')') => {
                        p.pos += 1;
                        return Ok(elements);
                    }
                    Some(_) => {}
                }
                let key = if p.byte() == Some(b'[') {
                    p.pos += 1;
                    let key_start = p.pos;
                    let (parts, _) = p.word_parts(Mode::Subscript, false)?;
                    let span = p.sp(key_start, p.pos);
                    if !p.eat(b"]=") {
                        return Err(p.err(
                            "E_BAD_ASSIGN",
                            "expected `]=` after the array key",
                            key_start - 1,
                            p.pos,
                            Some("write elements as `[key]=value`"),
                        ));
                    }
                    Some(Word { parts, span })
                } else {
                    None
                };
                let value_start = p.pos;
                let (parts, _) = p.word_parts(Mode::Elem, false)?;
                if parts.is_empty() && key.is_none() {
                    return Err(p.err(
                        "E_UNEXPECTED_TOKEN",
                        "unexpected character in array literal",
                        value_start,
                        value_start + 1,
                        None,
                    ));
                }
                let span = p.sp(value_start, p.pos);
                elements.push(ArrayElement {
                    key,
                    value: Word { parts, span },
                });
            }
        })?;
        Ok(WordPart::Array {
            elements,
            span: self.sp(start, self.pos),
        })
    }

    fn skip_array_blanks(&mut self) {
        while let Some(b) = self.byte() {
            match b {
                b' ' | b'\t' | b'\r' | b'\n' => self.pos += 1,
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

    pub(crate) fn arith_part(&mut self) -> PResult<Arith> {
        let at = self.pos;
        let part = self.lex_dollar(false)?;
        if self
            .byte()
            .is_some_and(|b| b == b'$' || b == b'_' || b.is_ascii_alphanumeric())
        {
            self.pos = at;
            let (parts, _) = self.word_parts(Mode::Arith, false)?;
            let span = self.sp(at, self.pos);
            return Ok(Arith::Expand(Word { parts, span }));
        }
        match part {
            WordPart::Param(param) => Ok(Arith::Param(param)),
            WordPart::CommandSubst { body, .. } => Ok(Arith::CommandSubst(body)),
            WordPart::Arith { expr, .. } => Ok(expr),
            _ => {
                self.pos = at + 1;
                Err(self.arith_error("expected a variable or number after `$`"))
            }
        }
    }
}
