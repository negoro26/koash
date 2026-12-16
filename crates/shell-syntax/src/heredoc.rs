use crate::ast::{Word, WordPart};
use crate::lexer::PResult;
use crate::parser::{Coords, Parser};
use crate::scan;
use crate::word::DqEnd;

impl<'a> Parser<'a> {
    pub(crate) fn heredoc_delimiter(&self, start: usize, end: usize) -> (String, bool) {
        let raw = self.slice(start, end);
        let mut delimiter = String::new();
        let mut quoted = false;
        let mut chars = raw.chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                '\'' => {
                    quoted = true;
                    for inner in chars.by_ref() {
                        if inner == '\'' {
                            break;
                        }
                        delimiter.push(inner);
                    }
                }
                '"' => {
                    quoted = true;
                    while let Some(inner) = chars.next() {
                        match inner {
                            '"' => break,
                            '\\' if chars
                                .peek()
                                .is_some_and(|n| matches!(n, '"' | '\\' | '$' | '`')) =>
                            {
                                delimiter.extend(chars.next());
                            }
                            _ => delimiter.push(inner),
                        }
                    }
                }
                '\\' => {
                    quoted = true;
                    delimiter.extend(chars.next());
                }
                '$' if chars.peek().is_some_and(|n| matches!(n, '\'' | '"')) => {}
                _ => delimiter.push(c),
            }
        }
        (delimiter, quoted)
    }

    pub(crate) fn locate_heredoc(
        &mut self,
        delimiter: &str,
        strip_tabs: bool,
        tok_start: usize,
        tok_end: usize,
    ) -> PResult<(usize, usize)> {
        let len = self.bytes.len();
        let body_start = match self.resume {
            Some(resume) => resume,
            None => {
                let end = logical_line_end(self.bytes, tok_end);
                if end < len { end + 1 } else { len }
            }
        };
        let mut line_start = body_start;
        while line_start < len {
            let line_end = self
                .bytes
                .get(line_start..)
                .and_then(|rest| rest.iter().position(|&b| b == b'\n'))
                .map_or(len, |i| line_start + i);
            let line = self.slice(line_start, line_end);
            let candidate = if strip_tabs {
                line.trim_start_matches('\t')
            } else {
                line
            };
            if candidate == delimiter {
                self.resume = Some((line_end + 1).min(len));
                return Ok((body_start, line_start));
            }
            line_start = line_end + 1;
        }
        Err(self.eof_err(
            "E_UNTERMINATED_HEREDOC",
            format!("unterminated here-document: no line `{delimiter}` found"),
            tok_start,
            tok_end,
            Some(&format!(
                "end the here-document with a line containing only `{delimiter}`"
            )),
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
        if quoted {
            let text = if strip_tabs {
                text.split_inclusive('\n')
                    .map(|line| line.trim_start_matches('\t'))
                    .collect()
            } else {
                text.to_string()
            };
            return Ok(Word {
                parts: vec![WordPart::SingleQuoted { text, span }],
                span,
            });
        }
        let parts = if strip_tabs {
            let mut stripped = String::with_capacity(text.len());
            let mut map = Vec::with_capacity(text.len() + 1);
            let mut at = start;
            for line in text.split_inclusive('\n') {
                let kept = line.trim_start_matches('\t');
                let from = at + (line.len() - kept.len());
                stripped.push_str(kept);
                map.extend((from..from + kept.len()).map(|raw| self.coords.at(raw)));
                at += line.len();
            }
            map.push(self.coords.at(end));
            let mut child = self.child(&stripped, Coords::Map(map));
            let parts = child.dq_parts(0, DqEnd::Heredoc);
            self.incomplete |= child.incomplete;
            parts?
        } else {
            let mut child = self.child(text, self.coords.sub(start, end));
            let parts = child.dq_parts(0, DqEnd::Heredoc);
            self.incomplete |= child.incomplete;
            parts?
        };
        Ok(Word { parts, span })
    }
}

fn logical_line_end(bytes: &[u8], from: usize) -> usize {
    let len = bytes.len();
    let mut i = from;
    let mut prev: Option<u8> = None;
    while i < len {
        match bytes[i] {
            b'\n' => return i,
            b'\\' => {
                i += 2;
                prev = None;
            }
            b'\'' => {
                i = scan::single_quoted(bytes, i + 1);
                prev = Some(b'\'');
            }
            b'"' => {
                i = scan::double_quoted(bytes, i + 1, 0);
                prev = Some(b'"');
            }
            b'`' => {
                i = scan::backquote(bytes, i + 1, 0);
                prev = Some(b'`');
            }
            b'$' if bytes.get(i + 1) == Some(&b'(') => {
                i = scan::parens(bytes, i + 2, 1, 0);
                prev = Some(b')');
            }
            b'$' if bytes.get(i + 1) == Some(&b'{') => {
                i = scan::braces(bytes, i + 2, 1, 0);
                prev = Some(b'}');
            }
            b'$' if bytes.get(i + 1) == Some(&b'\'') => {
                i = scan::ansi_c(bytes, i + 2);
                prev = Some(b'\'');
            }
            // `#` starts a comment only where a word could start; elsewhere it
            // is part of a word such as an assignment value or `10#`.
            b'#' if prev.is_none_or(|p| matches!(p, b';' | b'|' | b'&' | b'(' | b'!')) => {
                while i < len && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            // bash keeps a `((` arithmetic command inside the line only where
            // a command can start; a `((` inside a word does not.
            b'(' if bytes.get(i + 1) == Some(&b'(')
                && prev.is_none_or(|p| {
                    matches!(p, b';' | b'|' | b'&' | b'(' | b'!' | b'{' | b')')
                }) =>
            {
                i = scan::parens(bytes, i + 1, 1, 0);
                prev = Some(b')');
            }
            b' ' | b'\t' | b'\r' => i += 1,
            _ => {
                prev = Some(bytes[i]);
                i += 1;
            }
        }
    }
    len
}
