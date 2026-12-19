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
            b's' | b'b' | b'c' | b'q' => self.conv_text(&spec, c),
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
            _ => {
                let (decoded, saw_c) = decode_escapes(arg, true);
                self.stop |= saw_c;
                decoded
            }
        };
        if conv != b'c' {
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
mod tests {
    use super::*;

    fn run(fmt: &str, args: &[&str]) -> Printed {
        let owned: Vec<String> = args.iter().map(|s| (*s).to_string()).collect();
        format(fmt, &owned, Clock::default())
    }

    fn t(fmt: &str, args: &[&str], want: &str) {
        let r = run(fmt, args);
        assert!(
            r.errors.is_empty() && !r.stop,
            "fmt={fmt:?} args={args:?} errors={:?} stop={}",
            r.errors,
            r.stop
        );
        assert_eq!(
            String::from_utf8_lossy(&r.bytes),
            want,
            "fmt={fmt:?} args={args:?}"
        );
    }

    fn tb(fmt: &str, args: &[&str], want: &[u8]) {
        let r = run(fmt, args);
        assert!(
            r.errors.is_empty() && !r.stop,
            "fmt={fmt:?} args={args:?} errors={:?} stop={}",
            r.errors,
            r.stop
        );
        assert_eq!(r.bytes, want, "fmt={fmt:?} args={args:?}");
    }

    fn terr(fmt: &str, args: &[&str], want_err: &str, want: &str, want_stop: bool) {
        let r = run(fmt, args);
        assert_eq!(
            r.errors,
            vec![want_err.to_string()],
            "fmt={fmt:?} args={args:?}"
        );
        assert_eq!(r.stop, want_stop, "fmt={fmt:?} args={args:?}");
        assert_eq!(
            String::from_utf8_lossy(&r.bytes),
            want,
            "fmt={fmt:?} args={args:?}"
        );
    }

    #[test]
    fn reuse_at_least_once() {
        t("a", &["1", "2"], "a");
        t("%d", &["1", "2"], "12");
        t("%d-%s", &["1", "2", "3", "4"], "1-23-4");
        t("%s%s", &["a", "b", "c"], "abc");
        t("x%s", &["a"], "xa");
        t("%s!", &["a", "b", "c"], "a!b!c!");
        t("%s end", &["a", "b"], "a endb end");
        t("%s%s%s", &["a", "b", "c", "d"], "abcd");
        t("%%s", &["a", "b"], "%s");
        t("%%", &["a", "b"], "%");
    }

    #[test]
    fn reuse_missing_args() {
        t("%s", &[], "");
        t("%d", &[], "0");
        t("%s-%s", &["a", "b", "c"], "a-bc-");
        t("%s-%s", &["a", "b", "c", "d"], "a-bc-d");
        t("%3d%3d", &["1", "2"], "  1  2");
        terr(
            "%d %s",
            &["1", "a", "b"],
            "printf: b: invalid number",
            "1 a0 ",
            false,
        );
    }

    #[test]
    fn star_width_and_precision() {
        t("%*d", &["3", "42"], " 42");
        t("%-*d", &["3", "42"], "42 ");
        t("%.*f", &["2", "3.14159"], "3.14");
        t("%*.*f", &["8", "2", "3.14159"], "    3.14");
        t("%*d", &["-3", "42"], "42 ");
        t("%*d", &[], "0");
        t("%*d", &["0", "5"], "5");
        terr(
            "%*d",
            &["x", "42"],
            "printf: x: invalid number",
            "42",
            false,
        );
    }

    #[test]
    fn format_escapes_basic() {
        tb("a\\nb\\tc\\\\d\\\"e\\'f", &[], b"a\nb\tc\\d\"e'f");
        tb("\\a\\b\\e\\f\\r\\v", &[], b"\x07\x08\x1b\x0c\x0d\x0b");
        t("\\101\\1\\40", &[], "A\x01 ");
        tb("\\377", &[], &[0xFF]);
        tb("\\400", &[], &[0x00]);
        t("\\x41\\x4a", &[], "AJ");
        tb("\\x4", &[], &[0x04]);
        t("\\x4142", &[], "A42");
        tb("\\u0041\\u00e9", &[], b"A\xC3\xA9");
        tb("\\U0001F600", &[], b"\xF0\x9F\x98\x80");
        tb("\\u004", &[], &[0x04]);
        t("\\u004141", &[], "A41");
        t("\\U0000004141", &[], "A41");
        tb("\\ud800", &[], &[0xED, 0xA0, 0x80]);
        tb("\\U00110000", &[], b"\xF4\x90\x80\x80");
        tb("\\1000", &[], b"@0");
        tb("a\\0b", &[], b"a\x00b");
    }

    #[test]
    fn format_escapes_unknown_and_c() {
        t("x\\qy", &[], "x\\qy");
        t("a\\cb", &[], "a\\cb");
        t("a\\", &[], "a\\");
        t("a\\%sb", &["x"], "a\\xb");
        t("\\%d", &["5"], "\\5");
        t("\\x25s", &["a"], "%s");
    }

    #[test]
    fn int_char_codes() {
        t("%d", &["'A"], "65");
        t("%d", &["'AB"], "65");
        t("%d", &["'a"], "97");
        t("%d", &["'"], "0");
        t("%d", &["'é"], "233");
        t("%d", &["' "], "32");
        t("%.3d", &["'A"], "065");
        t("%x", &["'A"], "41");
        t("%f", &["'A"], "65.000000");
        t("%e", &["'A"], "6.500000e+01");
    }

    #[test]
    fn int_bases() {
        t("%d", &["0x1F"], "31");
        t("%d", &["0XA"], "10");
        t("%d", &["017"], "15");
        t("%d", &["-017"], "-15");
        t("%d", &["007"], "7");
        t("%d", &["00"], "0");
        t("%d", &["+5"], "5");
        t("%d", &[" 5"], "5");
        t("%d", &["0x8"], "8");
    }

    #[test]
    fn int_invalid() {
        terr("%d", &["x"], "printf: x: invalid number", "0", false);
        terr("%d", &["12x"], "printf: 12x: invalid number", "12", false);
        terr(
            "%d",
            &["08"],
            "printf: 08: invalid octal number",
            "0",
            false,
        );
        terr(
            "%d",
            &["09"],
            "printf: 09: invalid octal number",
            "0",
            false,
        );
        terr(
            "%d",
            &["018"],
            "printf: 018: invalid octal number",
            "1",
            false,
        );
        terr(
            "%d",
            &["08x"],
            "printf: 08x: invalid octal number",
            "0",
            false,
        );
        terr("%d", &["-08"], "printf: -08: invalid number", "0", false);
        terr("%d", &["0x"], "printf: 0x: invalid hex number", "0", false);
        terr(
            "%d",
            &["0x1Fz"],
            "printf: 0x1Fz: invalid hex number",
            "31",
            false,
        );
        terr(
            "%d",
            &["0b101"],
            "printf: 0b101: invalid number",
            "0",
            false,
        );
        terr("%d", &["1_0"], "printf: 1_0: invalid number", "1", false);
        terr("%d", &["5 "], "printf: 5 : invalid number", "5", false);
        terr("%d", &["5.9"], "printf: 5.9: invalid number", "5", false);
        terr("%d", &[""], "printf: : invalid number", "0", false);
        terr("%d", &["0 "], "printf: 0 : invalid number", "0", false);
        terr("%d", &["0.5"], "printf: 0.5: invalid number", "0", false);
        terr("%d", &["0o17"], "printf: 0o17: invalid number", "0", false);
    }

    #[test]
    fn int_overflow() {
        terr(
            "%d",
            &["99999999999999999999"],
            "printf: 99999999999999999999: Result too large",
            "9223372036854775807",
            false,
        );
        terr(
            "%d",
            &["-99999999999999999999"],
            "printf: -99999999999999999999: Result too large",
            "-9223372036854775808",
            false,
        );
        terr(
            "%u",
            &["99999999999999999999"],
            "printf: 99999999999999999999: Result too large",
            "18446744073709551615",
            false,
        );
        terr(
            "%u",
            &["-99999999999999999999"],
            "printf: -99999999999999999999: Result too large",
            "18446744073709551615",
            false,
        );
        t("%d", &["9223372036854775807"], "9223372036854775807");
        t("%d", &["-9223372036854775808"], "-9223372036854775808");
        t("%u", &["18446744073709551615"], "18446744073709551615");
    }

    #[test]
    fn int_unsigned_wrap() {
        t("%u", &["-1"], "18446744073709551615");
        t("%o", &["-1"], "1777777777777777777777");
        t("%x", &["-1"], "ffffffffffffffff");
    }

    #[test]
    fn int_conversions() {
        t("%i", &["42"], "42");
        t("%o", &["8"], "10");
        t("%x", &["255"], "ff");
        t("%X", &["255"], "FF");
        t("%#x", &["255"], "0xff");
        t("%#X", &["255"], "0XFF");
        t("%#o", &["8"], "010");
        t("%#d", &["8"], "8");
        t("%#o", &["0"], "0");
        t("%#x", &["0"], "0");
        t("%x", &["0"], "0");
        t("%o", &["0"], "0");
    }

    #[test]
    fn int_flags() {
        t("%+d", &["5"], "+5");
        t("%+d", &["-5"], "-5");
        t("% d", &["5"], " 5");
        t("% d", &["-5"], "-5");
        t("%+ d", &["5"], "+5");
        t("%+ d", &["-5"], "-5");
        t("%05d", &["42"], "00042");
        t("%05d", &["-42"], "-0042");
        t("%-5d|", &["42"], "42   |");
        t("%5d|", &["42"], "   42|");
        t("%5d|", &["-42"], "  -42|");
        t("%+u", &["5"], "5");
        t("%+o", &["5"], "5");
        t("%+x", &["5"], "5");
    }

    #[test]
    fn int_precision() {
        t("%.3d", &["42"], "042");
        t("%.3d", &["-42"], "-042");
        t("%.0d", &["0"], "");
        t("%.0d", &["5"], "5");
        t("%.0d", &["-5"], "-5");
        t("%5.2d|", &["42"], "   42|");
        t("%05.2d|", &["42"], "   42|");
        t("%.4x|", &["255"], "00ff|");
        t("%#.4o|", &["8"], "0010|");
        t("%.0o|", &["0"], "|");
    }

    #[test]
    fn int_length_modifiers() {
        t("%ld", &["42"], "42");
        t("%lld", &["42"], "42");
        t("%hd", &["42"], "42");
        t("%hhd", &["42"], "42");
        t("%zd", &["42"], "42");
        t("%jd", &["42"], "42");
        t("%td", &["42"], "42");
        t("%Lg", &["1.5"], "1.5");
        t("%lf", &["1.5"], "1.500000");
        t("%ls", &["ab"], "ab");
    }

    #[test]
    fn float_e() {
        t("%e", &["1234.5678"], "1.234568e+03");
        t("%E", &["1234.5678"], "1.234568E+03");
        t("%e", &["0"], "0.000000e+00");
        t("%e", &["-0.000123"], "-1.230000e-04");
        t("%.2e", &["1234.5678"], "1.23e+03");
        t("%.0e", &["1234.5678"], "1e+03");
        t("%12.2e|", &["1.5"], "    1.50e+00|");
        t("%.1e", &["0.05"], "5.0e-02");
        t("%e", &["1"], "1.000000e+00");
        t("%e", &["-inf"], "-inf");
    }

    #[test]
    fn float_f() {
        t("%f", &["1234.5678"], "1234.567800");
        t("%.2f", &["3.14159"], "3.14");
        t("%.0f", &["3.6"], "4");
        t("%.0f", &["2.5"], "2");
        t("%.1f", &["0.25"], "0.2");
        t("%8.2f|", &["3.14159"], "    3.14|");
        t("%-8.2f|", &["3.14159"], "3.14    |");
        t("%f", &["0"], "0.000000");
        t("%f", &["-0"], "-0.000000");
        t("%f", &["-0.0"], "-0.000000");
        t(
            "%f",
            &["12345678901234567890"],
            "12345678901234567168.000000",
        );
        t("%.30f", &["0.1"], "0.100000000000000005551115123126");
        t("%.-2f|", &["1.5"], "1.500000|");
    }

    #[test]
    fn float_inf_nan() {
        t("%f", &["inf"], "inf");
        t("%f", &["nan"], "nan");
        t("%F", &["inf"], "INF");
        t("%F", &["nan"], "NAN");
        t("%E", &["inf"], "INF");
        t("%E", &["nan"], "NAN");
        t("%g", &["inf"], "inf");
        t("%g", &["nan"], "nan");
        t("%G", &["inf"], "INF");
        t("%G", &["nan"], "NAN");
        t("%f", &["INF"], "inf");
        t("%f", &["Infinity"], "inf");
        t("%f", &["NAN"], "nan");
        t("%f", &["-nan"], "-nan");
    }

    #[test]
    fn float_g() {
        t("%g", &["1234.5678"], "1234.57");
        t("%g", &["0.0001"], "0.0001");
        t("%g", &["0.00001"], "1e-05");
        t("%g", &["1234567"], "1.23457e+06");
        t("%g", &["12345678"], "1.23457e+07");
        t("%g", &["1.500"], "1.5");
        t("%.3g", &["1234.5678"], "1.23e+03");
        t("%.0g", &["1.5"], "2");
        t("%.1g", &["1234.5"], "1e+03");
        t("%G", &["12345678"], "1.23457E+07");
        t("%g", &["-0.00001"], "-1e-05");
        t("%#g", &["1.0"], "1.00000");
        t("%#g", &["1.5"], "1.50000");
        t("%.1g", &["0"], "0");
        t("%g", &["100.0"], "100");
        t("%g", &["0.5"], "0.5");
        t("%.2g", &["0.0001"], "0.0001");
        t("%.2g", &["123.456"], "1.2e+02");
        t("%g", &["1.0e10"], "1e+10");
        t("%10.3g|", &["1.5"], "       1.5|");
    }

    #[test]
    fn float_parse_forms() {
        t("%f", &["0x1p3"], "8.000000");
        t("%f", &["0X1P3"], "8.000000");
        t("%f", &["0x10"], "16.000000");
        t("%f", &["1e2"], "100.000000");
        t("%f", &[".5"], "0.500000");
        t("%f", &["5."], "5.000000");
        t("%f", &["+.5"], "0.500000");
        t("%f", &["  5"], "5.000000");
        terr(
            "%f",
            &["5 "],
            "printf: 5 : invalid number",
            "5.000000",
            false,
        );
        terr(
            "%f",
            &["xyz"],
            "printf: xyz: invalid number",
            "0.000000",
            false,
        );
        terr(
            "%f",
            &["1e"],
            "printf: 1e: invalid number",
            "1.000000",
            false,
        );
        terr("%f", &[""], "printf: : invalid number", "0.000000", false);
        terr(
            "%f",
            &["0x"],
            "printf: 0x: invalid hex number",
            "0.000000",
            false,
        );
        terr(
            "%f",
            &["1e999999"],
            "printf: 1e999999: Result too large",
            "inf",
            false,
        );
        terr(
            "%f",
            &["1e-999999"],
            "printf: 1e-999999: Result too large",
            "0.000000",
            false,
        );
        t("%.*d|", &["-2", "42"], "42|");
    }

    #[test]
    fn string_conv() {
        t("%s", &["hello"], "hello");
        t("%.3s", &["abcdefg"], "abc");
        t("%.0s", &["abc"], "");
        t("%.*s", &["-1", "abc"], "abc");
        t("%.s|", &["abc"], "|");
        t("%10.3s|", &["abcdefg"], "       abc|");
        t("%-10.3s|", &["abcdefg"], "abc       |");
        t("%05s|", &["ab"], "   ab|");
        t("%5s|", &[], "     |");
        t("[%s]", &[""], "[]");
        t("%s", &[], "");
    }

    #[test]
    fn string_multibyte_is_bytes() {
        tb("%.3s", &["héllo"], b"h\xC3\xA9");
        tb("%5s|", &["é"], b"   \xC3\xA9|");
        t("%c", &["héllo"], "h");
        tb("%c", &["é"], &[0xC3]);
    }

    #[test]
    fn char_conv() {
        t("%c", &["ab"], "a");
        t("%c", &["65"], "6");
        tb("%c", &[], &[0x00]);
        tb("%c", &[""], &[0x00]);
        t("%5c|", &["ab"], "    a|");
        t("%5.1c|", &["ab"], "    a|");
    }

    #[test]
    fn b_conv() {
        t("%b", &["a\\nb"], "a\nb");
        t("%b", &["a\\\\nb"], "a\\nb");
        t("%b", &["\\066"], "6");
        t("%b", &["\\0101"], "A");
        t("%b", &["\\101"], "A");
        t("%b", &["\\x41"], "A");
        tb("%b", &["\\x4"], &[0x04]);
        t("%b", &["\\u0041"], "A");
        t("%b", &["a\\qb"], "a\\qb");
        tb("%b", &["a\\eb"], b"a\x1bb");
        tb("%b", &["\\400"], &[0x00]);
        t("%b", &["\\1000"], "@0");
        tb("%b", &["\\08"], &[0x00, b'8']);
        tb("%b", &["\\7777"], &[0xFF, b'7']);
        tb("%b", &["\\00101"], &[0x08, b'1']);
        tb("%b", &["a\\'b"], b"a\\'b");
        tb("%b", &["a\\\"b"], b"a\\\"b");
        t("%.2b|", &["abcdef"], "ab|");
        t("%6b|", &["ab"], "    ab|");
        t("%b", &[], "");
    }

    #[test]
    fn b_conv_stop() {
        let r = run("%b", &["x\\cy"]);
        assert_eq!(String::from_utf8_lossy(&r.bytes), "x");
        assert!(r.stop);
        assert!(r.errors.is_empty());
        let r = run("%b", &["x\\cy", "%s", "Z"]);
        assert_eq!(String::from_utf8_lossy(&r.bytes), "x");
        assert!(r.stop);
        let r = run("%b\\cX%s", &["a", "b"]);
        assert_eq!(String::from_utf8_lossy(&r.bytes), "a\\cXb");
        assert!(!r.stop);
        let r = run("%10.2b|", &["x\\cy"]);
        assert_eq!(String::from_utf8_lossy(&r.bytes), "         x");
        assert!(r.stop);
    }

    #[test]
    fn q_simple_strings() {
        t("%q", &["hello"], "hello");
        t("%q", &["a+b"], "a+b");
        t("%q", &["a-b"], "a-b");
        t("%q", &["a.b"], "a.b");
        t("%q", &["a/b"], "a/b");
        t("%q", &["a:b"], "a:b");
        t("%q", &["a=b"], "a=b");
        t("%q", &["a@b"], "a@b");
        t("%q", &["a#b"], "a#b");
        t("%q", &["a%b"], "a%b");
        t("%q", &["a~b"], "a~b");
        t("%q", &["a_b"], "a_b");
        t("%q", &["--"], "--");
        t("%q", &["héllo"], "héllo");
        t("%q", &["中"], "中");
    }

    #[test]
    fn q_backslash_form() {
        t("%q", &["hello world"], "hello\\ world");
        t("%q", &["a b"], "a\\ b");
        t("%q", &["a'b"], "a\\'b");
        t("%q", &["a\"b"], "a\\\"b");
        t("%q", &["$HOME"], "\\$HOME");
        t("%q", &["a\\b"], "a\\\\b");
        t("%q", &["a;b"], "a\\;b");
        t("%q", &["a*b"], "a\\*b");
        t("%q", &["a,b"], "a\\,b");
        t("%q", &["a{b}"], "a\\{b\\}");
        t("%q", &["a(b)"], "a\\(b\\)");
        t("%q", &["a`b"], "a\\`b");
        t("%q", &["a<b"], "a\\<b");
        t("%q", &["a|b"], "a\\|b");
        t("%q", &["a&b"], "a\\&b");
        t("%q", &["a}b"], "a\\}b");
        t("%q", &["a[b]"], "a\\[b\\]");
        t("%q", &["a?b"], "a\\?b");
        t("%q", &["a!b"], "a\\!b");
        t("%q", &["a^b"], "a\\^b");
        t("%q", &["a>b"], "a\\>b");
    }

    #[test]
    fn q_dollar_form() {
        t("%q", &["a\nb"], "$'a\\nb'");
        t("%q", &["a\tb"], "$'a\\tb'");
        t("%q", &["a\rb"], "$'a\\rb'");
        t("%q", &["a\u{7}b"], "$'a\\ab'");
        t("%q", &["a\u{8}b"], "$'a\\bb'");
        t("%q", &["a\u{b}b"], "$'a\\vb'");
        t("%q", &["a\u{c}b"], "$'a\\fb'");
        t("%q", &["a\u{1b}b"], "$'a\\Eb'");
        t("%q", &["a\u{1}b"], "$'a\\001b'");
        t("%q", &["\u{7f}"], "$'\\177'");
        t("%q", &["\u{85}"], "$'\\302\\205'");
        t("%q", &["a\nb'c"], "$'a\\nb\\'c'");
        t("%q", &["a\nb\\c"], "$'a\\nb\\\\c'");
        t("%q", &["a\nb`c"], "$'a\\nb`c'");
        t("%q", &["a\nb$c"], "$'a\\nb$c'");
        t("%q", &["a\nb\"c"], "$'a\\nb\"c'");
        t("%q", &[""], "''");
        t("%q", &[], "''");
    }

    #[test]
    fn q_width_precision() {
        t("%10q|", &["ab"], "        ab|");
        t("%10q|", &["a b"], "      a\\ b|");
        t("%-10q|", &["a b"], "a\\ b      |");
        t("%.2q|", &["abcdef"], "ab|");
    }

    #[test]
    fn format_errors() {
        let r = run("%", &[]);
        assert_eq!(r.bytes, Vec::<u8>::new());
        assert_eq!(
            r.errors,
            vec!["printf: `%': missing format character".to_string()]
        );
        assert!(r.stop);
        let r = run("%z", &["5"]);
        assert_eq!(
            r.errors,
            vec!["printf: `%z': missing format character".to_string()]
        );
        assert!(r.stop);
        let r = run("%5", &[]);
        assert_eq!(
            r.errors,
            vec!["printf: `%5': missing format character".to_string()]
        );
        assert!(r.stop);
        let r = run("%-5", &[]);
        assert_eq!(
            r.errors,
            vec!["printf: `%-5': missing format character".to_string()]
        );
        assert!(r.stop);
        terr(
            "x%zy%s",
            &["a", "b"],
            "printf: `y': invalid format character",
            "x",
            true,
        );
        terr(
            "a%",
            &["b"],
            "printf: `%': missing format character",
            "a",
            true,
        );
    }

    #[test]
    fn decode_escapes_format_mode() {
        assert_eq!(decode_escapes("a\\nb", false), (b"a\nb".to_vec(), false));
        assert_eq!(decode_escapes("\\101", false), (b"A".to_vec(), false));
        assert_eq!(decode_escapes("\\0101", false), (vec![8, b'1'], false));
        assert_eq!(
            decode_escapes("\\377\\400", false),
            (vec![0xFF, 0x00], false)
        );
        assert_eq!(
            decode_escapes("\\x41\\x4", false),
            (vec![0x41, 0x04], false)
        );
        assert_eq!(decode_escapes("\\x", false), (b"\\x".to_vec(), false));
        assert_eq!(
            decode_escapes("\\u00e9", false),
            (b"\xC3\xA9".to_vec(), false)
        );
        assert_eq!(
            decode_escapes("\\U0001F600", false),
            (b"\xF0\x9F\x98\x80".to_vec(), false)
        );
        assert_eq!(
            decode_escapes("\\ud800", false),
            (vec![0xED, 0xA0, 0x80], false)
        );
        assert_eq!(decode_escapes("\\q", false), (b"\\q".to_vec(), false));
        assert_eq!(decode_escapes("\\\"", false), (b"\"".to_vec(), false));
        assert_eq!(decode_escapes("\\'", false), (b"'".to_vec(), false));
        assert_eq!(
            decode_escapes("trailing\\", false),
            (b"trailing\\".to_vec(), false)
        );
        assert_eq!(decode_escapes("", false), (Vec::new(), false));
    }

    #[test]
    fn decode_escapes_b_mode() {
        assert_eq!(decode_escapes("a\\nb", true), (b"a\nb".to_vec(), false));
        assert_eq!(decode_escapes("\\066", true), (b"6".to_vec(), false));
        assert_eq!(decode_escapes("\\0101", true), (b"A".to_vec(), false));
        assert_eq!(decode_escapes("\\101", true), (b"A".to_vec(), false));
        assert_eq!(decode_escapes("\\400", true), (vec![0x00], false));
        assert_eq!(decode_escapes("\\08", true), (vec![0x00, b'8'], false));
        assert_eq!(decode_escapes("x\\cy", true), (b"x".to_vec(), true));
        assert_eq!(decode_escapes("\\c", true), (Vec::new(), true));
        assert_eq!(decode_escapes("x\\cy", false), (b"x\\cy".to_vec(), false));
        assert_eq!(decode_escapes("\\\"", true), (b"\\\"".to_vec(), false));
        assert_eq!(decode_escapes("\\x41", true), (b"A".to_vec(), false));
        assert_eq!(decode_escapes("\\u0041", true), (b"A".to_vec(), false));
        assert_eq!(
            decode_escapes("\\U0001F600", true),
            (b"\xF0\x9F\x98\x80".to_vec(), false)
        );
        assert_eq!(decode_escapes("plain", true), (b"plain".to_vec(), false));
    }

    #[test]
    fn widths_precisions_and_totals_over_the_output_cap_are_refused() {
        let over = format!("printf: output over the limit of {OUTPUT_CAP} bytes");
        for (fmt, args) in [
            ("%.*f", vec!["99999999999", "1"]),
            ("%.*d", vec!["99999999999", "1"]),
            ("%*s", vec!["99999999999", "a"]),
            ("%99999999999s", vec!["a"]),
            ("%33554432s%33554432s%1s", vec!["a", "b", "c"]),
        ] {
            let printed = run(fmt, &args);
            assert_eq!(printed.errors, std::slice::from_ref(&over), "{fmt}");
            assert!(printed.stop && printed.bytes.len() <= OUTPUT_CAP, "{fmt}");
        }
        assert_eq!(
            run("%33554432s%33554432s", &["a", "b"]).bytes.len(),
            OUTPUT_CAP
        );
    }

    #[test]
    fn precision_beyond_the_formatter_limit_pads_the_exact_expansion_with_zeros() {
        let long = |fmt: &str, arg: &str| String::from_utf8(run(fmt, &[arg]).bytes).unwrap();
        let wide = long("%.70000f", "1");
        assert_eq!(wide.len(), 70_002);
        assert!(wide.starts_with("1.0") && wide.ends_with('0'));
        let tenth = long("%.70000f", "0.1");
        assert!(tenth.starts_with("0.1000000000000000055511151231257827"));
        assert_eq!(tenth.len(), 70_002);
        assert_eq!(
            long("%.70000f", "0.1"),
            format!("{}{}", &tenth[..1102], "0".repeat(70_000 - 1100))
        );
        let sci = long("%.70000e", "1");
        assert_eq!(sci.len(), 70_006);
        assert!(sci.ends_with("0e+00"));
        assert_eq!(long("%.70000g", "1"), "1");
        assert_eq!(long("%#.70000g", "1").len(), 70_001);
    }
}
