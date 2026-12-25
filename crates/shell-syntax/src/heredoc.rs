use std::borrow::Cow;

use crate::ast::{Program, Word, WordPart};
use crate::code::Code;
use crate::lexer::{PResult, SyntaxError};
use crate::parser::{Coords, Parser};
use crate::scan;
use crate::word::Mode;

fn delimiter_from_parts(root: &str, parts: &[WordPart], out: &mut String, quoted: &mut bool) {
    for part in parts {
        match part {
            WordPart::Literal { text, .. } => out.push_str(text),
            WordPart::Escaped { ch, .. } => {
                *quoted = true;
                out.push(*ch);
            }
            WordPart::SingleQuoted { text, .. } => {
                *quoted = true;
                out.push_str(text);
            }
            WordPart::DoubleQuoted { parts, .. } => {
                *quoted = true;
                delimiter_from_parts(root, parts, out, quoted);
            }
            other => out.push_str(other.span().slice(root)),
        }
    }
}

impl<'a> Parser<'a> {
    pub(crate) fn heredoc_range(
        &mut self,
        word: &Word,
        (tok_start, tok_end): (usize, usize),
        strip_tabs: bool,
    ) -> PResult<(usize, usize, bool)> {
        let mut delimiter = String::new();
        let mut quoted = false;
        delimiter_from_parts(self.root, &word.parts, &mut delimiter, &mut quoted);
        let len = self.bytes.len();
        let body_start = self
            .resume
            .unwrap_or_else(|| (logical_line_end(self.bytes, tok_end) + 1).min(len));
        let mut at = body_start;
        let mut begin = body_start;
        let mut joined = String::new();
        for line in self.slice(body_start, len).split_inclusive('\n') {
            let text = line.strip_suffix('\n').unwrap_or(line);
            let next = at + line.len();
            if !quoted && continues(line) {
                joined.push_str(&text[..text.len() - 1]);
                at = next;
                continue;
            }
            let whole = if begin == at {
                text
            } else {
                joined.push_str(text);
                &joined
            };
            let whole = if strip_tabs {
                whole.trim_start_matches('\t')
            } else {
                whole
            };
            if whole == delimiter {
                self.resume = Some(next);
                self.heredocs.push((body_start, next));
                return Ok((body_start, begin, quoted));
            }
            if self.in_subst
                && let Some(after) = whole.strip_prefix(delimiter.as_str())
                && after.starts_with(')')
            {
                let close = at + text.len() - after.len();
                self.resume = Some(close);
                self.heredocs.push((body_start, close));
                self.cut_short.push((self.coords.at(tok_start), delimiter));
                return Ok((body_start, begin, quoted));
            }
            joined.clear();
            (at, begin) = (next, next);
        }
        if self.complete {
            self.resume = Some(len);
            self.heredocs.push((body_start, len));
            self.cut_short.push((self.coords.at(tok_start), delimiter));
            return Ok((body_start, len, quoted));
        }
        let mut err = self.err(
            true,
            Code::UnterminatedHeredoc,
            format!("unterminated here-document: no line `{delimiter}` found"),
            (tok_start, tok_end),
            &format!("end the here-document with a line containing only `{delimiter}`"),
        );
        err.delimiter = Some(delimiter);
        Err(err)
    }

    pub(crate) fn cut_short_warnings(&mut self) -> Vec<String> {
        self.cut_short.sort_unstable();
        self.cut_short.dedup();
        let ends = self.cut_short.iter();
        ends.map(|(at, delimiter)| cut_short_warning(self.root, *at, delimiter))
            .collect()
    }

