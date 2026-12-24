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

fn quoted_end(b: &[u8], i: usize) -> Option<usize> {
    let after = i + 2;
    match (b.get(i)?, b.get(i + 1)) {
        (b'\'', _) => quote(b, i + 1, false),
        (c @ (b'"' | b'`'), _) => skip(b, i + 1, *c),
        (b'$', Some(b'(')) => skip(b, after, b')'),
        (b'$', Some(b'{')) => skip(b, after, b'}'),
        (b'$', Some(b'\'')) => quote(b, after, true),
        (b'\\', Some(c)) if c.is_ascii() => Some(after),
        _ => None,
    }
}

pub fn word_list(list: &str, separators: &str) -> String {
    let mut source = String::from(": ");
    let mut at = 0;
    while let Some(c) = list.get(at..).and_then(|rest| rest.chars().next()) {
        let end = quoted_end(list.as_bytes(), at);
        if let Some((end, text)) = end.and_then(|end| Some((end, list.get(at..end)?))) {
            source.push_str(text);
            at = end;
            continue;
        }
        at += c.len_utf8();
        if separators.contains(c) {
            source.push(' ');
        } else if c == '\'' {
            source.push_str("\\'");
        } else if c.is_whitespace() || "|&;()<>#\"`\\".contains(c) {
            source.extend(['\'', c, '\'']);
        } else {
            source.push(c);
        }
    }
    source
}
