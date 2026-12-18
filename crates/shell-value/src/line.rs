use std::borrow::Cow;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum End {
    None,
    Lf,
    CrLf,
    Cr,
}

impl End {
    pub(crate) fn bytes(self) -> &'static [u8] {
        match self {
            End::None => b"",
            End::Lf => b"\n",
            End::CrLf => b"\r\n",
            End::Cr => b"\r",
        }
    }

    pub(crate) fn has_cr(self) -> bool {
        matches!(self, End::CrLf | End::Cr)
    }
}

#[derive(Debug, Clone)]
pub struct Line<'a> {
    body: &'a [u8],
    text: Cow<'a, str>,
    end: End,
}

impl<'a> Line<'a> {
    pub fn new(raw: &'a [u8]) -> Self {
        let (body, end) = match raw.strip_suffix(b"\n") {
            Some(rest) => match rest.strip_suffix(b"\r") {
                Some(body) => (body, End::CrLf),
                None => (rest, End::Lf),
            },
            None => match raw.strip_suffix(b"\r") {
                Some(body) => (body, End::Cr),
                None => (raw, End::None),
            },
        };
        Line {
            body,
            text: String::from_utf8_lossy(body),
            end,
        }
    }

    pub fn terminated(mut self) -> Self {
        self.end = match self.end {
            End::None => End::Lf,
            End::Cr => End::CrLf,
            end => end,
        };
        self
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn tag(&self) -> [u8; 3] {
        crate::hashline_bytes(self.body)
    }

    pub fn terminator(&self) -> &'static [u8] {
        self.end.bytes()
    }

    pub(crate) fn end(&self) -> End {
        self.end
    }

    pub(crate) fn body_if_lossy(&self) -> Option<&'a [u8]> {
        matches!(self.text, Cow::Owned(_)).then_some(self.body)
    }
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Verbatim {
    spans: Vec<(u64, u64, u64)>,
    bytes: Vec<u8>,
}

impl Verbatim {
    pub(crate) fn push(&mut self, display_off: u64, body: &[u8]) {
        let at = self.bytes.len() as u64;
        self.bytes.extend_from_slice(body);
        self.spans.push((display_off, at, body.len() as u64));
    }

    pub(crate) fn get(&self, display_off: u64) -> Option<&[u8]> {
        let slot = self
            .spans
            .binary_search_by_key(&display_off, |span| span.0)
            .ok()?;
        let (_, at, len) = self.spans[slot];
        self.bytes.get(at as usize..at as usize + len as usize)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_splits_into_text_and_the_terminator_it_had() {
        let cases: [(&[u8], &str, End); 7] = [
            (b"a\n", "a", End::Lf),
            (b"a\r\n", "a", End::CrLf),
            (b"a", "a", End::None),
            (b"a\r", "a", End::Cr),
            (b"a\r\r\n", "a\r", End::CrLf),
            (b"\n", "", End::Lf),
            (b"", "", End::None),
        ];
        for (raw, text, end) in cases {
            let line = Line::new(raw);
            assert_eq!((line.text(), line.end()), (text, end), "{raw:?}");
            assert!(line.body_if_lossy().is_none());
        }
    }

    #[test]
    fn invalid_utf8_keeps_its_bytes_beside_the_display_text() {
        let line = Line::new(b"a\xff\r\n");
        assert_eq!(line.text(), "a\u{fffd}");
        assert_eq!(line.body_if_lossy(), Some(&b"a\xff"[..]));
        assert_eq!(line.end(), End::CrLf);
    }

    #[test]
    fn termination_gives_an_open_line_its_newline() {
        assert_eq!(Line::new(b"a").terminated().end(), End::Lf);
        assert_eq!(Line::new(b"a\r").terminated().end(), End::CrLf);
        assert_eq!(Line::new(b"a\r\n").terminated().end(), End::CrLf);
    }

    #[test]
    fn the_tag_covers_the_raw_bytes_of_a_line_and_not_its_ending() {
        assert_eq!(Line::new(b"alpha\r\n").tag(), *b"nnw");
        assert_eq!(Line::new(b"alpha").tag(), Line::new(b"alpha\n").tag());
        assert_ne!(Line::new(b"a\xff").tag(), Line::new(b"a\xfe").tag());
        assert_ne!(
            Line::new(b"a\xff").tag(),
            Line::new("a\u{fffd}".as_bytes()).tag()
        );
    }
}
