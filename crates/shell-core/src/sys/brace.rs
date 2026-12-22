use shell_syntax::Span;
use shell_syntax::ast::{Name, Param, ParamOp, Word, WordPart};

use crate::state::budget::{Budget, Overrun};

#[derive(Debug, Clone, Copy)]
enum Item<'a> {
    Raw(char),
    Part(&'a WordPart),
}

type Alternatives<'a> = Vec<Vec<Item<'a>>>;

#[derive(Debug)]
pub struct Braced<'a> {
    items: Alternatives<'a>,
    span: Span,
}

impl Braced<'_> {
    pub fn footprint(&self) -> usize {
        let item = size_of::<Item>();
        let list = size_of::<Vec<Item>>();
        self.items.iter().map(|word| list + word.len() * item).sum()
    }

    pub fn words(&self) -> impl Iterator<Item = Word> + '_ {
        self.items.iter().map(|item| Word {
            parts: rebuild(item, self.span),
            span: self.span,
        })
    }
}

fn weigh(items: &[Item]) -> usize {
    items
        .iter()
        .map(|item| match item {
            Item::Part(part) => {
                let span = part.span();
                span.end.saturating_sub(span.start).max(1)
            }
            _ => 1,
        })
        .sum()
}

pub fn expand<'a>(budget: &mut Budget, word: &'a Word) -> Result<Option<Braced<'a>>, Overrun> {
    let has_brace = word
        .parts
        .iter()
        .any(|part| matches!(part, WordPart::Literal { text, .. } if text.contains('{')));
    if !has_brace {
        return Ok(None);
    }
    let mut items = Vec::new();
    for part in &word.parts {
        match part {
            WordPart::Literal { text, .. } => items.extend(text.chars().map(Item::Raw)),
            other => items.push(Item::Part(other)),
        }
    }
    let Some(expanded) = expand_group(&items, budget)? else {
        return Ok(None);
    };
    budget.words(expanded.len())?;
    Ok(Some(Braced {
        items: expanded,
        span: word.span,
    }))
}

fn expand_items<'a>(items: &[Item<'a>], budget: &mut Budget) -> Result<Alternatives<'a>, Overrun> {
    match expand_group(items, budget)? {
        Some(words) => Ok(words),
        None => {
            budget.word(weigh(items))?;
            Ok(vec![items.to_vec()])
        }
    }
}

fn expand_group<'a>(
    items: &[Item<'a>],
    budget: &mut Budget,
) -> Result<Option<Alternatives<'a>>, Overrun> {
    let Some((open, close, alternatives)) = find_group(items, budget)? else {
        return Ok(None);
    };
    let suffixes = expand_items(&items[close + 1..], budget)?;
    let count = budget.product(alternatives.len(), suffixes.len())?;
    let head = weigh(&items[..open]);
    let mut out = Vec::with_capacity(count);
    for alternative in &alternatives {
        let middle = head + weigh(alternative);
        for suffix in &suffixes {
            budget.word(middle + weigh(suffix))?;
            let len = open + alternative.len() + suffix.len();
            let mut word = Vec::with_capacity(len);
            word.extend_from_slice(&items[..open]);
            word.extend_from_slice(alternative);
            word.extend_from_slice(suffix);
            out.push(word);
        }
    }
    Ok(Some(out))
}

