use crate::ast::{
    ArrayElement, DefaultKind, ListItem, Name, Param, ParamExpansion, ParamOp, ReplaceMode,
    Special, Subscript, Transform, Word, WordPart,
};
use crate::code::Code;
use crate::lexer::{AssignHead, PResult, Skip, SyntaxError};
use crate::parser::{Coords, NO_STOP, Op, Parser};
use crate::scan;
use crate::span::Span;

pub(crate) fn plain_text(word: &Word) -> Option<&str> {
    match word.parts.as_slice() {
        [WordPart::Literal { text, .. }] => Some(text),
        _ => None,
    }
}

pub(crate) fn merge_literals(parts: &mut Vec<WordPart>) {
    if parts.len() < 2 {
        return;
    }
    parts.dedup_by(|cur, prev| match (cur, prev) {
        (
            WordPart::Literal { text, span },
            WordPart::Literal {
                text: held,
                span: at,
            },
        ) => {
            held.push_str(text);
            *at = at.merge(*span);
            true
        }
        _ => false,
    });
}

const fn mask(set: &[u8]) -> u128 {
    let mut m = 0;
    let mut i = 0;
    while i < set.len() {
        m |= 1 << set[i];
        i += 1;
    }
    m
}

fn has(set: u128, b: u8) -> bool {
    b < 128 && set >> b & 1 == 1
}

pub(crate) fn is_name_byte(b: u8) -> bool {
    b == b'_' || b.is_ascii_alphanumeric()
}

const SPECIAL_BYTES: &[u8] = b"@*#?-$!";

const SPECIAL_KINDS: [Special; 7] = [
    Special::All,
    Special::Joined,
    Special::Count,
    Special::Status,
    Special::Flags,
    Special::ShellPid,
    Special::LastBackground,
];

fn special_param(b: u8) -> Option<Param> {
    let at = SPECIAL_BYTES.iter().position(|&c| c == b)?;
    Some(Param::Special(SPECIAL_KINDS[at]))
}

fn plain_param(param: Param) -> Param {
    match param {
        Param::Named(name) if name.as_str() == "BASH_COMMAND" => {
            Param::Special(Special::CurrentCommand)
        }
        param => param,
    }
}

const ANSI_NAMES: &[u8] = b"ntabeEfrv\\'\"?";
const ANSI_BYTES: [u8; 13] = [10, 9, 7, 8, 27, 27, 12, 13, 11, 92, 39, 34, 63];

