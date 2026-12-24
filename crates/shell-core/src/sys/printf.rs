use std::fmt::Write as _;

use crate::state::vars::epoch_now;
use crate::sys::fs_util::format_time;

#[derive(Default, Clone, Copy)]
pub struct Clock<'a> {
    pub shell_start: i64,
    pub zone: Option<&'a str>,
}

pub struct Printed {
    pub bytes: Vec<u8>,
    pub errors: Vec<String>,
    pub unsupported: Vec<String>,
    pub warnings: Vec<String>,
    pub stop: bool,
}

const INV: &str = "invalid number";
const INV_OCT: &str = "invalid octal number";
const INV_HEX: &str = "invalid hex number";
const TOO_LARGE: &str = "Result too large";
const OUTPUT_CAP: usize = 1 << 26;
const FIELD_MAX: usize = OUTPUT_CAP + 1;
const EXACT_DIGITS: usize = 1100;
const QUOTE_ESCAPES: [(char, &str); 10] = [
    ('\n', "\\n"),
    ('\r', "\\r"),
    ('\t', "\\t"),
    ('\u{7}', "\\a"),
    ('\u{8}', "\\b"),
    ('\u{b}', "\\v"),
    ('\u{c}', "\\f"),
    ('\u{1b}', "\\E"),
    ('\'', "\\'"),
    ('\\', "\\\\"),
];

#[derive(Default, Clone, Copy)]
struct Spec {
    left: bool,
    plus: bool,
    space: bool,
    alt: bool,
    zero: bool,
    width: Option<usize>,
    prec: Option<usize>,
}

#[derive(Default)]
struct Scanner<'a> {
    clock: Clock<'a>,
    out: Vec<u8>,
    errors: Vec<String>,
    unsupported: Vec<String>,
    warnings: Vec<String>,
    args: &'a [String],
    cursor: usize,
    stop: bool,
}

pub fn format(fmt: &str, args: &[String], clock: Clock<'_>) -> Printed {
    let mut sc = Scanner {
        clock,
        args,
        ..Default::default()
    };
    loop {
        let before = sc.cursor;
        sc.pass(fmt);
        if sc.out.len() > OUTPUT_CAP {
            sc.too_long();
        }
        if sc.stop || sc.cursor == before || sc.cursor >= args.len() {
            break;
        }
    }
    Printed {
        bytes: sc.out,
        errors: sc.errors,
        unsupported: sc.unsupported,
        warnings: sc.warnings,
        stop: sc.stop,
    }
}

pub fn decode_escapes(s: &str, for_b: bool) -> (Vec<u8>, bool) {
    let b = s.as_bytes();
    let (mut out, mut i) = (Vec::new(), 0);
    while i < b.len() {
        if b[i] != b'\\' {
            out.push(b[i]);
            i += 1;
        } else if for_b && b.get(i + 1) == Some(&b'c') {
            return (out, true);
        } else {
            i = decode_at(b, i, for_b, &mut out);
        }
    }
    (out, false)
}

fn digits(b: &[u8], from: usize, max: usize, radix: u32) -> (u32, usize) {
    let mut val = 0;
    let mut j = from;
    while j < b.len()
        && j - from < max
        && let Some(d) = char::from(b[j]).to_digit(radix)
    {
        val = val * radix + d;
        j += 1;
    }
    (val, j)
}

fn push_utf8(out: &mut Vec<u8>, c: u32) {
    let n = 1 + usize::from(c >= 0x80) + usize::from(c >= 0x800) + usize::from(c >= 0x10000);
    if n == 1 {
        out.push(c as u8);
        return;
    }
    out.push([0xC0u8, 0xE0, 0xF0][n - 2] | (c >> (6 * (n - 1))) as u8);
    out.extend(
        (0..n - 1)
            .rev()
            .map(|k| 0x80 | ((c >> (6 * k)) & 0x3F) as u8),
    );
}

