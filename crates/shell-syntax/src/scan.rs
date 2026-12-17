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

pub(crate) fn skip(
    b: &[u8],
    mut i: usize,
    close: u8,
    mut open: usize,
    depth: usize,
) -> Option<usize> {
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
            b'"' if close != b'`' => i = skip(b, i, c, 1, depth + 1)?,
            b'`' => i = skip(b, i, c, 1, depth + 1)?,
            b'$' if next == Some(b'(') => i = skip(b, i + 1, b')', 1, depth + 1)?,
            b'$' if next == Some(b'{') && !quoted => i = skip(b, i + 1, b'}', 1, depth + 1)?,
            b'$' if next == Some(b'\'') && !quoted => i = quote(b, i + 1, true)?,
            _ => {}
        }
    }
    None
}