const NEW: usize = usize::MAX;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Slash {
    No,
    Trim,
    Pattern,
    Replacement,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mode {
    Command,
    Regex,
    Elem,
    Subscript,
    AssignSubscript,
    Arith,
    Operand { dq: bool, slash: Slash },
    Dq,
    Heredoc,
}

const HEREDOC_SPECIAL: u128 = mask(b"\\$`");
const DQ_SPECIAL: u128 = HEREDOC_SPECIAL | mask(b"\"");

impl Mode {
    fn quotes_single(self) -> bool {
        !matches!(
            self,
            Mode::Operand {
                dq: true,
                slash: Slash::No
            } | Mode::Dq
                | Mode::Heredoc
        )
    }

    fn in_dq(self) -> bool {
        matches!(
            self,
            Mode::Operand { dq: true, .. } | Mode::Dq | Mode::Heredoc
        )
    }

    fn stops(self, b: u8) -> bool {
        has(self.masks(false).0, b)
    }

    fn escapable(self, ch: char) -> bool {
        let set = match self {
            Mode::Dq => DQ_SPECIAL,
            Mode::Heredoc => HEREDOC_SPECIAL,
            Mode::Operand {
                slash: Slash::Pattern | Slash::Replacement,
                ..
            } => const { DQ_SPECIAL | mask(b"}/") },
            _ => const { DQ_SPECIAL | mask(b"}") },
        };
        ch.is_ascii() && has(set, ch as u8)
    }

    fn masks(self, colon: bool) -> (u128, u128) {
        let stops = match self {
            Mode::Command => const { mask(b" \t\r\n|&;()<>") },
            Mode::Regex => const { mask(b" \t\r\n") },
            Mode::Elem => const { mask(b" \t\r\n)") },
            Mode::Subscript => const { mask(b"]") },
            Mode::AssignSubscript | Mode::Heredoc => 0,
            Mode::Arith => const { mask(b" \t\r\n+-*/%<>=!&|^~?:,;)}]") },
            Mode::Operand {
                slash: Slash::Pattern,
                ..
            } => const { mask(b"}/") },
            Mode::Operand { .. } => const { mask(b"}") },
            Mode::Dq => const { mask(b"\"") },
        };
        let special = match self {
            Mode::Dq | Mode::Heredoc => HEREDOC_SPECIAL,
            Mode::Regex => const { DQ_SPECIAL | mask(b"()'") },
            Mode::AssignSubscript => const { DQ_SPECIAL | mask(b"()'[]") },
            Mode::Subscript => const { DQ_SPECIAL | mask(b"('[") },
            Mode::Operand {
                dq: true,
                slash: Slash::No,
            } => const { DQ_SPECIAL | mask(b"(") },
            _ => const { DQ_SPECIAL | mask(b"('") },
        };
        let colon = if colon { const { mask(b":") } } else { 0 };
        (stops, stops | special | colon)
    }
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

pub fn ansi_decode(s: &[u8]) -> String {
    let mut out = Vec::new();
    let mut i = 0;
    let digits = |i: &mut usize, radix: u32, max: usize, (mut value, mut count): (u32, usize)| {
        while count < max
            && let Some(d) = s.get(*i).and_then(|&b| char::from(b).to_digit(radix))
        {
            (value, count) = (value.wrapping_mul(radix).wrapping_add(d), count + 1);
            *i += 1;
        }
        (value, count)
    };
    while i < s.len() {
        let b = s[i];
        i += 1;
        let Some(&c) = s.get(i).filter(|_| b == b'\\') else {
            out.push(b);
            continue;
        };
        i += 1;
        if let Some(at) = ANSI_NAMES.iter().position(|&k| k == c) {
            out.push(ANSI_BYTES[at]);
            continue;
        }
        match c {
            b'x' | b'u' | b'U' => match digits(
                &mut i,
                16,
                [2, 4, 8][usize::from(c != b'x') + usize::from(c == b'U')],
                (0, 0),
            ) {
                (_, 0) => out.extend([b'\\', c]),
                (v, _) if c == b'x' => out.push(v as u8),
                (v, _) => {
                    let ch = char::from_u32(v).unwrap_or(char::REPLACEMENT_CHARACTER);
                    out.extend(ch.encode_utf8(&mut [0; 4]).as_bytes());
                }
            },
            b'0'..=b'7' => out.push(digits(&mut i, 8, 3, (u32::from(c - b'0'), 1)).0 as u8),
            b'c' => match s.get(i) {
                Some(&next) => {
                    out.push(if next == b'?' { 0x7f } else { next & 0x1f });
                    i += 1;
                    if next == b'\\' && s.get(i) == Some(&b'\\') {
                        i += 1;
                    }
                }
                None => out.extend(b"\\c"),
            },
            _ => out.extend([b'\\', c]),
        }
    }
    if let Some(nul) = out.iter().position(|&b| b == 0) {
        out.truncate(nul);
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub fn parse_prompt(text: &str) -> Result<Word, SyntaxError> {
    Parser::new(text).word(Mode::Heredoc).map_err(|e| *e)
}

impl<'a> Parser<'a> {
    fn take_len(&self, f: impl Fn(u8) -> bool) -> usize {
        let rest = self.bytes.get(self.pos..).unwrap_or_default();
        rest.iter().take_while(|&&b| f(b)).count()
    }

    pub(crate) fn take(&mut self, f: impl Fn(u8) -> bool) -> &'a str {
        let start = self.pos;
        self.pos += self.take_len(f);
        self.slice(start, self.pos)
    }

    pub(crate) fn name(&mut self) -> Option<Name> {
        self.byte()
            .filter(|b| *b == b'_' || b.is_ascii_alphabetic())?;
        Name::parse(self.take(is_name_byte))
    }

    pub(crate) fn word(&mut self, mode: Mode) -> PResult<Word> {
        let start = self.pos;
        let (parts, _) = self.word_parts(mode, false)?;
        Ok(Word {
            parts,
            span: self.sp(start, self.pos),
        })
    }

    fn lit(&self, parts: &mut Vec<WordPart>, floor: usize, from: usize) {
        if from < self.pos {
            push_literal(
                parts,
                floor,
                self.slice(from, self.pos),
                self.sp(from, self.pos),
            );
        }
    }

    fn assign_head(&mut self, parts: &mut Vec<WordPart>) -> PResult<Option<AssignHead>> {
        let start = self.pos;
        let len = self.take_len(is_name_byte);
        if !matches!(self.byte_at(start + len), Some(b'=' | b'+' | b'[')) {
            return Ok(None);
        }
        let Some(name) = self.name() else {
            return Ok(None);
        };
        let append = self.byte() == Some(b'+');
        let eq = self.pos + usize::from(append);
        match self.byte() {
            Some(b'=' | b'+') if self.byte_at(eq) == Some(b'=') => {
                self.pos = eq + 1;
                self.lit(parts, NEW, start);
                let value_start = self.pos;
                if self.byte() == Some(b'(') {
                    parts.push(self.lex_array()?);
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
                let from = self.pos + 1;
                let tail = |close: usize| {
                    let plus = self.bytes.get(close + 1..close + 3) == Some(b"+=");
                    (plus, close + 1 + usize::from(plus))
                };
                let close = scan::skip(self.bytes, from, b']').map(|end| end - 1);
                let Some((append, eq)) = close
                    .filter(|&c| c > from && self.byte_at(tail(c).1) == Some(b'='))
                    .map(tail)
                else {
                    self.pos = start;
                    return Ok(None);
                };
                self.pos = from;
                self.lit(parts, NEW, start);
                let (index_parts, _) = self.word_parts(Mode::AssignSubscript, false)?;
                let index = Word {
                    parts: index_parts.clone(),
                    span: self.sp(from, self.pos),
                };
                parts.extend(index_parts);
                let tail_start = self.pos;
                self.pos = eq + 1;
                self.lit(parts, NEW, tail_start);
                Ok(Some(AssignHead {
                    name,
                    index: Some(index),
                    append,
                    head_parts: parts.len(),
                    value_start: self.pos,
                }))
            }
            _ => {
                self.pos = start;
                Ok(None)
            }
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
        self.pos += 1;
        let user = self.take(|b| b.is_ascii_alphanumeric() || b".-_+".contains(&b));
        let valid = match self.byte() {
            None | Some(b'/') => true,
            Some(b':') => colon,
            Some(b) => mode.stops(b),
        };
        if !valid {
            self.pos = start;
            return None;
        }
        Some(WordPart::Tilde {
            user: (!user.is_empty()).then(|| user.to_string()),
            span: self.sp(start, self.pos),
        })
    }

    fn opens_group(&self, parts: &[WordPart], at: usize) -> bool {
        let operator = at
            .checked_sub(1)
            .and_then(|i| self.byte_at(i))
            .is_some_and(|b| b"?*+@!".contains(&b));
        let Some(WordPart::Literal { text, span }) = parts.last() else {
            return false;
        };
        if !operator || span.end != self.sp(at, at).end {
            return false;
        }
        let negates = parts.len() == 1 && text == "!";
        let defines = || {
            let rest = self.bytes.get(at + 1..).unwrap_or_default();
            rest.iter().find(|b| !matches!(b, b' ' | b'\t')) == Some(&b')')
        };
        !(self.leads && (negates || defines()))
    }

    pub(crate) fn word_parts(
        &mut self,
        mode: Mode,
        assign: bool,
    ) -> PResult<(Vec<WordPart>, Option<AssignHead>)> {
        let mut parts: Vec<WordPart> = Vec::with_capacity(1);
        let mut head = None;
        let mut floor = 0;
        let mut nest = 0usize;
        let mut group = self.pos;
        if assign {
            head = self.assign_head(&mut parts)?;
            if head.is_some() {
                floor = parts.len();
                if matches!(parts.last(), Some(WordPart::Array { .. })) {
                    return Ok((parts, head));
                }
            }
        }
        let colon = head.is_some();
        if (parts.is_empty() || head.is_some())
            && let Some(tilde) = self.try_tilde(mode, colon)
        {
            parts.push(tilde);
            floor = parts.len();
        }
        let (stops, special) = mode.masks(colon);
        loop {
            let run = self.pos;
            let rest = self.bytes.get(run..).unwrap_or_default();
            self.pos += rest.iter().take_while(|&&b| !has(special, b)).count();
            self.lit(&mut parts, floor, run);
            let Some(b) = self.byte() else { break };
            let at = self.pos;
            match b {
                b'\\' => self.lex_escape(mode, &mut parts, floor),
                b'\'' => parts.push(self.lex_single_quoted()?),
                b'"' if mode == Mode::Dq => break,
                b'"' => parts.push(self.double_quoted(at)?),
                b'$' if mode.in_dq()
                    && mode.quotes_single()
                    && self.byte_at(at + 1) == Some(b'\'') =>
                {
                    let part = self.lex_ansi_c(at)?;
                    push_part(&mut parts, floor, part);
                }
                b'$' => {
                    let part = self.lex_dollar(mode.in_dq())?;
                    push_part(&mut parts, floor, part);
                }
                b'`' => parts.push(self.lex_backtick(mode.in_dq())?),
                b':' if colon => {
                    self.pos += 1;
                    self.lit(&mut parts, floor, at);
                    if let Some(tilde) = self.try_tilde(mode, colon) {
                        parts.push(tilde);
                        floor = parts.len();
                    }
                }
                b'<' | b'>'
                    if mode == Mode::Command && nest == 0 && self.byte_at(at + 1) == Some(b'(') =>
                {
                    parts.push(self.lex_process_subst(b == b'>')?);
                }
                _ => {
                    match (mode, b) {
                        (Mode::Regex, b'(') | (Mode::AssignSubscript | Mode::Subscript, b'[') => {
                            nest += 1
                        }
                        (Mode::Command | Mode::Elem, b'(')
                            if nest > 0 || self.opens_group(&parts, at) =>
                        {
                            if nest == 0 {
                                group = at - 1;
                            }
                            nest += 1;
                        }
                        (Mode::Regex | Mode::Command | Mode::Elem, b')') if nest > 0 => nest -= 1,
                        (Mode::Regex, b')') => break,
                        (Mode::AssignSubscript, b']') if nest == 0 => break,
                        (Mode::AssignSubscript, b']') => nest -= 1,
                        (Mode::Subscript, b']') if nest > 0 => nest -= 1,
                        _ if has(stops, b) && nest == 0 => break,
                        _ => {}
                    }
                    self.pos += 1;
                    self.lit(&mut parts, floor, at);
                }
            }
        }
        if nest > 0 && matches!(mode, Mode::Command | Mode::Elem) {
            return Err(self.err(
                true,
                Code::UnexpectedEof,
                "unterminated extended pattern",
                (group, group + 2),
                "add a closing `)`",
            ));
        }
        Ok((parts, head))
    }

    fn lex_escape(&mut self, mode: Mode, parts: &mut Vec<WordPart>, floor: usize) {
        let at = self.pos;
        let next = self.char_at(at + 1);
        match next {
            Some('\n') => self.pos += 2,
            Some(ch) if !mode.in_dq() || mode.escapable(ch) => {
                self.pos = at + 1 + ch.len_utf8();
                parts.push(WordPart::Escaped {
                    ch,
                    span: self.sp(at, self.pos),
                });
            }
            _ => {
                self.dangling |= next.is_none() && mode == Mode::Command;
                self.pos += 1;
                self.lit(parts, floor, at);
            }
        }
    }

    fn lex_single_quoted(&mut self) -> PResult<WordPart> {
        let start = self.pos;
        let Some(end) = scan::quote(self.bytes, start + 1, false) else {
            self.pos = self.bytes.len();
            return Err(self.err(
                true,
                Code::UnclosedSingleQuote,
                "unterminated single-quoted string",
                (start, start + 1),
                "add a closing `'`",
            ));
        };
        self.pos = end;
        Ok(WordPart::SingleQuoted {
            text: self.slice(start + 1, end - 1).to_string(),
            span: self.sp(start, end),
        })
    }

    fn double_quoted(&mut self, start: usize) -> PResult<WordPart> {
        let open = self.pos;
        self.pos += 1;
        let (parts, _) = self.word_parts(Mode::Dq, false)?;
        if self.byte() != Some(b'"') {
            return Err(self.err(
                true,
                Code::UnclosedDoubleQuote,
                "unterminated double-quoted string",
                (open, open + 1),
                "add a closing `\"`",
            ));
        }
        self.pos += 1;
        Ok(WordPart::DoubleQuoted {
            parts,
            span: self.sp(start, self.pos),
        })
    }

    pub(crate) fn lex_dollar(&mut self, in_dq: bool) -> PResult<WordPart> {
        let start = self.pos;
        self.pos += 1;
        let literal = |p: &Self| WordPart::Literal {
            text: "$".to_string(),
            span: p.sp(start, start + 1),
        };
        let param = |p: &Self, param| {
            WordPart::Param(Box::new(ParamExpansion {
                param,
                op: ParamOp::Get,
                braced: false,
                span: p.sp(start, p.pos),
            }))
        };
        let Some(b) = self.byte() else {
            return Ok(literal(self));
        };
        Ok(match b {
            b'(' if self.byte_at(self.pos + 1) == Some(b'(') && self.arith_closes(self.pos + 2) => {
                self.pos += 2;
                let expr = self.nested(|p| p.arith_group("`$((`"))?;
                WordPart::Arith {
                    expr,
                    span: self.sp(start, self.pos),
                }
            }
            b'(' => {
                self.pos += 1;
                let body = self.comsub_body(start)?;
                WordPart::CommandSubst {
                    body,
                    span: self.sp(start, self.pos),
                }
            }
            b'[' => self.arith_bracket(start)?,
            b'{' => {
                self.pos += 1;
                self.nested(|p| p.brace_body(start, in_dq))?
            }
            b'\'' if !in_dq => self.lex_ansi_c(start)?,
            b'"' if !in_dq => self.double_quoted(start)?,
            b'0'..=b'9' => {
                self.pos += 1;
                match b {
                    b'0' => param(self, Param::Special(Special::ShellName)),
                    _ => param(self, Param::Positional(u32::from(b - b'0'))),
                }
            }
            _ if b == b'_' || b.is_ascii_alphabetic() => {
                let name = self.name();
                name.map_or_else(
                    || literal(self),
                    |name| param(self, plain_param(Param::Named(name))),
                )
            }
            _ => match special_param(b) {
                Some(special) => {
                    self.pos += 1;
                    param(self, special)
                }
                None => literal(self),
            },
        })
    }

    fn comsub_body(&mut self, start: usize) -> PResult<Vec<ListItem>> {
        self.nested(|p| {
            let outer = std::mem::replace(&mut p.in_subst, true);
            let items = p.parse_items(&[")"])?;
            p.in_subst = outer;
            if p.look()? == Op::RParen {
                p.bump();
                return Ok(items);
            }
            Err(p.err(
                true,
                Code::UnclosedSubst,
                "unterminated command substitution",
                (start, start + 2),
                "add a closing `)`",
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

    pub(crate) fn lex_backtick(&mut self, in_dq: bool) -> PResult<WordPart> {
        let start = self.pos;
        self.pos += 1;
        let mut text = String::new();
        let mut map: Vec<usize> = Vec::new();
        loop {
            let at = self.pos;
            let next = self.byte_at(at + 1);
            match self.byte() {
                None => {
                    return Err(self.err(
                        true,
                        Code::UnclosedBacktick,
                        "unterminated backtick command substitution",
                        (start, start + 1),
                        "add a closing `` ` ``",
                    ));
                }
                Some(b'`') => break,
                Some(b'\\')
                    if next.is_some_and(|c| {
                        has(if in_dq { DQ_SPECIAL } else { HEREDOC_SPECIAL }, c)
                    }) =>
                {
                    text.push(char::from(next.unwrap_or(b'\\')));
                    map.push(self.coords.at(at + 1));
                    self.pos += 2;
                }
                Some(_) => {
                    let ch = self.char_at(at).unwrap_or('\0');
                    text.push(ch);
                    map.extend((at..at + ch.len_utf8()).map(|i| self.coords.at(i)));
                    self.pos += ch.len_utf8();
                }
            }
        }
        map.push(self.coords.at(self.pos));
        self.pos += 1;
        let mut child = self.child(&text, Coords::Map(map));
        child.complete = true;
        let body = child.parse_items(NO_STOP)?;
        self.cut_short.append(&mut child.cut_short);
        Ok(WordPart::CommandSubst {
            body,
            span: self.sp(start, self.pos),
        })
    }

    fn lex_ansi_c(&mut self, start: usize) -> PResult<WordPart> {
        let Some(end) = scan::quote(self.bytes, start + 2, true) else {
            self.pos = self.bytes.len();
            return Err(self.err(
                true,
                Code::UnclosedSingleQuote,
                "unterminated `$'...'` string",
                (start, start + 2),
                "add a closing `'`",
            ));
        };
        self.pos = end;
        Ok(WordPart::SingleQuoted {
            text: ansi_decode(&self.bytes[start + 2..end - 1]),
            span: self.sp(start, end),
        })
    }

    fn unclosed_brace(&self, start: usize) -> Box<SyntaxError> {
        self.err(
            true,
            Code::UnclosedBrace,
            "unterminated `${...}` expansion",
            (start, start + 2),
            "add a closing `}`",
        )
    }

    fn bad_subst(&self, start: usize) -> Box<SyntaxError> {
        let end = self.pos + self.char_at(self.pos).map_or(0, char::len_utf8);
        self.err(
            false,
            Code::BadSubst,
            "bad substitution",
            (start, end),
            "check the parameter name and the operator after it",
        )
    }

    fn brace_body(&mut self, start: usize, in_dq: bool) -> PResult<WordPart> {
        let next = self.byte_at(self.pos + 1);
        let prefix = match self.byte() {
            None => return Err(self.unclosed_brace(start)),
            Some(b'#')
                if next.is_some_and(|n| {
                    n.is_ascii_alphanumeric()
                        || b"_@*".contains(&n)
                        || (b"-?$!#".contains(&n) && self.byte_at(self.pos + 2) == Some(b'}'))
                }) =>
            {
                Some(b'#')
            }
            Some(b'!')
                if next.is_some_and(is_name_byte)
                    || (next == Some(b'#') && self.byte_at(self.pos + 2) == Some(b'}')) =>
            {
                Some(b'!')
            }
            _ => None,
        };
        self.pos += usize::from(prefix.is_some());
        let mut param = self.brace_param(start)?;
        if prefix != Some(b'!') {
            param = plain_param(param);
        }
        let op = match prefix {
            Some(b'#') => {
                self.expect_close_brace(start)?;
                ParamOp::Length
            }
            Some(_) => match (self.byte(), &param) {
                (
                    Some(b'}'),
                    Param::Element {
                        index: Subscript::All | Subscript::Joined,
                        ..
                    },
                ) => {
                    self.pos += 1;
                    ParamOp::Keys
                }
                (Some(b'*' | b'@'), Param::Named(_))
                    if self.byte_at(self.pos + 1) == Some(b'}') =>
                {
                    let joined = self.byte() == Some(b'*');
                    self.pos += 2;
                    ParamOp::Prefixed { joined }
                }
                _ => {
                    param = Param::Indirect(Box::new(param));
                    self.brace_op(start, in_dq)?
                }
            },
            None => self.brace_op(start, in_dq)?,
        };
        Ok(WordPart::Param(Box::new(ParamExpansion {
            param,
            op,
            braced: true,
            span: self.sp(start, self.pos),
        })))
    }

    fn expect_close_brace(&mut self, start: usize) -> PResult<()> {
        match self.byte() {
            Some(b'}') => self.pos += 1,
            None => return Err(self.unclosed_brace(start)),
            Some(_) => return Err(self.bad_subst(start)),
        }
        Ok(())
    }

    fn brace_param(&mut self, start: usize) -> PResult<Param> {
        let Some(b) = self.byte() else {
            return Err(self.unclosed_brace(start));
        };
        if let Some(name) = self.name() {
            if self.byte() != Some(b'[') {
                return Ok(Param::Named(name));
            }
            let index = self.subscript(start)?;
            return Ok(Param::Element { name, index });
        }
        if b.is_ascii_digit() {
            return match self.take(|c| c.is_ascii_digit()).parse::<u32>() {
                Ok(0) => Ok(Param::Special(Special::ShellName)),
                Ok(n) => Ok(Param::Positional(n)),
                Err(_) => Err(self.bad_subst(start)),
            };
        }
        let Some(param) = special_param(b) else {
            return Err(self.bad_subst(start));
        };
        self.pos += 1;
        Ok(param)
    }

    fn subscript(&mut self, start: usize) -> PResult<Subscript> {
        self.pos += 1;
        let all = self.byte() == Some(b'@');
        if matches!(self.byte(), Some(b'@' | b'*')) && self.byte_at(self.pos + 1) == Some(b']') {
            self.pos += 2;
            return Ok(if all {
                Subscript::All
            } else {
                Subscript::Joined
            });
        }
        let key = self.word(Mode::Subscript)?;
        match self.byte() {
            Some(b']') if !key.parts.is_empty() => {
                self.pos += 1;
                Ok(Subscript::Key(key))
            }
            None => Err(self.unclosed_brace(start)),
            Some(_) => Err(self.bad_subst(start)),
        }
    }

    fn operand(&mut self, start: usize, in_dq: bool, slash: Slash, close: bool) -> PResult<Word> {
        let word = self.word(Mode::Operand { dq: in_dq, slash })?;
        if self.byte().is_none() {
            return Err(self.unclosed_brace(start));
        }
        self.pos += usize::from(close);
        Ok(word)
    }

    fn brace_op(&mut self, start: usize, in_dq: bool) -> PResult<ParamOp> {
        let Some(b) = self.byte() else {
            return Err(self.unclosed_brace(start));
        };
        self.pos += 1;
        let default = |c: u8| match c {
            b'-' => DefaultKind::Use,
            b'=' => DefaultKind::Assign,
            b'?' => DefaultKind::Error,
            _ => DefaultKind::Alternative,
        };
        Ok(match (b, self.byte()) {
            (b'}', _) => ParamOp::Get,
            (b':', Some(c @ (b'-' | b'=' | b'?' | b'+'))) => {
                self.pos += 1;
                let word = self.operand(start, in_dq, Slash::No, true)?;
                ParamOp::Default {
                    kind: default(c),
                    null_too: true,
                    word,
                }
            }
            (b':', Some(b'}')) => {
                self.pos += 1;
                ParamOp::Invalid
            }
            (b':', _) => {
                let offset = self.arith_source(Self::arith_or_zero)?;
                self.blanks(Skip::Newlines);
                let length = if self.eat(b":") {
                    Some(self.arith_source(Self::arith_or_zero)?)
                } else {
                    None
                };
                self.blanks(Skip::Newlines);
                self.expect_close_brace(start)?;
                ParamOp::Slice { offset, length }
            }
            (b'-' | b'=' | b'?' | b'+', _) => {
                let word = self.operand(start, in_dq, Slash::No, true)?;
                ParamOp::Default {
                    kind: default(b),
                    null_too: false,
                    word,
                }
            }
            (b'#' | b'%', _) => {
                let longest = self.eat(&[b]);
                let pattern = self.operand(start, in_dq, Slash::Trim, true)?;
                if b == b'#' {
                    ParamOp::TrimPrefix { longest, pattern }
                } else {
                    ParamOp::TrimSuffix { longest, pattern }
                }
            }
            (b'/', next) => {
                let mode = match next {
                    Some(b'/') => ReplaceMode::All,
                    Some(b'#') => ReplaceMode::Prefix,
                    Some(b'%') => ReplaceMode::Suffix,
                    _ => ReplaceMode::First,
                };
                self.pos += usize::from(mode != ReplaceMode::First);
                let pattern = self.operand(start, in_dq, Slash::Pattern, false)?;
                let slash = self.eat(b"/");
                let replacement = if slash {
                    self.operand(start, in_dq, Slash::Replacement, true)?
                } else {
                    self.pos += 1;
                    Word {
                        parts: Vec::new(),
                        span: self.sp(self.pos - 1, self.pos - 1),
                    }
                };
                ParamOp::Replace {
                    mode,
                    pattern,
                    replacement,
                }
            }
            (b'^' | b',', _) => {
                let all = self.eat(&[b]);
                let pattern = if self.eat(b"}") {
                    None
                } else {
                    Some(self.operand(start, in_dq, Slash::Trim, true)?)
                };
                ParamOp::Case {
                    upper: b == b'^',
                    all,
                    pattern,
                }
            }
            (b'@', letter) => {
                let Some(end) = scan::skip(self.bytes, self.pos, b'}') else {
                    return Err(self.unclosed_brace(start));
                };
                let how = letter
                    .and_then(Transform::parse)
                    .filter(|_| end == self.pos + 2);
                self.pos = end;
                how.map_or(ParamOp::BadTransform, ParamOp::Transform)
            }
            _ => {
                self.pos -= 1;
                return Err(self.bad_subst(start));
            }
        })
    }

    fn lex_array(&mut self) -> PResult<WordPart> {
        let start = self.pos;
        self.pos += 1;
        self.leads = false;
        let elements = self.nested(|p| {
            let mut elements: Vec<ArrayElement> = Vec::new();
            loop {
                p.blanks(Skip::NewlinesAndComments);
                match p.byte() {
                    None => {
                        return Err(p.err(
                            true,
                            Code::UnexpectedEof,
                            "unterminated array literal",
                            (start, start + 1),
                            "add a closing `)`",
                        ));
                    }
                    Some(b')') => {
                        p.pos += 1;
                        return Ok(elements);
                    }
                    Some(_) => {}
                }
                let key = if p.eat(b"[") {
                    let key = p.word(Mode::Subscript)?;
                    if !p.eat(b"]=") {
                        return Err(p.err(
                            false,
                            Code::BadAssign,
                            "expected `]=` after the array key",
                            (key.span.start - 1, p.pos),
                            "write elements as `[key]=value`",
                        ));
                    }
                    Some(key)
                } else {
                    None
                };
                let value = p.word(Mode::Elem)?;
                if value.parts.is_empty() && key.is_none() {
                    return Err(p.err(
                        false,
                        Code::UnexpectedToken,
                        "unexpected character in array literal",
                        (value.span.start, value.span.start + 1),
                        "",
                    ));
                }
                elements.push(ArrayElement { key, value });
            }
        })?;
        Ok(WordPart::Array {
            elements,
            span: self.sp(start, self.pos),
        })
    }
}
