use crate::ast::{Word, WordPart};
use crate::lexer::PResult;
use crate::parser::{Coords, Parser};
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
            None => self
                .bytes
                .get(tok_end..)
                .and_then(|rest| rest.iter().position(|&b| b == b'\n'))
                .map_or(len, |i| tok_end + i + 1),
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
