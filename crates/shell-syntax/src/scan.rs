// Region nesting recurses; the cap keeps adversarial quoting from overflowing
// the stack. The parser itself rejects constructs nested past 64 anyway.

const MAX_REGION_DEPTH: usize = 512;

// Without a cap, `a[ a[ a[ ...` (no `]`) rescans the whole tail from every
// candidate word, turning the parse quadratic. The parser rejects nesting
// past 64 anyway, so a deeper subscript is not worth chasing.
const MAX_BRACKET_DEPTH: usize = 64;

pub(crate) fn single_quoted(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() {
        if bytes[i] == b'\'' {
            return i + 1;
        }
        i += 1;
    }
    bytes.len()
}

pub(crate) fn ansi_c(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() {
        match bytes[i] {
            b'\'' => return i + 1,
            b'\\' => i += 1,
            _ => {}
        }
        i += 1;
    }
    bytes.len()
}

pub(crate) fn double_quoted(bytes: &[u8], mut i: usize, depth: usize) -> usize {
    if depth >= MAX_REGION_DEPTH {
        return bytes.len();
    }
    while i < bytes.len() {
        match bytes[i] {
            b'"' => return i + 1,
            b'\\' => i += 1,
            b'$' if bytes.get(i + 1) == Some(&b'(') => {
                i = parens(bytes, i + 2, 1, depth + 1);
                continue;
            }
            b'`' => {
                i = backquote(bytes, i + 1, depth + 1);
                continue;
            }
            _ => {}
        }
        i += 1;
    }
    bytes.len()
}

pub(crate) fn backquote(bytes: &[u8], mut i: usize, depth: usize) -> usize {
    if depth >= MAX_REGION_DEPTH {
        return bytes.len();
    }
    while i < bytes.len() {
        match bytes[i] {
            b'`' => return i + 1,
            b'\\' => i += 1,
            b'$' if bytes.get(i + 1) == Some(&b'(') => {
                i = parens(bytes, i + 2, 1, depth + 1);
                continue;
            }
            _ => {}
        }
        i += 1;
    }
    bytes.len()
}

pub(crate) fn parens(bytes: &[u8], mut i: usize, mut open: usize, depth: usize) -> usize {
    if depth >= MAX_REGION_DEPTH {
        return bytes.len();
    }
    while i < bytes.len() {
        match bytes[i] {
            b'(' => open += 1,
            b')' => {
                open -= 1;
                if open == 0 {
                    return i + 1;
                }
            }
            b'\\' => i += 1,
            b'\'' => {
                i = single_quoted(bytes, i + 1);
                continue;
            }
            b'"' => {
                i = double_quoted(bytes, i + 1, depth + 1);
                continue;
            }
            b'`' => {
                i = backquote(bytes, i + 1, depth + 1);
                continue;
            }
            b'$' if bytes.get(i + 1) == Some(&b'{') => {
                i = braces(bytes, i + 2, 1, depth + 1);
                continue;
            }
            b'$' if bytes.get(i + 1) == Some(&b'\'') => {
                i = ansi_c(bytes, i + 2);
                continue;
            }
            _ => {}
        }
        i += 1;
    }
    bytes.len()
}

pub(crate) fn braces(bytes: &[u8], mut i: usize, mut open: usize, depth: usize) -> usize {
    if depth >= MAX_REGION_DEPTH {
        return bytes.len();
    }
    while i < bytes.len() {
        match bytes[i] {
            b'}' => {
                open -= 1;
                if open == 0 {
                    return i + 1;
                }
            }
            b'$' if bytes.get(i + 1) == Some(&b'{') => {
                open += 1;
                i += 1;
            }
            b'$' if bytes.get(i + 1) == Some(&b'(') => {
                i = parens(bytes, i + 2, 1, depth + 1);
                continue;
            }
            b'\\' => i += 1,
            b'\'' => {
                i = single_quoted(bytes, i + 1);
                continue;
            }
            b'"' => {
                i = double_quoted(bytes, i + 1, depth + 1);
                continue;
            }
            b'`' => {
                i = backquote(bytes, i + 1, depth + 1);
                continue;
            }
            b'$' if bytes.get(i + 1) == Some(&b'\'') => {
                i = ansi_c(bytes, i + 2);
                continue;
            }
            _ => {}
        }
        i += 1;
    }
    bytes.len()
}

pub(crate) fn bracket_close(bytes: &[u8], mut i: usize, depth: usize) -> Option<usize> {
    if depth >= MAX_REGION_DEPTH {
        return None;
    }
    let mut open = 1usize;
    while i < bytes.len() {
        match bytes[i] {
            b'[' => {
                open += 1;
                if open > MAX_BRACKET_DEPTH {
                    return None;
                }
            }
            b']' => {
                open -= 1;
                if open == 0 {
                    return Some(i);
                }
            }
            b'\\' => i += 1,
            b'\'' => {
                i = single_quoted(bytes, i + 1);
                continue;
            }
            b'"' => {
                i = double_quoted(bytes, i + 1, depth + 1);
                continue;
            }
            b'`' => {
                i = backquote(bytes, i + 1, depth + 1);
                continue;
            }
            b'$' if bytes.get(i + 1) == Some(&b'(') => {
                i = parens(bytes, i + 2, 1, depth + 1);
                continue;
            }
            b'$' if bytes.get(i + 1) == Some(&b'{') => {
                i = braces(bytes, i + 2, 1, depth + 1);
                continue;
            }
            b'$' if bytes.get(i + 1) == Some(&b'\'') => {
                i = ansi_c(bytes, i + 2);
                continue;
            }
            _ => {}
        }
        i += 1;
    }
    None
}