fn decode_at(b: &[u8], i: usize, for_b: bool, out: &mut Vec<u8>) -> usize {
    let Some(&c) = b.get(i + 1) else {
        out.push(b'\\');
        return i + 1;
    };
    let byte = match c {
        b'0'..=b'7' => {
            let lead = usize::from(for_b && c == b'0');
            let (val, j) = digits(b, i + 1 + lead, 3, 8);
            out.push(val as u8);
            return j;
        }
        b'x' | b'u' | b'U' => {
            let max = match c {
                b'x' => 2,
                b'u' => 4,
                _ => 8,
            };
            let (val, j) = digits(b, i + 2, max, 16);
            match (j == i + 2, c) {
                (true, _) => out.extend_from_slice(&[b'\\', c]),
                (false, b'x') => out.push(val as u8),
                _ => push_utf8(out, val),
            }
            return j;
        }
        b'a' => 7,
        b'b' => 8,
        b'e' => 27,
        b'f' => 12,
        b'n' => 10,
        b'r' => 13,
        b't' => 9,
        b'v' => 11,
        b'\\' => b'\\',
        b'"' | b'\'' if !for_b => c,
        _ => {
            out.push(b'\\');
            return i + 1;
        }
    };
    out.push(byte);
    i + 2
}

fn leading(s: &str) -> (bool, &str) {
    let s = s.trim_start_matches([' ', '\t', '\n', '\x0B', '\x0C', '\r']);
    match s.strip_prefix(['-', '+']) {
        Some(rest) => (s.starts_with('-'), rest),
        None => (false, s),
    }
}

fn char_code(raw: &str) -> Option<u32> {
    raw.strip_prefix(['\'', '"'])
        .map(|rest| rest.chars().next().map_or(0, u32::from))
}

fn parse_int(raw: &str) -> (i128, Option<&'static str>) {
    if let Some(code) = char_code(raw) {
        return (code.into(), None);
    }
    let (neg, rest) = leading(raw);
    let (radix, body) = match rest.as_bytes() {
        [b'0', x, ..] if x | 0x20 == b'x' => (16, &rest[2..]),
        [b'0', ..] => (8, &rest[1..]),
        _ => (10, rest),
    };
    let end = body
        .find(|c: char| !c.is_digit(radix))
        .unwrap_or(body.len());
    let val = body[..end].chars().fold(0u128, |v, c| {
        let d = c.to_digit(radix).unwrap_or(0);
        v.saturating_mul(radix.into()).saturating_add(d.into())
    });
    let err = (end != body.len() || (end == 0 && radix != 8)).then(|| match radix {
        16 => INV_HEX,
        8 if !neg
            && raw.starts_with('0')
            && matches!(body.as_bytes().get(end), Some(b'8' | b'9')) =>
        {
            INV_OCT
        }
        _ => INV,
    });
    let mag = i128::try_from(val).unwrap_or(i128::MAX);
    (if neg { -mag } else { mag }, err)
}

fn parse_float(raw: &str) -> (f64, Option<&'static str>) {
    if let Some(code) = char_code(raw) {
        return (code.into(), None);
    }
    let (neg, rest) = leading(raw);
    let lower = rest.to_ascii_lowercase();
    let sign = |v: f64| if neg { -v } else { v };
    let special = [
        ("infinity", f64::INFINITY),
        ("inf", f64::INFINITY),
        ("nan", f64::NAN),
    ];
    if let Some((word, v)) = special.into_iter().find(|(w, _)| lower.starts_with(w)) {
        return (sign(v), (lower.len() > word.len()).then_some(INV));
    }
    let b = lower.as_bytes();
    let hex = lower.starts_with("0x");
    let start = 2 * usize::from(hex);
    let mut j = start;
    let mut dot = false;
    while j < b.len()
        && (b[j].is_ascii_digit() || hex && b[j].is_ascii_hexdigit() || b[j] == b'.' && !dot)
    {
        dot |= b[j] == b'.';
        j += 1;
    }
    let mantissa = &lower[start..j];
    if !mantissa.bytes().any(|c| c != b'.') {
        return (0.0, Some(if hex { INV_HEX } else { INV }));
    }
    let mant_end = j;
    let mut exp = 0;
    if b.get(j) == Some(&if hex { b'p' } else { b'e' }) {
        let mut k = j + 1;
        let eneg = b.get(k) == Some(&b'-');
        k += usize::from(eneg || b.get(k) == Some(&b'+'));
        let len = b[k..].iter().take_while(|c| c.is_ascii_digit()).count();
        if hex || len > 0 {
            j = k + len;
        }
        if hex && len > 0 {
            let ev = lower[k..k + len].parse::<i32>().unwrap_or(i32::MAX);
            exp = if eneg { -ev } else { ev };
        }
    }
    let base = if hex {
        let (int, frac) = mantissa.split_once('.').unwrap_or((mantissa, ""));
        let digit = |c: char| f64::from(c.to_digit(16).unwrap_or(0));
        let whole = int.chars().fold(0.0, |m, c| m * 16.0 + digit(c));
        let fraction = frac
            .chars()
            .zip(1..)
            .map(|(c, k)| digit(c) * 16f64.powi(-k));
        (whole + fraction.sum::<f64>()) * 2f64.powi(exp)
    } else {
        match lower[..j].parse::<f64>() {
            Ok(v) => v,
            Err(_) => return (0.0, Some(INV)),
        }
    };
    let val = sign(base);
    let nonzero = lower[start..mant_end]
        .bytes()
        .any(|c| c.is_ascii_hexdigit() && c != b'0');
    let err = if nonzero && (val.is_infinite() || val == 0.0) {
        Some(TOO_LARGE)
    } else {
        (j != b.len()).then_some(INV)
    };
    (val, err)
}

