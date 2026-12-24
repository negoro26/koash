use std::time::{SystemTime, UNIX_EPOCH};

use nix::unistd::{User, geteuid};

use crate::Session;
use crate::sys::fs_util::format_time;
use crate::sys::pattern::Matcher;

pub(super) fn change_case(s: String, upper: bool, all: bool, pattern: Option<&Matcher>) -> String {
    let mut out = String::with_capacity(s.len());
    let mut convert = |c: char| {
        if pattern.is_none_or(|pat| pat.matches(c.encode_utf8(&mut [0; 4]))) {
            out.push(if upper {
                single(c.to_uppercase(), c)
            } else {
                single(c.to_lowercase(), c)
            });
        } else {
            out.push(c);
        }
    };
    let mut chars = s.chars();
    if all {
        chars.for_each(convert);
        return out;
    }
    if let Some(first) = chars.next() {
        convert(first);
    }
    out.push_str(chars.as_str());
    out
}

fn single(mut mapped: impl Iterator<Item = char>, c: char) -> char {
    match (mapped.next(), mapped.next()) {
        (Some(only), None) => only,
        _ => c,
    }
}

const DATES: [(char, &str); 5] = [
    ('d', "%a %b %d"),
    ('t', "%H:%M:%S"),
    ('T', "%I:%M:%S"),
    ('@', "%I:%M %p"),
    ('A', "%H:%M"),
];

pub(super) fn decode_prompt(text: &str, session: &Session) -> Result<String, String> {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('\\') {
        out.push_str(&rest[..at]);
        rest = &rest[at + 1..];
        let Some(c) = rest.chars().next() else {
            out.push('\\');
            break;
        };
        if c.is_digit(8) {
            let digits: String = rest.chars().take(3).collect();
            match u32::from_str_radix(&digits, 8) {
                Ok(code) => {
                    out.push(char::from(code as u8));
                    rest = &rest[digits.len()..];
                }
                Err(_) => out.push('\\'),
            }
            continue;
        }
        rest = &rest[c.len_utf8()..];
        if let Some((_, format)) = DATES.iter().find(|(letter, _)| *letter == c) {
            out.push_str(&now(format, session)?);
            continue;
        }
        match c {
            'D' if rest.starts_with('{') => {
                let (format, after) = rest[1..].split_once('}').unwrap_or((&rest[1..], ""));
                let format = if format.is_empty() { "%X" } else { format };
                out.push_str(&now(format, session)?);
                rest = after;
            }
            'a' => out.push('\x07'),
            'e' => out.push('\x1b'),
            'n' => out.push('\n'),
            'r' => out.push('\r'),
            '[' | ']' => {}
            '\\' | '"' => out.push(c),
            '$' if geteuid().is_root() => out.push('#'),
            '$' => out.push_str("\\$"),
            's' => out.push_str("koa"),
            'u' => push_literal(&mut out, &user()),
            'h' => push_literal(&mut out, host().split('.').next().unwrap_or_default()),
            'H' => push_literal(&mut out, &host()),
            'w' | 'W' => push_literal(&mut out, &directory(session, c == 'W')),
            'v' | 'V' | 'l' | 'j' | '!' | '#' => {
                return Err(format!("the prompt escape `\\{c}` is not supported"));
            }
            c => out.extend(['\\', c]),
        }
    }
    out.push_str(rest);
    Ok(out)
}

fn now(format: &str, session: &Session) -> Result<String, String> {
    if session.vars.get_scalar("TZ") != std::env::var("TZ").ok().as_deref() {
        return Err("a prompt date needs the time zone koa started with".to_string());
    }
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    let epoch = since.map_or(0, |since| since.as_secs() as i64);
    Ok(String::from_utf8_lossy(&format_time(format, epoch)).into_owned())
}

fn user() -> String {
    let user = User::from_uid(geteuid()).ok().flatten();
    user.map_or_else(|| "I have no name!".to_string(), |user| user.name)
}

fn host() -> String {
    std::fs::read_to_string("/proc/sys/kernel/hostname")
        .map_or_else(|_| "localhost".to_string(), |name| name.trim().to_string())
}

fn directory(session: &Session, last: bool) -> String {
    let cwd = session.cwd.to_string_lossy();
    let home = session.vars.get_scalar("HOME").filter(|h| h.len() > 1);
    let below = home
        .and_then(|home| cwd.strip_prefix(home))
        .filter(|below| below.is_empty() || below.starts_with('/'));
    if last {
        let name = cwd.rsplit('/').next().filter(|name| !name.is_empty());
        return match below {
            Some("") => "~".to_string(),
            _ => name.unwrap_or("/").to_string(),
        };
    }
    let (root, path) = below.map_or(("", &*cwd), |below| ("~", below));
    let keep = session.vars.get_scalar("PROMPT_DIRTRIM");
    let keep = keep.and_then(|n| n.parse::<usize>().ok()).unwrap_or(0);
    let cut = keep
        .checked_sub(1)
        .and_then(|before| path.rmatch_indices('/').nth(before))
        .map_or(0, |(at, _)| at);
    let first = root.len();
    if cut <= 3 + first {
        return format!("{root}{path}");
    }
    let slash = if root.is_empty() { "" } else { "/" };
    format!("{root}{slash}...{}", &path[cut..])
}

fn push_literal(out: &mut String, text: &str) {
    for c in text.chars() {
        if matches!(c, '\\' | '$' | '`') {
            out.push('\\');
        }
        out.push(c);
    }
}
