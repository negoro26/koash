const MAX_REGION_DEPTH: usize = 512;
const MAX_BRACKET_DEPTH: usize = 64;

pub(crate) fn quote(b: &[u8], mut i: usize, ansi: bool) -> Option<usize> {
    while let Some(&c) = b.get(i) {
        i += 1 + usize::from(ansi && c == b'\\');
        if c == b'\'' {
            return Some(i);
        }
    }
    None
}

pub(crate) fn skip(b: &[u8], i: usize, close: u8) -> Option<usize> {
    region(b, i, close, 0)
}

fn region(b: &[u8], mut i: usize, close: u8, depth: usize) -> Option<usize> {
    let mut open = 1usize;
    if depth >= MAX_REGION_DEPTH {
        return None;
    }
    let quoted = matches!(close, b'"' | b'`');
    while let Some(&c) = b.get(i) {
        i += 1;
        let next = b.get(i).copied();
        match c {
            _ if c == close => {
                open -= 1;
                if open == 0 {
                    return Some(i);
                }
            }
            b'\\' => i += 1,
            b'(' if close == b')' => open += 1,
            b'[' if close == b']' => {
                open += 1;
                if open > MAX_BRACKET_DEPTH {
                    return None;
                }
            }
            b'\'' if !quoted => i = quote(b, i, false)?,
            b'"' if close != b'`' => i = region(b, i, c, depth + 1)?,
            b'`' => i = region(b, i, c, depth + 1)?,
            b'$' if next == Some(b'(') => i = region(b, i + 1, b')', depth + 1)?,
            b'$' if next == Some(b'{') && !quoted => i = region(b, i + 1, b'}', depth + 1)?,
            b'$' if next == Some(b'\'') && !quoted => i = quote(b, i + 1, true)?,
            _ => {}
        }
    }
    None
}
