pub struct Printed {
    pub bytes: Vec<u8>,
    pub errors: Vec<String>,
    pub stop: bool,
}

const INV: &str = "invalid number";
const INV_OCT: &str = "invalid octal number";
const INV_HEX: &str = "invalid hex number";
const TOO_LARGE: &str = "Result too large";

const WIDTH_CAP: usize = 1 << 30;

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
    out: Vec<u8>,
    errors: Vec<String>,
    args: &'a [String],
    cursor: usize,
    stop: bool,
}

pub fn format(fmt: &str, args: &[String]) -> Printed {
    let mut sc = Scanner {
        args,
        ..Default::default()
    };
    loop {
        let before = sc.cursor;
        sc.pass(fmt);
        if sc.stop || sc.cursor == before || sc.cursor >= args.len() {
            break;
        }
    }
    Printed {
        bytes: sc.out,
        errors: sc.errors,
        stop: sc.stop,
    }
}

pub fn decode_escapes(s: &str, for_b: bool) -> (Vec<u8>, bool) {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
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

fn decode_at(b: &[u8], i: usize, for_b: bool, out: &mut Vec<u8>) -> usize {
    let Some(&c) = b.get(i + 1) else {
        out.push(b'\\');
        return i + 1;
    };
    match c {
        b'0'..=b'7' => return decode_octal(b, i, for_b, out),
        b'x' | b'u' | b'U' => return decode_hex_esc(b, i, out),
        b'a' => out.push(7),
        b'b' => out.push(8),
        b'e' => out.push(27),
        b'f' => out.push(12),
        b'n' => out.push(10),
        b'r' => out.push(13),
        b't' => out.push(9),
        b'v' => out.push(11),
        b'\\' => out.push(b'\\'),
        b'"' | b'\'' if !for_b => out.push(c),
        _ => {
            out.push(b'\\');
            return i + 1;
        }
    }
    i + 2
}

fn decode_octal(b: &[u8], i: usize, for_b: bool, out: &mut Vec<u8>) -> usize {
    let mut j = i + 1;
    let lead = for_b && b[j] == b'0';
    j += usize::from(lead);
    let mut val: u32 = 0;
    let mut count = usize::from(lead);
    let max = 3 + usize::from(lead);
    while j < b.len() && count < max && (b'0'..=b'7').contains(&b[j]) {
        val = val * 8 + (b[j] - b'0') as u32;
        j += 1;
        count += 1;
    }
    out.push((val & 0xFF) as u8);
    j
}

fn decode_hex_esc(b: &[u8], i: usize, out: &mut Vec<u8>) -> usize {
    let kind = b[i + 1];
    let max = if kind == b'x' {
        2
    } else if kind == b'u' {
        4
    } else {
        8
    };
    let start = i + 2;
    let mut j = start;
    let mut val = 0;
    while j < b.len() && j - start < max && b[j].is_ascii_hexdigit() {
        val = val * 16 + (b[j] as char).to_digit(16).unwrap_or(0);
        j += 1;
    }
    if j == start {
        out.extend_from_slice(&[b'\\', kind]);
        return start;
    }
    if kind == b'x' {
        out.push((val & 0xFF) as u8);
    } else if val < 0x80 {
        out.push(val as u8);
    } else {
        let n = 2 + usize::from(val >= 0x800) + usize::from(val >= 0x10000);
        out.push([0xC0u8, 0xE0, 0xF0][n - 2] | (val >> (6 * (n - 1))) as u8);
        for k in (0..n - 1).rev() {
            out.push(0x80 | ((val >> (6 * k)) & 0x3F) as u8);
        }
    }
    j
}

fn leading(s: &str) -> (bool, &str) {
    let b = s.as_bytes();
    let i = b
        .iter()
        .position(|c| !matches!(c, b' ' | b'\t' | b'\n' | b'\x0B' | b'\x0C' | b'\r'))
        .unwrap_or(b.len());
    let neg = b.get(i) == Some(&b'-');
    (neg, &s[i + usize::from(neg || b.get(i) == Some(&b'+'))..])
}

fn parse_int(raw: &str) -> (i128, Option<&'static str>) {
    let b = raw.as_bytes();
    if b.first().is_some_and(|&c| c == b'\'' || c == b'"') {
        return (
            raw[1..].chars().next().map_or(0, |c| c as u32) as i128,
            None,
        );
    }
    let (neg, rest) = leading(raw);
    let rest = rest.as_bytes();
    let (radix, start) = if rest.len() >= 2 && rest[0] == b'0' && (rest[1] | 0x20) == b'x' {
        (16, 2)
    } else if rest.first() == Some(&b'0') {
        (8, 1)
    } else {
        (10, 0)
    };
    let mut j = start;
    let mut val: u128 = 0;
    let mut any = false;
    while j < rest.len() {
        let d = match (radix, rest[j]) {
            (16, c) if c.is_ascii_hexdigit() => (c as char).to_digit(16).unwrap_or(0) as u128,
            (8, c @ b'0'..=b'7') => (c - b'0') as u128,
            (10, c @ b'0'..=b'9') => (c - b'0') as u128,
            _ => break,
        };
        val = val.saturating_mul(radix as u128).saturating_add(d);
        any = true;
        j += 1;
    }
    let signed = match (neg, val > i128::MAX as u128) {
        (true, true) => i128::MIN,
        (true, false) => -(val as i128),
        (false, true) => i128::MAX,
        (false, false) => val as i128,
    };
    let err = match radix {
        16 => (!any || j != rest.len()).then_some(INV_HEX),
        8 if j != rest.len() => {
            let oct = !neg && raw.starts_with('0') && matches!(rest[j], b'8' | b'9');
            Some(if oct { INV_OCT } else { INV })
        }
        10 if j == 0 || j != rest.len() => Some(INV),
        _ => None,
    };
    (signed, err)
}

fn parse_float(raw: &str) -> (f64, Option<&'static str>) {
    let b = raw.as_bytes();
    if b.first().is_some_and(|&c| c == b'\'' || c == b'"') {
        return (
            raw[1..].chars().next().map_or(0.0, |c| c as u32 as f64),
            None,
        );
    }
    let (neg, rest) = leading(raw);
    let rb = rest.as_bytes();
    let lower = rb.to_ascii_lowercase();
    if lower.starts_with(b"inf") {
        let wlen = 3 + 5 * usize::from(lower.get(3..).is_some_and(|t| t.starts_with(b"inity")));
        return (
            if neg {
                f64::NEG_INFINITY
            } else {
                f64::INFINITY
            },
            (!rb[wlen..].is_empty()).then_some(INV),
        );
    }
    if lower.starts_with(b"nan") {
        return (
            if neg { -f64::NAN } else { f64::NAN },
            (!rb[3..].is_empty()).then_some(INV),
        );
    }
    let hex = rb.len() >= 2 && rb[0] == b'0' && (rb[1] | 0x20) == b'x';
    let dradix = if hex { 16 } else { 10 };
    let mut j = usize::from(hex) * 2;
    let mut after_dot = false;
    let mut digits = 0;
    let mut nonzero = false;
    let mut mant = 0.0;
    let mut frac_pow = -1;
    while j < rb.len() {
        let c = rb[j];
        if c == b'.' && !after_dot {
            after_dot = true;
            j += 1;
            continue;
        }
        let Some(d) = (c as char).to_digit(dradix) else {
            break;
        };
        digits += 1;
        nonzero |= d != 0;
        if hex {
            if after_dot {
                mant += d as f64 * 16f64.powi(frac_pow);
                frac_pow -= 1;
            } else {
                mant = mant * 16.0 + d as f64;
            }
        }
        j += 1;
    }
    if digits == 0 {
        return (0.0, Some(if hex { INV_HEX } else { INV }));
    }
    let letter = if hex { b'p' } else { b'e' };
    let mut exp = 0;
    if matches!(rb.get(j), Some(c) if *c == letter || *c == letter.to_ascii_uppercase()) {
        let mut k = j + 1;
        let eneg = rb.get(k) == Some(&b'-');
        k += usize::from(eneg || rb.get(k) == Some(&b'+'));
        let mut ev: i64 = 0;
        let mut eany = false;
        while k < rb.len() && rb[k].is_ascii_digit() {
            ev = ev.saturating_mul(10).saturating_add((rb[k] - b'0') as i64);
            eany = true;
            k += 1;
        }
        if hex || eany {
            j = k;
        }
        if hex && eany {
            let clamped = ev.min(i32::MAX as i64) as i32;
            exp = if eneg { -clamped } else { clamped };
        }
    }
    let base = if hex {
        mant * 2.0f64.powi(exp)
    } else {
        let Ok(v) = rest[..j].parse::<f64>() else {
            return (0.0, Some(INV));
        };
        v
    };
    let val = if neg { -base } else { base };
    let nz = nonzero || (!hex && rb[..j].iter().any(|&c| c.is_ascii_digit() && c != b'0'));
    if nz && (val.is_infinite() || val == 0.0) {
        return (val, Some(TOO_LARGE));
    }
    if j != rb.len() {
        return (val, Some(INV));
    }
    (val, None)
}

fn q_printable(c: char) -> bool {
    let u = c as u32;
    !(u < 0x20 || u == 0x7F || (0x80..=0x9F).contains(&u))
}

fn quote(s: &str) -> String {
    if s.is_empty() {
        return "''".to_string();
    }
    if s.chars().any(|c| !q_printable(c)) {
        let mut out = String::with_capacity(s.len() + 2);
        out.push_str("$'");
        for c in s.chars() {
            match c {
                '\n' => out.push_str("\\n"),
                '\r' => out.push_str("\\r"),
                '\t' => out.push_str("\\t"),
                '\u{7}' => out.push_str("\\a"),
                '\u{8}' => out.push_str("\\b"),
                '\u{b}' => out.push_str("\\v"),
                '\u{c}' => out.push_str("\\f"),
                '\u{1b}' => out.push_str("\\E"),
                '\'' => out.push_str("\\'"),
                '\\' => out.push_str("\\\\"),
                c if q_printable(c) => out.push(c),
                c => {
                    let mut buf = [0u8; 4];
                    for &byte in c.encode_utf8(&mut buf).as_bytes() {
                        out.push_str(&format!("\\{byte:03o}"));
                    }
                }
            }
        }
        out.push('\'');
        out
    } else {
        let mut out = String::with_capacity(s.len());
        for c in s.chars() {
            let safe = c.is_ascii_alphanumeric()
                || !c.is_ascii()
                || matches!(
                    c,
                    '#' | '%' | '+' | '-' | '.' | '/' | ':' | '=' | '@' | '_' | '~'
                );
            if !safe {
                out.push('\\');
            }
            out.push(c);
        }
        out
    }
}

fn pad(out: &mut Vec<u8>, text: &[u8], spec: &Spec) {
    let fill = spec.width.unwrap_or(0).saturating_sub(text.len());
    let (before, after) = if spec.left { (0, fill) } else { (fill, 0) };
    out.resize(out.len() + before, b' ');
    out.extend_from_slice(text);
    out.resize(out.len() + after, b' ');
}

fn cap(v: usize) -> usize {
    v.min(WIDTH_CAP)
}

fn sci(value: f64, frac: usize) -> (String, i32) {
    let s = format!("{:.*e}", frac, value);
    let (mant, exp) = s.split_once('e').unwrap_or((s.as_str(), "0"));
    (mant.to_string(), exp.parse().unwrap_or(0))
}

fn exp_text(exp: i32, upper: bool) -> String {
    let sep = if upper { 'E' } else { 'e' };
    format!("{sep}{}{:02}", if exp < 0 { '-' } else { '+' }, exp.abs())
}

fn g_form(value: f64, prec: usize, alt: bool, upper: bool) -> String {
    let p = prec.max(1);
    let (mant, exp) = sci(value, p - 1);
    let trim = |s: String| if alt { s } else { trim_zeros(s) };
    if exp < -4 || exp >= p as i32 {
        format!("{}{}", trim(mant), exp_text(exp, upper))
    } else {
        let frac = (p as i32 - 1 - exp).max(0) as usize;
        trim(format!("{:.*}", frac, value))
    }
}

fn trim_zeros(mut s: String) -> String {
    if s.contains('.') {
        s.truncate(s.trim_end_matches('0').len());
        if s.ends_with('.') {
            s.pop();
        }
    }
    s
}

fn number(b: &[u8], i: &mut usize) -> Option<usize> {
    let mut v: usize = 0;
    let mut any = false;
    while *i < b.len() && b[*i].is_ascii_digit() {
        v = cap(v.saturating_mul(10) + (b[*i] - b'0') as usize);
        any = true;
        *i += 1;
    }
    any.then_some(v)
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
        if v > i64::MAX as i128 || v < i64::MIN as i128 {
            self.num_error(raw, TOO_LARGE);
            if v < 0 { i64::MIN } else { i64::MAX }
        } else {
            v as i64
        }
    }
    fn star_arg(&mut self) -> Option<i64> {
        let (v, raw) = self.num_arg(parse_int);
        Some(self.int_of(raw, v))
    }
    fn pass(&mut self, fmt: &str) {
        let b = fmt.as_bytes();
        let mut i = 0;
        while i < b.len() && !self.stop {
            match b[i] {
                b'\\' => i = decode_at(b, i, false, &mut self.out),
                b'%' => i = self.conversion(fmt, b, i),
                _ => {
                    self.out.push(b[i]);
                    i += 1;
                }
            }
        }
    }
    fn conversion(&mut self, fmt: &str, b: &[u8], start: usize) -> usize {
        let mut i = start + 1;
        let mut spec = Spec::default();
        while i < b.len() && matches!(b[i], b'-' | b'+' | b' ' | b'#' | b'0') {
            match b[i] {
                b'-' => spec.left = true,
                b'+' => spec.plus = true,
                b' ' => spec.space = true,
                b'#' => spec.alt = true,
                _ => spec.zero = true,
            }
            i += 1;
        }
        if b.get(i) == Some(&b'*') {
            i += 1;
            if let Some(v) = self.star_arg() {
                spec.left |= v < 0;
                spec.width = Some(cap(if v < 0 { v.unsigned_abs() } else { v as u64 } as usize));
            }
        } else if let Some(w) = number(b, &mut i) {
            spec.width = Some(w);
        }
        if b.get(i) == Some(&b'.') {
            i += 1;
            if b.get(i) == Some(&b'*') {
                i += 1;
                if let Some(v) = self.star_arg().filter(|v| *v > 0) {
                    spec.prec = Some(cap(v as usize));
                }
            } else {
                let pneg = b.get(i) == Some(&b'-');
                i += usize::from(pneg || b.get(i) == Some(&b'+'));
                let p = number(b, &mut i).unwrap_or(0);
                spec.prec = if pneg { None } else { Some(p) };
            }
        }
        while i < b.len() && matches!(b[i], b'h' | b'l' | b'L' | b'z' | b'j' | b't') {
            i += 1;
        }
        if i >= b.len() {
            self.errors.push(format!(
                "printf: `{}': missing format character",
                &fmt[start..i]
            ));
            self.stop = true;
            return i;
        }
        let c = b[i];
        i += 1;
        match c {
            b'%' => self.out.push(b'%'),
            b's' | b'b' | b'c' | b'q' => self.conv_text(&spec, c),
            b'd' | b'i' | b'o' | b'u' | b'x' | b'X' => self.conv_int(&spec, c),
            b'e' | b'E' | b'f' | b'F' | b'g' | b'G' => self.conv_float(&spec, c),
            _ => {
                self.errors
                    .push(format!("printf: `{}': invalid format character", c as char));
                self.stop = true;
            }
        }
        i
    }
    fn conv_text(&mut self, spec: &Spec, conv: u8) {
        let arg = self.next_arg().unwrap_or("");
        match conv {
            b's' => {
                let bytes = arg.as_bytes();
                pad(
                    &mut self.out,
                    &bytes[..spec.prec.unwrap_or(bytes.len()).min(bytes.len())],
                    spec,
                );
            }
            b'c' => {
                let byte = arg.as_bytes().first().copied().unwrap_or(0);
                pad(&mut self.out, &[byte], spec);
            }
            _ => {
                let (mut bytes, saw_c) = if conv == b'q' {
                    (quote(arg).into_bytes(), false)
                } else {
                    decode_escapes(arg, true)
                };
                if let Some(p) = spec.prec {
                    bytes.truncate(p);
                }
                pad(&mut self.out, &bytes, spec);
                self.stop |= saw_c;
            }
        }
    }
    fn conv_int(&mut self, spec: &Spec, conv: u8) {
        let (value, raw) = self.num_arg(parse_int);
        let signed = conv == b'd' || conv == b'i';
        let mut head = String::new();
        let mut digits = if signed {
            let v = self.int_of(raw, value);
            if v < 0 || spec.plus || spec.space {
                head.push(if v < 0 {
                    '-'
                } else if spec.plus {
                    '+'
                } else {
                    ' '
                });
            }
            v.unsigned_abs().to_string()
        } else {
            let v = if value.unsigned_abs() > u64::MAX as u128 {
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
        if spec.alt && !signed && !digits.is_empty() {
            match conv {
                b'x' if value != 0 => head.push_str("0x"),
                b'X' if value != 0 => head.push_str("0X"),
                b'o' if !digits.starts_with('0') => head.push('0'),
                _ => {}
            }
        }
        let zero = spec.zero && !spec.left && spec.prec.is_none();
        if zero
            && let Some(w) = spec.width
            && w > head.len() + digits.len()
        {
            digits.insert_str(0, &"0".repeat(w - head.len() - digits.len()));
        }
        head.push_str(&digits);
        pad(&mut self.out, head.as_bytes(), spec);
    }
    fn conv_float(&mut self, spec: &Spec, conv: u8) {
        let (value, _) = self.num_arg(parse_float);
        let upper = matches!(conv, b'E' | b'F' | b'G');
        let mut text = String::new();
        if value.is_sign_negative() || spec.plus || spec.space {
            text.push(if value.is_sign_negative() {
                '-'
            } else if spec.plus {
                '+'
            } else {
                ' '
            });
        }
        if !value.is_finite() {
            let (lo, up) = if value.is_nan() {
                ("nan", "NAN")
            } else {
                ("inf", "INF")
            };
            text.push_str(if upper { up } else { lo });
        } else {
            match conv {
                b'e' | b'E' => {
                    let (mant, exp) = sci(value.abs(), spec.prec.unwrap_or(6));
                    text.push_str(&format!("{mant}{}", exp_text(exp, upper)));
                }
                b'f' | b'F' => {
                    text.push_str(&format!("{:.*}", spec.prec.unwrap_or(6), value.abs()))
                }
                _ => text.push_str(&g_form(
                    value.abs(),
                    spec.prec.unwrap_or(6),
                    spec.alt,
                    upper,
                )),
            }
        }
        if let Some(w) = spec.width
            && w > text.len()
        {
            let fill = w - text.len();
            if spec.zero && !spec.left && value.is_finite() {
                let head = usize::from(text.starts_with(['-', '+', ' ']));
                text.insert_str(head, &"0".repeat(fill));
            } else if spec.left {
                text.push_str(&" ".repeat(fill));
            } else {
                text.insert_str(0, &" ".repeat(fill));
            }
        }
        self.out.extend_from_slice(text.as_bytes());
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    fn run(fmt: &str, args: &[&str]) -> Printed {
        let owned: Vec<String> = args.iter().map(|s| (*s).to_string()).collect();
        format(fmt, &owned)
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
}
