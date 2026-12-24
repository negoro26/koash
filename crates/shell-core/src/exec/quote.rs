use std::collections::BTreeMap;
use std::fmt::Write;

use crate::VarValue;

#[derive(Clone, Copy)]
pub enum Quote {
    Bare,
    Single,
    Double,
}

pub fn quote(text: &str, style: Quote) -> String {
    if text.chars().any(|ch| ch.is_ascii_control()) {
        return ansi_c(text);
    }
    match style {
        Quote::Bare if is_bare(text) => text.to_string(),
        Quote::Bare | Quote::Single => format!("'{}'", text.replace('\'', "'\\''")),
        Quote::Double => {
            let mut out = String::from('"');
            for ch in text.chars() {
                if matches!(ch, '\\' | '"' | '$' | '`') {
                    out.push('\\');
                }
                out.push(ch);
            }
            out.push('"');
            out
        }
    }
}

fn is_bare(text: &str) -> bool {
    const SPECIAL: &str = " \t\n!\"$&'()*;<>?[\\]^`{|}";
    let mut previous = None;
    for ch in text.chars() {
        let tilde_or_hash_at_start = previous.is_none() && matches!(ch, '~' | '#');
        let tilde_after_separator = ch == '~' && matches!(previous, Some(':' | '='));
        if SPECIAL.contains(ch) || tilde_or_hash_at_start || tilde_after_separator {
            return false;
        }
        previous = Some(ch);
    }
    true
}

fn ansi_c(text: &str) -> String {
    let mut out = String::from("$'");
    for ch in text.chars() {
        match ch {
            '\x07' => out.push_str("\\a"),
            '\x08' => out.push_str("\\b"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\x0b' => out.push_str("\\v"),
            '\x0c' => out.push_str("\\f"),
            '\r' => out.push_str("\\r"),
            '\x1b' => out.push_str("\\E"),
            '\\' => out.push_str("\\\\"),
            '\'' => out.push_str("\\'"),
            ch if ch.is_ascii_control() => {
                let _ = write!(out, "\\{:03o}", ch as u32);
            }
            ch => out.push(ch),
        }
    }
    out.push('\'');
    out
}

fn key(text: &str) -> String {
    if is_bare(text) && text != "@" {
        text.to_string()
    } else {
        quote(text, Quote::Double)
    }
}

fn compound<K>(
    map: &BTreeMap<K, String>,
    key: impl Fn(&K) -> String,
    trailing_space: bool,
) -> String {
    let mut out = String::from('(');
    for (index, (name, text)) in map.iter().enumerate() {
        if index > 0 && !trailing_space {
            out.push(' ');
        }
        let _ = write!(out, "[{}]={}", key(name), quote(text, Quote::Double));
        if trailing_space {
            out.push(' ');
        }
    }
    out.push(')');
    out
}

pub(super) fn pairs(value: &VarValue) -> Option<String> {
    let value_of = |text: &String| quote(text, Quote::Double);
    match value {
        VarValue::Indexed(map) if !map.is_empty() => {
            let pairs = map
                .iter()
                .map(|(at, text)| format!("{at} {}", value_of(text)));
            Some(pairs.collect::<Vec<_>>().join(" "))
        }
        VarValue::Assoc(map) if !map.is_empty() => {
            let pairs = map.iter();
            Some(
                pairs
                    .map(|(name, text)| format!("{} {} ", key(name), value_of(text)))
                    .collect(),
            )
        }
        _ => None,
    }
}

pub fn assignment_rhs(value: &VarValue, scalar: Quote) -> Option<String> {
    match value {
        VarValue::Unset => None,
        VarValue::Scalar(text) => Some(quote(text, scalar)),
        VarValue::Indexed(map) => Some(compound(map, u64::to_string, false)),
        VarValue::Assoc(map) => Some(compound(map, |name| key(name), true)),
    }
}
