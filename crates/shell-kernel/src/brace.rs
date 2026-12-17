use shell_syntax::Span;
use shell_syntax::ast::{Name, Param, ParamOp, Word, WordPart};

use crate::budget::{Meter, Overrun};

#[derive(Clone, Copy)]
enum Item<'a> {
    Raw(char),
    Quoted(char),
    Part(&'a WordPart),
}

type Alternatives<'a> = Vec<Vec<Item<'a>>>;

pub fn expand(word: &Word) -> Result<Option<Vec<Word>>, Overrun> {
    let mut items = Vec::new();
    for part in &word.parts {
        match part {
            WordPart::Literal { text, .. } => items.extend(text.chars().map(Item::Raw)),
            other => items.push(Item::Part(other)),
        }
    }
    let Some(expanded) = expand_group(&items, &mut Meter::default())? else {
        return Ok(None);
    };
    let words = expanded
        .into_iter()
        .map(|item| Word {
            parts: rebuild(&item, word.span),
            span: word.span,
        })
        .collect();
    Ok(Some(words))
}

fn expand_items<'a>(items: &[Item<'a>], meter: &mut Meter) -> Result<Alternatives<'a>, Overrun> {
    match expand_group(items, meter)? {
        Some(words) => Ok(words),
        None => {
            meter.word(items.len())?;
            Ok(vec![items.to_vec()])
        }
    }
}

fn expand_group<'a>(
    items: &[Item<'a>],
    meter: &mut Meter,
) -> Result<Option<Alternatives<'a>>, Overrun> {
    let Some((open, close, alternatives)) = find_group(items, meter)? else {
        return Ok(None);
    };
    let suffixes = expand_items(&items[close + 1..], meter)?;
    let count = meter.product(alternatives.len(), suffixes.len())?;
    let mut out = Vec::with_capacity(count);
    for alternative in &alternatives {
        for suffix in &suffixes {
            let len = open + alternative.len() + suffix.len();
            meter.word(len)?;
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

fn find_group<'a>(
    items: &[Item<'a>],
    meter: &mut Meter,
) -> Result<Option<(usize, usize, Alternatives<'a>)>, Overrun> {
    meter.scan(items.len())?;
    let mut closes = vec![None; items.len()];
    let mut stack = Vec::new();
    for (i, &item) in items.iter().enumerate() {
        if is_brace(item, '{') {
            stack.push(i);
        } else if is_brace(item, '}')
            && let Some(open) = stack.pop()
        {
            closes[open] = Some(i);
        }
    }
    for open in (0..items.len()).filter(|&i| is_brace(items[i], '{')) {
        let Some(close) = closes[open] else {
            continue;
        };
        meter.scan(close - open)?;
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
            sequence(inner, meter)?
        } else {
            let bounds = [open].into_iter().chain(commas).chain([close]);
            let bounds: Vec<usize> = bounds.collect();
            let mut all = Vec::new();
            for w in bounds.windows(2) {
                let piece = expand_items(&items[w[0] + 1..w[1]], meter)?;
                meter.list(all.len() + piece.len())?;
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
    meter: &mut Meter,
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
        numbers(from, to, step, meter)?
    } else {
        let (Some(a), Some(b)) = (single_char(from), single_char(to)) else {
            return Ok(None);
        };
        let (a, b) = (a as i128, b as i128);
        meter.list(count(a, b, step))?;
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
        meter.word(string.len())?;
        out.push(
            string
                .chars()
                .map(|ch| match ch.is_ascii_alphanumeric() {
                    true => Item::Raw(ch),
                    false => Item::Quoted(ch),
                })
                .collect(),
        );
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
    (chars.next().is_none() && ch.is_ascii() && !ch.is_ascii_digit()).then_some(ch)
}

fn zero_padded(s: &str) -> bool {
    let digits = s.strip_prefix('-').unwrap_or(s);
    digits.len() > 1 && digits.starts_with('0')
}

fn numbers(
    from: &str,
    to: &str,
    step: i128,
    meter: &mut Meter,
) -> Result<Option<Vec<String>>, Overrun> {
    let (Ok(a), Ok(b)) = (from.parse::<i64>(), to.parse::<i64>()) else {
        return Ok(None);
    };
    let (a, b) = (i128::from(a), i128::from(b));
    meter.list(count(a, b, step))?;
    let width = if zero_padded(from) || zero_padded(to) {
        from.len().max(to.len())
    } else {
        0
    };
    Ok(Some(
        walk(a, b, step).map(|n| format!("{n:0width$}")).collect(),
    ))
}

fn count(a: i128, b: i128, step: i128) -> usize {
    usize::try_from(a.abs_diff(b) / step as u128 + 1).unwrap_or(usize::MAX)
}

fn walk(a: i128, b: i128, step: i128) -> impl Iterator<Item = i128> {
    let signed = if a <= b { step } else { -step };
    (0..count(a, b, step) as i128).map(move |i| a + i * signed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::budget::MAX_WORDS;
    use shell_syntax::ast::Command;

    fn argument(script: &str) -> Word {
        let program = shell_syntax::parse(script).unwrap();
        match &program.items[0].pipeline.commands[0] {
            Command::Simple(simple) => simple.words[1].clone(),
            _ => unreachable!(),
        }
    }

    fn texts(words: &[Word]) -> Vec<String> {
        words
            .iter()
            .map(|word| {
                word.parts
                    .iter()
                    .map(|part| match part {
                        WordPart::Literal { text, .. } => text.clone(),
                        WordPart::Escaped { ch, .. } => ch.to_string(),
                        _ => String::new(),
                    })
                    .collect()
            })
            .collect()
    }

    #[test]
    fn a_product_over_the_word_limit_is_refused_before_it_is_built() {
        for script in [
            "echo {1..1000000}{1..1000000}",
            "echo {a,b}{1..4194304}",
            "echo {1..4194305}",
            "echo {1..9223372036854775807}",
            "echo {a..z}{a..z}{a..z}{a..z}{a..z}{a..z}{a..z}{a..z}{a..z}{a..z}",
        ] {
            let err = expand(&argument(script)).unwrap_err();
            assert_eq!(err.limit, MAX_WORDS, "{script}");
        }
    }

    #[test]
    fn a_product_inside_the_limit_expands_in_bash_order() {
        let words = expand(&argument("echo x{1..3}{a,b}")).unwrap().unwrap();
        assert_eq!(
            texts(&words),
            ["x1a", "x1b", "x2a", "x2b", "x3a", "x3b"].map(String::from)
        );
        let many = expand(&argument("echo {1..200}{1..200}")).unwrap().unwrap();
        assert_eq!(many.len(), 40_000);
    }

    #[test]
    fn bounds_beyond_i64_are_not_a_sequence() {
        for script in [
            "echo {1..99999999999999999999}",
            "echo {1..5..99999999999999999999}",
        ] {
            assert!(expand(&argument(script)).unwrap().is_none(), "{script}");
        }
        let words = expand(&argument(
            "echo {-9223372036854775808..-9223372036854775806}",
        ))
        .unwrap()
        .unwrap();
        assert_eq!(words.len(), 3);
    }
}