fn quote(s: &str) -> String {
    if s.is_empty() {
        return "''".to_string();
    }
    let mut out = String::new();
    if s.chars().any(char::is_control) {
        out.push_str("$'");
        for c in s.chars() {
            if let Some((_, escaped)) = QUOTE_ESCAPES.iter().find(|(k, _)| *k == c) {
                out.push_str(escaped);
            } else if c.is_control() {
                for byte in c.to_string().bytes() {
                    let _ = write!(out, "\\{byte:03o}");
                }
            } else {
                out.push(c);
            }
        }
        out.push('\'');
    } else {
        for c in s.chars() {
            if c.is_ascii() && !c.is_ascii_alphanumeric() && !"#%+-./:=@_~".contains(c) {
                out.push('\\');
            }
            out.push(c);
        }
    }
    out
}

fn sign(negative: bool, spec: &Spec) -> &'static str {
    match (negative, spec.plus, spec.space) {
        (true, ..) => "-",
        (_, true, _) => "+",
        (_, _, true) => " ",
        _ => "",
    }
}

fn zeros_after(mut text: String, shown: usize, wanted: usize) -> String {
    text.extend(std::iter::repeat_n('0', wanted - shown));
    text
}

fn fixed(value: f64, frac: usize) -> String {
    let shown = frac.min(EXACT_DIGITS);
    zeros_after(format!("{value:.shown$}"), shown, frac)
}

fn sci(value: f64, frac: usize) -> (String, i32) {
    let shown = frac.min(EXACT_DIGITS);
    let s = format!("{value:.shown$e}");
    let (mant, exp) = s.split_once('e').unwrap_or((&s, "0"));
    (
        zeros_after(mant.to_string(), shown, frac),
        exp.parse().unwrap_or(0),
    )
}

fn exp_text(exp: i32) -> String {
    format!("e{}{:02}", if exp < 0 { '-' } else { '+' }, exp.abs())
}

fn g_form(value: f64, prec: usize, alt: bool) -> String {
    let p = prec.max(1);
    let (mant, exp) = sci(value, p - 1);
    let (text, suffix) = if exp < -4 || exp >= p as i32 {
        (mant, exp_text(exp))
    } else {
        let frac = (p as i32 - 1 - exp).max(0) as usize;
        (fixed(value, frac), String::new())
    };
    let trimmed = if alt || !text.contains('.') {
        text.as_str()
    } else {
        text.trim_end_matches('0').trim_end_matches('.')
    };
    format!("{trimmed}{suffix}")
}

fn number(b: &[u8], i: &mut usize) -> Option<usize> {
    let len = b[*i..].iter().take_while(|c| c.is_ascii_digit()).count();
    let value = b[*i..*i + len].iter().fold(0usize, |v, c| {
        (v.saturating_mul(10) + usize::from(c - b'0')).min(FIELD_MAX)
    });
    *i += len;
    (len > 0).then_some(value)
}