fn rebuild(items: &[Item], span: Span) -> Vec<WordPart> {
    let mut parts = Vec::new();
    let mut text = String::new();
    let mut items = items.iter().copied().peekable();
    while let Some(item) = items.next() {
        match item {
            Item::Raw('\\') => {
                flush(&mut parts, &mut text, span);
                match items.next_if(|next| matches!(next, Item::Raw(_))) {
                    Some(Item::Raw(ch)) => parts.push(WordPart::Escaped { ch, span }),
                    _ => parts.push(WordPart::SingleQuoted {
                        text: String::new(),
                        span,
                    }),
                }
            }
            Item::Raw(ch) => text.push(ch),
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

fn find_group<'a>(
    items: &[Item<'a>],
    budget: &mut Budget,
) -> Result<Option<(usize, usize, Alternatives<'a>)>, Overrun> {
    budget.scan(items.len())?;
    let mut pairs = Vec::new();
    let mut stack = Vec::new();
    for (i, &item) in items.iter().enumerate() {
        if is_brace(item, '{') {
            stack.push(i);
        } else if is_brace(item, '}')
            && let Some(open) = stack.pop()
        {
            pairs.push((open, i));
        }
    }
    pairs.sort_unstable();
    for (open, close) in pairs {
        budget.scan(close - open)?;
        let mut depth = 0usize;
        let mut commas = Vec::new();
        for (i, &item) in items.iter().enumerate().take(close).skip(open) {
            if is_brace(item, '{') {
                depth += 1;
            } else if is_brace(item, '}') {
                depth -= 1;
            } else if depth == 1 && is_brace(item, ',') {
                commas.push(i);
            }
        }
        let inner = &items[open + 1..close];
        let alternatives = if commas.is_empty() {
            sequence(inner, budget)?
        } else {
            let bounds = [open].into_iter().chain(commas).chain([close]);
            let bounds: Vec<usize> = bounds.collect();
            let mut all = Vec::new();
            for w in bounds.windows(2) {
                let piece = expand_items(&items[w[0] + 1..w[1]], budget)?;
                budget.list(all.len() + piece.len())?;
                all.extend(piece);
            }
            Some(all)
        };
        if let Some(alternatives) = alternatives {
            return Ok(Some((open, close, alternatives)));
        }
    }
    Ok(None)
}

fn sequence<'a>(
    inner: &[Item<'a>],
    budget: &mut Budget,
) -> Result<Option<Alternatives<'a>>, Overrun> {
    let Some(text) = inner
        .iter()
        .map(|item| match item {
            Item::Raw(ch) => Some(*ch),
            _ => None,
        })
        .collect::<Option<String>>()
    else {
        return Ok(None);
    };
    let mut parts = text.split("..");
    let (Some(from), Some(to)) = (parts.next(), parts.next()) else {
        return Ok(None);
    };
    let step = match parts.next() {
        Some(step) if is_int(step) => match step.parse::<i64>() {
            Ok(step) => Some(step.unsigned_abs().max(1)),
            Err(_) => return Ok(None),
        },
        Some(_) => return Ok(None),
        None => None,
    };
    if parts.next().is_some() {
        return Ok(None);
    }
    let step = step.unwrap_or(1) as i128;
    let strings = if is_int(from) && is_int(to) {
        numbers(from, to, step, budget)?
    } else {
        let (Some(a), Some(b)) = (single_char(from), single_char(to)) else {
            return Ok(None);
        };
        let (a, b) = (a as i128, b as i128);
        let len = count(a, b, step);
        budget.list(len)?;
        budget.chars(len.saturating_mul(2))?;
        Some(
            walk(a, b, step)
                .filter_map(|c| u32::try_from(c).ok().and_then(char::from_u32))
                .map(String::from)
                .collect(),
        )
    };
    let Some(strings) = strings else {
        return Ok(None);
    };
    let mut out = Vec::with_capacity(strings.len());
    for string in strings {
        out.push(string.chars().map(Item::Raw).collect());
    }
    Ok(Some(out))
}

fn is_int(s: &str) -> bool {
    let digits = s.strip_prefix('-').unwrap_or(s);
    !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
}

fn single_char(s: &str) -> Option<char> {
    let mut chars = s.chars();
    let ch = chars.next()?;
    (chars.next().is_none() && ch.is_ascii_alphabetic()).then_some(ch)
}

fn zero_padded(s: &str) -> bool {
    let digits = s.strip_prefix('-').unwrap_or(s);
    digits.len() > 1 && digits.starts_with('0')
}

fn numbers(
    from: &str,
    to: &str,
    step: i128,
    budget: &mut Budget,
) -> Result<Option<Vec<String>>, Overrun> {
    let (Ok(a), Ok(b)) = (from.parse::<i64>(), to.parse::<i64>()) else {
        return Ok(None);
    };
    let (a, b) = (i128::from(a), i128::from(b));
    let len = count(a, b, step);
    budget.list(len)?;
    let width = if zero_padded(from) || zero_padded(to) {
        from.len().max(to.len())
    } else {
        0
    };
    budget.chars(len.saturating_mul(width.max(widest(a, b)).saturating_add(1)))?;
    Ok(Some(walk(a, b, step).map(|n| padded(n, width)).collect()))
}

fn widest(a: i128, b: i128) -> usize {
    let digits = a.unsigned_abs().max(b.unsigned_abs()).max(1).ilog10() as usize + 1;
    digits + usize::from(a < 0 || b < 0)
}

fn padded(n: i128, width: usize) -> String {
    let digits = n.unsigned_abs().to_string();
    let sign = usize::from(n < 0);
    let zeros = width.saturating_sub(digits.len() + sign);
    let mut out = String::with_capacity(sign + zeros + digits.len());
    if n < 0 {
        out.push('-');
    }
    out.extend(std::iter::repeat_n('0', zeros));
    out.push_str(&digits);
    out
}

fn count(a: i128, b: i128, step: i128) -> usize {
    usize::try_from(a.abs_diff(b) / step as u128 + 1).unwrap_or(usize::MAX)
}

fn walk(a: i128, b: i128, step: i128) -> impl Iterator<Item = i128> {
    let signed = if a <= b { step } else { -step };
    (0..count(a, b, step) as i128).map(move |i| a + i * signed)
}

#[cfg(test)]
#[path = "../../tests/unit/sys/brace.rs"]
mod tests;