    pub(crate) fn heredoc_body(
        &mut self,
        start: usize,
        end: usize,
        quoted: bool,
        strip_tabs: bool,
    ) -> PResult<Word> {
        let span = self.sp(start, end);
        if start >= end {
            return Ok(Word {
                parts: Vec::new(),
                span,
            });
        }
        let text = self.slice(start, end);
        let (text, coords) = if strip_tabs {
            let mut stripped = String::with_capacity(text.len());
            let mut map = Vec::with_capacity(text.len() + 1);
            let mut at = start;
            let mut inside = false;
            for line in text.split_inclusive('\n') {
                let kept = if inside {
                    line
                } else {
                    line.trim_start_matches('\t')
                };
                inside = !quoted && continues(line) && (inside || kept != "\\\n");
                stripped.push_str(kept);
                map.extend(
                    (at + line.len() - kept.len()..at + line.len()).map(|r| self.coords.at(r)),
                );
                at += line.len();
            }
            map.push(self.coords.at(end));
            (Cow::Owned(stripped), Coords::Map(map))
        } else {
            (Cow::Borrowed(text), self.coords.sub(start, end))
        };
        if quoted {
            let text = text.into_owned();
            return Ok(Word {
                parts: vec![WordPart::SingleQuoted { text, span }],
                span,
            });
        }
        let mut child = self.child(&text, coords);
        let (parts, _) = child.word_parts(Mode::Heredoc, false)?;
        let mut cut_short = std::mem::take(&mut child.cut_short);
        self.cut_short.append(&mut cut_short);
        Ok(Word { parts, span })
    }
}

fn cut_short_warning(source: &str, at: usize, delimiter: &str) -> String {
    let before = source.get(..at).unwrap_or(source);
    let line = before.matches('\n').count() + 1;
    format!("here-document at line {line} delimited by end-of-file (wanted `{delimiter}')")
}

const MAX_UNTERMINATED: usize = 16;

pub fn close_heredocs(
    source: &str,
    parse: impl Fn(&str) -> Result<Program, SyntaxError>,
) -> Result<Program, SyntaxError> {
    let mut closed = Cow::Borrowed(source);
    let mut warnings = Vec::new();
    loop {
        match parse(&closed) {
            Ok(mut program) => {
                program.warnings.append(&mut warnings);
                return Ok(program);
            }
            Err(err) => match &err.delimiter {
                Some(delimiter) if warnings.len() < MAX_UNTERMINATED => {
                    warnings.push(cut_short_warning(&closed, err.span.start, delimiter));
                    let closed = closed.to_mut();
                    if !closed.ends_with('\n') {
                        closed.push('\n');
                    }
                    if continues(closed) {
                        closed.push('\n');
                    }
                    closed.push_str(delimiter);
                    closed.push('\n');
                }
                _ => return Err(err),
            },
        }
    }
}

pub fn continues(line: &str) -> bool {
    line.strip_suffix('\n').is_some_and(|text| {
        let slashes = text.bytes().rev().take_while(|&b| b == b'\\').count();
        slashes % 2 == 1
    })
}

fn logical_line_end(b: &[u8], from: usize) -> usize {
    const WORD_START: &[u8] = b";|&(!";
    let mut i = from;
    let mut prev: Option<u8> = None;
    while let Some(&c) = b.get(i) {
        let next = b.get(i + 1).copied();
        let at_start = |set: &[u8]| prev.is_none_or(|p| set.contains(&p));
        let region = match (c, next) {
            (b'\n', _) => return i,
            (b'\\', _) => {
                (i, prev) = (i + 2, None);
                continue;
            }
            (b'#', _) if at_start(WORD_START) => {
                i += b[i..]
                    .iter()
                    .position(|&x| x == b'\n')
                    .unwrap_or(b.len() - i);
                continue;
            }
            (b' ' | b'\t' | b'\r', _) => {
                i += 1;
                continue;
            }
            (b'\'', _) => (b'\'', scan::quote(b, i + 1, false)),
            (b'"' | b'`', _) => (c, scan::skip(b, i + 1, c)),
            (b'$', Some(b'(')) => (b')', scan::skip(b, i + 2, b')')),
            (b'$', Some(b'{')) => (b'}', scan::skip(b, i + 2, b'}')),
            (b'$', Some(b'\'')) => (b'\'', scan::quote(b, i + 2, true)),
            (b'(', Some(b'(')) if at_start(b";|&(!{)") => (b')', scan::skip(b, i + 1, b')')),
            _ => {
                (i, prev) = (i + 1, Some(c));
                continue;
            }
        };
        (i, prev) = (region.1.unwrap_or(b.len()), Some(region.0));
    }
    b.len()
}
