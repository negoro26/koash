use shell_syntax::Span;
use shell_syntax::ast::{Name, Param, ParamOp, Word, WordPart};

const MAX_SEQUENCE: i128 = 1_000_000;

#[derive(Clone, Copy)]
enum Item<'a> {
    Raw(char),
    Quoted(char),
    Part(&'a WordPart),
}

pub fn expand(word: &Word) -> Option<Vec<Word>> {
    let mut items = Vec::new();
    for part in &word.parts {
        match part {
            WordPart::Literal { text, .. } => items.extend(text.chars().map(Item::Raw)),
            other => items.push(Item::Part(other)),
        }
    }
    let words = expand_group(&items)?
        .iter()
        .map(|item| Word {
            parts: rebuild(item, word.span),
            span: word.span,
        })
        .collect();
    Some(words)
}

fn expand_items<'a>(items: &[Item<'a>]) -> Vec<Vec<Item<'a>>> {
    expand_group(items).unwrap_or_else(|| vec![items.to_vec()])
}

fn expand_group<'a>(items: &[Item<'a>]) -> Option<Vec<Vec<Item<'a>>>> {
    let (open, close, alternatives) = find_group(items)?;
    let suffixes = expand_items(&items[close + 1..]);
    let mut out = Vec::with_capacity(alternatives.len() * suffixes.len());
    for alternative in &alternatives {
        for suffix in &suffixes {
            let mut word = Vec::with_capacity(open + alternative.len() + suffix.len());
            word.extend_from_slice(&items[..open]);
            word.extend_from_slice(alternative);
            word.extend_from_slice(suffix);
            out.push(word);
        }
    }
    Some(out)
}

fn rebuild(items: &[Item], span: Span) -> Vec<WordPart> {
    let mut parts = Vec::new();
    let mut text = String::new();
    for item in items {
        match *item {
            Item::Raw(ch) => text.push(ch),
            Item::Quoted(ch) => {
                flush(&mut parts, &mut text, span);
                parts.push(WordPart::Escaped { ch, span });
            }
            Item::Part(part) => {
                flush(&mut parts, &mut text, span);
                parts.push(part.clone());
            }
        }
    }
    flush(&mut parts, &mut text, span);
    parts
}

fn flush(parts: &mut Vec<WordPart>, text: &mut String, span: Span) {
    if let Some(WordPart::Param(p)) = parts.last_mut()
        && !p.braced
        && matches!(p.op, ParamOp::Get)
        && let Param::Named(name) = &p.param
    {
        let len = text
            .find(|c: char| c != '_' && !c.is_ascii_alphanumeric())
            .unwrap_or(text.len());
        if let Some(joined) = Name::parse(&format!("{name}{}", &text[..len])) {
            p.param = Param::Named(joined);
            text.drain(..len);
        }
    }
    if !text.is_empty() {
        parts.push(WordPart::Literal {
            text: std::mem::take(text),
            span,
        });
    }
}

fn is_brace(item: Item, ch: char) -> bool {
    matches!(item, Item::Raw(c) if c == ch)
}

fn find_group<'a>(items: &[Item<'a>]) -> Option<(usize, usize, Vec<Vec<Item<'a>>>)> {
    for open in (0..items.len()).filter(|&i| is_brace(items[i], '{')) {
        let mut depth = 0usize;
        let mut commas = Vec::new();
        let close = items.iter().enumerate().skip(open).find_map(|(i, &item)| {
            match (is_brace(item, '{'), is_brace(item, '}')) {
                (true, _) => depth += 1,
                (_, true) => depth -= 1,
                _ if depth == 1 && is_brace(item, ',') => commas.push(i),
                _ => {}
            }
            (depth == 0).then_some(i)
        });
        let Some(close) = close else {
            continue;
        };
        let inner = &items[open + 1..close];
        let alternatives = if commas.is_empty() {
            sequence(inner)
        } else {
            let bounds = [open].into_iter().chain(commas).chain([close]);
            let bounds: Vec<usize> = bounds.collect();
            let pieces = bounds.windows(2).map(|w| &items[w[0] + 1..w[1]]);
            Some(pieces.flat_map(expand_items).collect())
        };
        if let Some(alternatives) = alternatives {
            return Some((open, close, alternatives));
        }
    }
    None
}

fn sequence<'a>(inner: &[Item<'a>]) -> Option<Vec<Vec<Item<'a>>>> {
    let text: String = inner
        .iter()
        .map(|item| match item {
            Item::Raw(ch) => Some(*ch),
            _ => None,
        })
        .collect::<Option<_>>()?;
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
                    .map(|ch| match ch.is_ascii_alphanumeric() {
                        true => Item::Raw(ch),
                        false => Item::Quoted(ch),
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