impl<'a> Scanner<'a> {
    fn next_arg(&mut self) -> Option<&'a str> {
        let arg = self.args.get(self.cursor)?;
        self.cursor += 1;
        Some(arg.as_str())
    }

    fn num_error(&mut self, raw: &str, kind: &str) {
        self.errors.push(format!("printf: {raw}: {kind}"));
    }

    fn num_arg<T: Default>(
        &mut self,
        parse: fn(&str) -> (T, Option<&'static str>),
    ) -> (T, &'a str) {
        let Some(raw) = self.next_arg() else {
            return (T::default(), "");
        };
        let (v, err) = parse(raw);
        if let Some(kind) = err {
            self.num_error(raw, kind);
        }
        (v, raw)
    }

    fn int_of(&mut self, raw: &str, v: i128) -> i64 {
        i64::try_from(v).unwrap_or_else(|_| {
            self.num_error(raw, TOO_LARGE);
            if v < 0 { i64::MIN } else { i64::MAX }
        })
    }

    fn star_arg(&mut self) -> i64 {
        let (v, raw) = self.num_arg(parse_int);
        self.int_of(raw, v)
    }

    fn pass(&mut self, fmt: &str) {
        let b = fmt.as_bytes();
        let mut i = 0;
        while i < b.len() && !self.stop {
            match b[i] {
                b'\\' => i = decode_at(b, i, false, &mut self.out),
                b'%' => i = self.conversion(fmt, i),
                c => {
                    self.out.push(c);
                    i += 1;
                }
            }
        }
    }

    fn conversion(&mut self, fmt: &str, start: usize) -> usize {
        let b = fmt.as_bytes();
        let mut i = start + 1;
        let mut spec = Spec::default();
        while let Some(&flag) = b.get(i) {
            match flag {
                b'-' => spec.left = true,
                b'+' => spec.plus = true,
                b' ' => spec.space = true,
                b'#' => spec.alt = true,
                b'0' => spec.zero = true,
                _ => break,
            }
            i += 1;
        }
        if b.get(i) == Some(&b'*') {
            i += 1;
            let v = self.star_arg();
            spec.left |= v < 0;
            spec.width = Some(v.unsigned_abs().min(FIELD_MAX as u64) as usize);
        } else {
            spec.width = number(b, &mut i);
        }
        if b.get(i) == Some(&b'.') {
            i += 1;
            if b.get(i) == Some(&b'*') {
                i += 1;
                spec.prec = Some(self.star_arg())
                    .filter(|v| *v > 0)
                    .map(|v| v.min(FIELD_MAX as i64) as usize);
            } else {
                let pneg = b.get(i) == Some(&b'-');
                i += usize::from(pneg || b.get(i) == Some(&b'+'));
                let p = number(b, &mut i).unwrap_or(0);
                spec.prec = (!pneg).then_some(p);
            }
        }
        while i < b.len() && b"hlLzjt".contains(&b[i]) {
            i += 1;
        }
        let Some(&c) = b.get(i) else {
            self.fail(format!(
                "printf: `{}': missing format character",
                &fmt[start..i]
            ));
            return i;
        };
        match c {
            b'%' if i == start + 1 => self.out.push(b'%'),
            b's' | b'b' | b'c' | b'q' | b'Q' => self.conv_text(&spec, c),
            b'd' | b'i' | b'o' | b'u' | b'x' | b'X' => self.conv_int(&spec, c),
            b'e' | b'E' | b'f' | b'F' | b'g' | b'G' => self.conv_float(&spec, c),
            b'(' => return self.time_conversion(&spec, fmt, start, i),
            _ => {
                self.fail(format!("printf: `{}': invalid format character", c as char));
            }
        }
        i + 1
    }

    fn fail(&mut self, message: String) {
        self.errors.push(message);
        self.stop = true;
    }

    fn emit(&mut self, spec: &Spec, head: &str, body: &[u8], zero: bool) {
        let fill = spec
            .width
            .unwrap_or(0)
            .saturating_sub(head.len() + body.len());
        if self
            .out
            .len()
            .saturating_add(fill + head.len() + body.len())
            > OUTPUT_CAP
        {
            self.too_long();
            return;
        }
        let (lead, mid, trail) = match (zero, spec.left) {
            (true, _) => (0, fill, 0),
            (false, true) => (0, 0, fill),
            (false, false) => (fill, 0, 0),
        };
        let out = &mut self.out;
        out.resize(out.len() + lead, b' ');
        out.extend_from_slice(head.as_bytes());
        out.resize(out.len() + mid, b'0');
        out.extend_from_slice(body);
        out.resize(out.len() + trail, b' ');
    }

    fn too_long(&mut self) {
        self.fail(format!(
            "printf: output over the limit of {OUTPUT_CAP} bytes"
        ));
    }

    fn time_conversion(&mut self, spec: &Spec, fmt: &str, start: usize, open: usize) -> usize {
        let mut depth = 0usize;
        let close = fmt.as_bytes()[open..].iter().position(|&c| {
            depth = match c {
                b'(' => depth + 1,
                b')' => depth - 1,
                _ => depth,
            };
            depth == 0
        });
        let after = close.map(|at| open + at + 1);
        if let Some(at) = after.filter(|&at| fmt.as_bytes().get(at) == Some(&b'T')) {
            let inner = &fmt[open + 1..at - 1];
            self.conv_time(spec, if inner.is_empty() { "%X" } else { inner });
            return at + 1;
        }
        let shown = after
            .and_then(|at| fmt.get(at..)?.chars().next())
            .unwrap_or('\0');
        self.warnings.push(format!(
            "printf: warning: `{shown}': invalid time format specification"
        ));
        self.out.push(b'%');
        start + 1
    }

    fn conv_time(&mut self, spec: &Spec, format: &str) {
        let process_zone = std::env::var("TZ").ok();
        if self.clock.zone != process_zone.as_deref() {
            let shown = self.clock.zone.unwrap_or("(unset)");
            self.unsupported.push(format!(
                "printf: %(...)T: TZ={shown} differs from the time zone koa started with"
            ));
            self.stop = true;
            return;
        }
        let at = match self.args.get(self.cursor) {
            None => -1,
            Some(_) => {
                let (value, raw) = self.num_arg(parse_int);
                self.int_of(raw, value)
            }
        };
        let epoch = match at {
            -1 => epoch_now(),
            -2 => self.clock.shell_start,
            at => at,
        };
        let mut bytes = format_time(format, epoch);
        bytes.truncate(spec.prec.unwrap_or(usize::MAX));
        self.emit(spec, "", &bytes, false);
    }

    fn conv_text(&mut self, spec: &Spec, conv: u8) {
        let arg = self.next_arg().unwrap_or("");
        let mut bytes = match conv {
            b's' => arg.as_bytes().to_vec(),
            b'c' => vec![arg.as_bytes().first().copied().unwrap_or(0)],
            b'q' => quote(arg).into_bytes(),
            b'Q' => {
                let end = spec.prec.unwrap_or(usize::MAX).min(arg.len());
                quote(&arg[..arg.floor_char_boundary(end)]).into_bytes()
            }
            _ => {
                let (decoded, saw_c) = decode_escapes(arg, true);
                self.stop |= saw_c;
                decoded
            }
        };
        if !matches!(conv, b'c' | b'Q') {
            bytes.truncate(spec.prec.unwrap_or(usize::MAX));
        }
        self.emit(spec, "", &bytes, false);
    }

    fn conv_int(&mut self, spec: &Spec, conv: u8) {
        let (value, raw) = self.num_arg(parse_int);
        let signed = matches!(conv, b'd' | b'i');
        let mut head = String::new();
        let mut digits = if signed {
            let v = self.int_of(raw, value);
            head.push_str(sign(v < 0, spec));
            v.unsigned_abs().to_string()
        } else {
            let v = if value.unsigned_abs() > u128::from(u64::MAX) {
                self.num_error(raw, TOO_LARGE);
                u64::MAX
            } else {
                value as u64
            };
            match conv {
                b'o' => format!("{v:o}"),
                b'x' => format!("{v:x}"),
                b'X' => format!("{v:X}"),
                _ => v.to_string(),
            }
        };
        if let Some(p) = spec.prec {
            if value == 0 && p == 0 {
                digits.clear();
            } else if digits.len() < p {
                digits.insert_str(0, &"0".repeat(p - digits.len()));
            }
        }
        if spec.alt && !digits.is_empty() && value != 0 {
            head.push_str(match conv {
                b'x' => "0x",
                b'X' => "0X",
                _ => "",
            });
        }
        if spec.alt && conv == b'o' && !digits.starts_with('0') {
            head.push('0');
        }
        let zero = spec.zero && !spec.left && spec.prec.is_none();
        self.emit(spec, &head, digits.as_bytes(), zero);
    }

    fn conv_float(&mut self, spec: &Spec, conv: u8) {
        let (value, _) = self.num_arg(parse_float);
        let (abs, prec) = (value.abs(), spec.prec.unwrap_or(6));
        let mut body = match conv.to_ascii_lowercase() {
            _ if value.is_nan() => "nan".to_string(),
            _ if value.is_infinite() => "inf".to_string(),
            b'e' => {
                let (mant, exp) = sci(abs, prec);
                mant + &exp_text(exp)
            }
            b'f' => fixed(abs, prec),
            _ => g_form(abs, prec, spec.alt),
        };
        if conv.is_ascii_uppercase() {
            body.make_ascii_uppercase();
        }
        let head = sign(value.is_sign_negative(), spec);
        let zero = spec.zero && !spec.left && value.is_finite();
        self.emit(spec, head, body.as_bytes(), zero);
    }
}
#[cfg(test)]
#[path = "../../tests/unit/sys/printf.rs"]
mod tests;
