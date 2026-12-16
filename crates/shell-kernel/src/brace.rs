use crate::pathname::{Kind, Sym};

const MAX_SEQUENCE: i128 = 1_000_000;

pub fn expand(syms: &[Sym]) -> Vec<Vec<Sym>> {
    let Some((open, close, alternatives)) = find_group(syms) else {
        return vec![syms.to_vec()];
    };
    let suffixes = expand(&syms[close + 1..]);
    let mut out = Vec::with_capacity(alternatives.len() * suffixes.len());
    for alternative in &alternatives {
        for suffix in &suffixes {
            let mut word = Vec::with_capacity(open + alternative.len() + suffix.len());
            word.extend_from_slice(&syms[..open]);
            word.extend_from_slice(alternative);
            word.extend_from_slice(suffix);
            out.push(word);
        }
    }
    out
}

fn is_brace(sym: Sym, ch: char) -> bool {
    sym.kind == Kind::Raw && sym.ch == ch
}

fn find_group(syms: &[Sym]) -> Option<(usize, usize, Vec<Vec<Sym>>)> {
    for open in (0..syms.len()).filter(|&i| is_brace(syms[i], '{')) {
        let mut depth = 0usize;
        let mut commas = Vec::new();
        let close = syms.iter().enumerate().skip(open).find_map(|(i, &sym)| {
            match (is_brace(sym, '{'), is_brace(sym, '}')) {
                (true, _) => depth += 1,
                (_, true) => depth -= 1,
                _ if depth == 1 && is_brace(sym, ',') => commas.push(i),
                _ => {}
            }
            (depth == 0).then_some(i)
        });
        let Some(close) = close else {
            continue;
        };
        let inner = &syms[open + 1..close];
        let alternatives = if commas.is_empty() {
            sequence(inner)
        } else {
            let bounds = [open].into_iter().chain(commas).chain([close]);
            let bounds: Vec<usize> = bounds.collect();
            let pieces = bounds.windows(2).map(|w| &syms[w[0] + 1..w[1]]);
            Some(pieces.flat_map(expand).collect())
        };
        if let Some(alternatives) = alternatives {
            return Some((open, close, alternatives));
        }
    }
    None
}

fn sequence(inner: &[Sym]) -> Option<Vec<Vec<Sym>>> {
    if inner.iter().any(|s| s.kind != Kind::Raw) {
        return None;
    }
    let text: String = inner.iter().map(|s| s.ch).collect();
    let mut parts = text.split("..");
    let (from, to) = (parts.next()?, parts.next()?);
    let step = match parts.next() {
        Some(step) if is_int(step) => Some(step.parse::<i128>().ok()?.unsigned_abs().max(1)),
        Some(_) => return None,
        None => None,
    };
    if parts.next().is_some() {
        return None;
    }
    let step = step.unwrap_or(1) as i128;
    let items: Vec<String> = if is_int(from) && is_int(to) {
        numbers(from, to, step)?
    } else {
        let (a, b) = (single_char(from)?, single_char(to)?);
        let count = (a as i128 - b as i128).abs() / step + 1;
        if count > MAX_SEQUENCE {
            return None;
        }
        walk(a as i128, b as i128, step)
            .filter_map(|c| u32::try_from(c).ok().and_then(char::from_u32))
            .map(String::from)
            .collect()
    };
    Some(
        items
            .into_iter()
            .map(|item| {
                item.chars()
                    .map(|ch| Sym {
                        ch,
                        kind: Kind::Quoted,
                    })
                    .collect()
            })
            .collect(),
    )
}

fn is_int(s: &str) -> bool {
    let digits = s.strip_prefix('-').unwrap_or(s);
    !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
}

fn single_char(s: &str) -> Option<char> {
    let mut chars = s.chars();
    let ch = chars.next()?;
    (chars.next().is_none() && ch.is_ascii() && !ch.is_ascii_digit()).then_some(ch)
}

fn zero_padded(s: &str) -> bool {
    let digits = s.strip_prefix('-').unwrap_or(s);
    digits.len() > 1 && digits.starts_with('0')
}

fn numbers(from: &str, to: &str, step: i128) -> Option<Vec<String>> {
    let (a, b) = (from.parse::<i128>().ok()?, to.parse::<i128>().ok()?);
    if (a - b).abs() / step + 1 > MAX_SEQUENCE {
        return None;
    }
    let width = if zero_padded(from) || zero_padded(to) {
        from.len().max(to.len())
    } else {
        0
    };
    Some(walk(a, b, step).map(|n| format!("{n:0width$}")).collect())
}

fn walk(a: i128, b: i128, step: i128) -> impl Iterator<Item = i128> {
    let signed = if a <= b { step } else { -step };
    let count = (a - b).abs() / step + 1;
    (0..count).map(move |i| a + i * signed)
}
