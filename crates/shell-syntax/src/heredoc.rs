use std::borrow::Cow;

use crate::ast::{Word, WordPart};
use crate::code::Code;
use crate::lexer::PResult;
use crate::parser::{Coords, Parser};
use crate::scan;
use crate::word::Mode;

impl<'a> Parser<'a> {
    pub(crate) fn heredoc_range(
        &mut self,
        tok_start: usize,
        tok_end: usize,
        strip_tabs: bool,
    ) -> PResult<(usize, usize, bool)> {
        let mut delimiter = String::new();
        let mut quoted = false;
        let mut quote = None;
        let mut chars = self.slice(tok_start, tok_end).chars().peekable();
        while let Some(c) = chars.next() {
            match (quote, c) {
                (None, '\'' | '"') => (quoted, quote) = (true, Some(c)),
                (Some(q), _) if q == c => quote = None,
                (Some('\''), _) => delimiter.push(c),
                (None, '\\') => {
                    quoted = true;
                    delimiter.extend(chars.next());
                }
                (Some(_), '\\') if chars.peek().is_some_and(|n| "\"\\$`".contains(*n)) => {
                    delimiter.extend(chars.next());
                }
                (None, '$') if chars.peek().is_some_and(|n| matches!(n, '\'' | '"')) => {}
                _ => delimiter.push(c),
            }
        }
        let len = self.bytes.len();
        let body_start = self
            .resume
            .unwrap_or_else(|| (logical_line_end(self.bytes, tok_end) + 1).min(len));
        let mut at = body_start;
        for line in self.slice(body_start, len).split_inclusive('\n') {
            let text = line.strip_suffix('\n').unwrap_or(line);
            if (if strip_tabs {
                text.trim_start_matches('\t')
            } else {
                text
            }) == delimiter
            {
                self.resume = Some(at + line.len());
                return Ok((body_start, at, quoted));
            }
            at += line.len();
        }
        Err(self.err(
            true,
            Code::UnterminatedHeredoc,
            format!("unterminated here-document: no line `{delimiter}` found"),
            (tok_start, tok_end),
            &format!("end the here-document with a line containing only `{delimiter}`"),
        ))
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
            let mut continued = false;
            for line in text.split_inclusive('\n') {
                let kept = if continued {
                    line
                } else {
                    line.trim_start_matches('\t')
                };
                continued = !quoted
                    && line
                        .trim_end_matches('\n')
                        .bytes()
                        .rev()
                        .take_while(|&b| b == b'\\')
                        .count()
                        % 2
                        == 1;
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
        let parts = child
            .word_parts(Mode::Heredoc, false)
            .map(|(parts, _)| parts);
        self.incomplete |= child.incomplete;
        Ok(Word {
            parts: parts?,
            span,
        })
    }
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
            (b'"' | b'`', _) => (c, scan::skip(b, i + 1, c, 1, 0)),
            (b'$', Some(b'(')) => (b')', scan::skip(b, i + 2, b')', 1, 0)),
            (b'$', Some(b'{')) => (b'}', scan::skip(b, i + 2, b'}', 1, 0)),
            (b'$', Some(b'\'')) => (b'\'', scan::quote(b, i + 2, true)),
            (b'(', Some(b'(')) if at_start(b";|&(!{)") => (b')', scan::skip(b, i + 1, b')', 1, 0)),
            _ => {
                (i, prev) = (i + 1, Some(c));
                continue;
            }
        };
        (i, prev) = (region.1.unwrap_or(b.len()), Some(region.0));
    }
    b.len()
}
