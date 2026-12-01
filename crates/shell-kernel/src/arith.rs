use shell_value::StructuredDiagnostic;

use crate::env::SessionEnv;

pub fn eval_arith(expr: &str, env: &mut SessionEnv) -> Result<i64, StructuredDiagnostic> {
    if let Some(res) = try_eval_fast(expr, env) {
        return res;
    }
    eval_arith_depth(expr, env, 0)
}

fn is_ident(s: &str) -> bool {
    let bytes = s.as_bytes();
    !bytes.is_empty()
        && (bytes[0].is_ascii_alphabetic() || bytes[0] == b'_')
        && bytes[1..]
            .iter()
            .all(|&b| b.is_ascii_alphanumeric() || b == b'_')
}

fn fast_atom(s: &str, env: &SessionEnv) -> Option<i64> {
    let bytes = s.as_bytes();
    if bytes.is_empty() {
        return None;
    }
    if bytes[0].is_ascii_digit() {
        if bytes.len() > 1 && bytes[0] == b'0' {
            return None;
        }
        return s.parse::<i64>().ok();
    }
    if is_ident(s) {
        return env.get_i64_fast(s).map(|opt| opt.unwrap_or(0));
    }
    None
}

fn try_eval_fast(expr: &str, env: &mut SessionEnv) -> Option<Result<i64, StructuredDiagnostic>> {
    let s = expr.trim();
    if s.is_empty() {
        return Some(Ok(0));
    }
    if let Some(v) = fast_atom(s, env) {
        return Some(Ok(v));
    }
    if let Some(var) = s.strip_prefix("++").map(str::trim)
        && is_ident(var)
    {
        let next = fast_atom(var, env)?.wrapping_add(1);
        env.set_i64(var, next);
        return Some(Ok(next));
    }
    if let Some(var) = s.strip_suffix("++").map(str::trim)
        && is_ident(var)
    {
        let cur = fast_atom(var, env)?;
        env.set_i64(var, cur.wrapping_add(1));
        return Some(Ok(cur));
    }
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
        i += 1;
    }
    if i == 0 || i == bytes.len() {
        return None;
    }
    let lhs_s = &s[..i];
    let rest = s[i..].trim_start();
    let (op, rhs_s) = if let Some(r) = rest.strip_prefix("+=") {
        (0u8, r.trim())
    } else if let Some(r) = rest.strip_prefix("-=") {
        (1u8, r.trim())
    } else if let Some(r) = rest.strip_prefix('+')
        && !r.starts_with(['+', '='])
    {
        (2u8, r.trim())
    } else if let Some(r) = rest.strip_prefix('-')
        && !r.starts_with(['-', '='])
    {
        (3u8, r.trim())
    } else if let Some(r) = rest.strip_prefix('*')
        && !r.starts_with(['*', '='])
    {
        (4u8, r.trim())
    } else {
        return None;
    };
    let lhs = fast_atom(lhs_s, env)?;
    let rhs = fast_atom(rhs_s, env)?;
    match op {
        0 if is_ident(lhs_s) => {
            let next = lhs.wrapping_add(rhs);
            env.set_i64(lhs_s, next);
            Some(Ok(next))
        }
        1 if is_ident(lhs_s) => {
            let next = lhs.wrapping_sub(rhs);
            env.set_i64(lhs_s, next);
            Some(Ok(next))
        }
        2 => Some(Ok(lhs.wrapping_add(rhs))),
        3 => Some(Ok(lhs.wrapping_sub(rhs))),
        4 => Some(Ok(lhs.wrapping_mul(rhs))),
        _ => None,
    }
}

fn eval_arith_depth(
    expr: &str,
    env: &mut SessionEnv,
    depth: usize,
) -> Result<i64, StructuredDiagnostic> {
    let tokens = tokenize(expr)?;
    if tokens.is_empty() {
        return Ok(0);
    }
    let mut parser = ArithParser {
        tokens: &tokens,
        pos: 0,
        env,
        depth,
    };
    let val = parser.parse_comma(true)?;
    if parser.pos < parser.tokens.len() {
        return Err(arith_err(format!("unexpected token in `{expr}`")));
    }
    Ok(val)
}

fn arith_err(msg: impl Into<String>) -> StructuredDiagnostic {
    StructuredDiagnostic::new("E_ARITH", msg, None, None)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tok<'a> {
    Num(i64),
    Ident(&'a str),
    Plus,
    Minus,
    Star,
    StarStar,
    Slash,
    Percent,
    Tilde,
    Bang,
    PlusPlus,
    MinusMinus,
    LParen,
    RParen,
    Question,
    Colon,
    Comma,
    Lt,
    Le,
    Gt,
    Ge,
    EqEq,
    Ne,
    Shl,
    Shr,
    Amp,
    Caret,
    Pipe,
    AmpAmp,
    PipePipe,
    Eq,
    PlusEq,
    MinusEq,
    StarEq,
    SlashEq,
    PercentEq,
    ShlEq,
    ShrEq,
    AmpEq,
    CaretEq,
    PipeEq,
}

fn tokenize(src: &str) -> Result<Vec<Tok<'_>>, StructuredDiagnostic> {
    let bytes = src.as_bytes();
    let mut i = 0;
    let mut out = Vec::new();
    while i < bytes.len() {
        let b = bytes[i];
        let next = bytes.get(i + 1).copied();
        let next2 = bytes.get(i + 2).copied();
        let (tok, len) = match b {
            b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c => {
                i += 1;
                continue;
            }
            b'0'..=b'9' => {
                let start = i;
                while i < bytes.len()
                    && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'#' | b'_' | b'@'))
                {
                    i += 1;
                }
                out.push(Tok::Num(parse_int(&src[start..i])?));
                continue;
            }
            b'a'..=b'z' | b'A'..=b'Z' | b'_' => {
                let start = i;
                while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                    i += 1;
                }
                out.push(Tok::Ident(&src[start..i]));
                continue;
            }
            b'<' => match (next, next2) {
                (Some(b'<'), Some(b'=')) => (Tok::ShlEq, 3),
                (Some(b'<'), _) => (Tok::Shl, 2),
                (Some(b'='), _) => (Tok::Le, 2),
                _ => (Tok::Lt, 1),
            },
            b'>' => match (next, next2) {
                (Some(b'>'), Some(b'=')) => (Tok::ShrEq, 3),
                (Some(b'>'), _) => (Tok::Shr, 2),
                (Some(b'='), _) => (Tok::Ge, 2),
                _ => (Tok::Gt, 1),
            },
            b'*' => match next {
                Some(b'*') => (Tok::StarStar, 2),
                Some(b'=') => (Tok::StarEq, 2),
                _ => (Tok::Star, 1),
            },
            b'+' => match next {
                Some(b'+') => (Tok::PlusPlus, 2),
                Some(b'=') => (Tok::PlusEq, 2),
                _ => (Tok::Plus, 1),
            },
            b'-' => match next {
                Some(b'-') => (Tok::MinusMinus, 2),
                Some(b'=') => (Tok::MinusEq, 2),
                _ => (Tok::Minus, 1),
            },
            b'=' => match next {
                Some(b'=') => (Tok::EqEq, 2),
                _ => (Tok::Eq, 1),
            },
            b'!' => match next {
                Some(b'=') => (Tok::Ne, 2),
                _ => (Tok::Bang, 1),
            },
            b'&' => match next {
                Some(b'&') => (Tok::AmpAmp, 2),
                Some(b'=') => (Tok::AmpEq, 2),
                _ => (Tok::Amp, 1),
            },
            b'|' => match next {
                Some(b'|') => (Tok::PipePipe, 2),
                Some(b'=') => (Tok::PipeEq, 2),
                _ => (Tok::Pipe, 1),
            },
            b'/' => match next {
                Some(b'=') => (Tok::SlashEq, 2),
                _ => (Tok::Slash, 1),
            },
            b'%' => match next {
                Some(b'=') => (Tok::PercentEq, 2),
                _ => (Tok::Percent, 1),
            },
            b'^' => match next {
                Some(b'=') => (Tok::CaretEq, 2),
                _ => (Tok::Caret, 1),
            },
            b'~' => (Tok::Tilde, 1),
            b'(' => (Tok::LParen, 1),
            b')' => (Tok::RParen, 1),
            b'?' => (Tok::Question, 1),
            b':' => (Tok::Colon, 1),
            b',' => (Tok::Comma, 1),
            _ => {
                return Err(arith_err(format!(
                    "invalid arithmetic token `{}` in `{src}`",
                    b as char
                )));
            }
        };
        out.push(tok);
        i += len;
    }
    Ok(out)
}

fn parse_int(raw: &str) -> Result<i64, StructuredDiagnostic> {
    if !raw.as_bytes().first().is_some_and(u8::is_ascii_digit) {
        return Err(arith_err(format!("invalid integer literal `{raw}`")));
    }
    if let Some((base_s, digits)) = raw.split_once('#') {
        let base = base_s
            .parse::<u32>()
            .map_err(|_| arith_err(format!("invalid base `{raw}`")))?;
        if !(2..=64).contains(&base) || digits.is_empty() {
            return Err(arith_err(format!("invalid base `{raw}`")));
        }
        let mut acc: i64 = 0;
        for ch in digits.chars() {
            let d = match ch {
                '0'..='9' => u32::from(ch as u8 - b'0'),
                'a'..='z' => u32::from(ch as u8 - b'a') + 10,
                'A'..='Z' => {
                    if base <= 36 {
                        u32::from(ch as u8 - b'A') + 10
                    } else {
                        u32::from(ch as u8 - b'A') + 36
                    }
                }
                '@' => 62,
                '_' => 63,
                _ => return Err(arith_err(format!("invalid digit `{ch}` in `{raw}`"))),
            };
            if d >= base {
                return Err(arith_err(format!("digit `{ch}` out of range for `{raw}`")));
            }
            acc = acc.wrapping_mul(i64::from(base)).wrapping_add(i64::from(d));
        }
        return Ok(acc);
    }
    if let Some(hex) = raw.strip_prefix("0x").or_else(|| raw.strip_prefix("0X")) {
        return i64::from_str_radix(hex, 16)
            .or_else(|_| u64::from_str_radix(hex, 16).map(|u| u as i64))
            .map_err(|_| arith_err(format!("invalid hex literal `{raw}`")));
    }
    if raw.len() > 1 && raw.starts_with('0') {
        return i64::from_str_radix(&raw[1..], 8)
            .or_else(|_| u64::from_str_radix(&raw[1..], 8).map(|u| u as i64))
            .map_err(|_| arith_err(format!("invalid octal literal `{raw}`")));
    }
    raw.parse::<i64>()
        .or_else(|_| raw.parse::<u64>().map(|u| u as i64))
        .map_err(|_| arith_err(format!("invalid integer literal `{raw}`")))
}

const MAX_ARITH_DEPTH: usize = 32;

struct ArithParser<'a, 'src> {
    tokens: &'a [Tok<'src>],
    pos: usize,
    env: &'a mut SessionEnv,
    depth: usize,
}

impl<'a, 'src> ArithParser<'a, 'src> {
    fn peek(&self) -> Option<Tok<'src>> {
        self.tokens.get(self.pos).copied()
    }

    fn peek_at(&self, offset: usize) -> Option<Tok<'src>> {
        self.tokens.get(self.pos + offset).copied()
    }

    fn read_var(&mut self, name: &str) -> Result<i64, StructuredDiagnostic> {
        if self.depth >= MAX_ARITH_DEPTH {
            return Err(arith_err(format!("recursive variable `{name}`")));
        }
        let Some(raw) = self.env.get_ref(name) else {
            return Ok(0);
        };
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Ok(0);
        }
        if let Ok(n) = parse_int(trimmed) {
            return Ok(n);
        }
        let owned = trimmed.to_string();
        eval_arith_depth(&owned, self.env, self.depth + 1)
    }

    fn parse_comma(&mut self, eval: bool) -> Result<i64, StructuredDiagnostic> {
        let mut val = self.parse_assign(eval)?;
        while matches!(self.peek(), Some(Tok::Comma)) {
            self.pos += 1;
            val = self.parse_assign(eval)?;
        }
        Ok(val)
    }

    fn parse_assign(&mut self, eval: bool) -> Result<i64, StructuredDiagnostic> {
        if let (Some(Tok::Ident(name)), Some(op)) = (self.peek(), self.peek_at(1))
            && matches!(
                op,
                Tok::Eq
                    | Tok::PlusEq
                    | Tok::MinusEq
                    | Tok::StarEq
                    | Tok::SlashEq
                    | Tok::PercentEq
                    | Tok::ShlEq
                    | Tok::ShrEq
                    | Tok::AmpEq
                    | Tok::CaretEq
                    | Tok::PipeEq
            )
        {
            self.pos += 2;
            let rhs = self.parse_assign(eval)?;
            if !eval {
                return Ok(0);
            }
            let cur = if op == Tok::Eq {
                0
            } else {
                self.read_var(name)?
            };
            let next = match op {
                Tok::Eq => rhs,
                Tok::PlusEq => cur.wrapping_add(rhs),
                Tok::MinusEq => cur.wrapping_sub(rhs),
                Tok::StarEq => cur.wrapping_mul(rhs),
                Tok::SlashEq => checked_div(cur, rhs)?,
                Tok::PercentEq => checked_rem(cur, rhs)?,
                Tok::ShlEq => cur.wrapping_shl(rhs as u32),
                Tok::ShrEq => cur.wrapping_shr(rhs as u32),
                Tok::AmpEq => cur & rhs,
                Tok::CaretEq => cur ^ rhs,
                Tok::PipeEq => cur | rhs,
                _ => rhs,
            };
            self.env.set_i64(name, next);
            return Ok(next);
        }
        self.parse_ternary(eval)
    }

    fn parse_ternary(&mut self, eval: bool) -> Result<i64, StructuredDiagnostic> {
        let cond = self.parse_or(eval)?;
        if matches!(self.peek(), Some(Tok::Question)) {
            self.pos += 1;
            let then_val = self.parse_comma(eval && cond != 0)?;
            if !matches!(self.peek(), Some(Tok::Colon)) {
                return Err(arith_err("expected `:` in ternary expression"));
            }
            self.pos += 1;
            let else_val = self.parse_ternary(eval && cond == 0)?;
            return Ok(if cond != 0 { then_val } else { else_val });
        }
        Ok(cond)
    }

    fn parse_or(&mut self, eval: bool) -> Result<i64, StructuredDiagnostic> {
        let mut lhs = self.parse_and(eval)?;
        while matches!(self.peek(), Some(Tok::PipePipe)) {
            self.pos += 1;
            let rhs = self.parse_and(eval && lhs == 0)?;
            lhs = i64::from(lhs != 0 || rhs != 0);
        }
        Ok(lhs)
    }

    fn parse_and(&mut self, eval: bool) -> Result<i64, StructuredDiagnostic> {
        let mut lhs = self.parse_bitor(eval)?;
        while matches!(self.peek(), Some(Tok::AmpAmp)) {
            self.pos += 1;
            let rhs = self.parse_bitor(eval && lhs != 0)?;
            lhs = i64::from(lhs != 0 && rhs != 0);
        }
        Ok(lhs)
    }

    fn parse_bitor(&mut self, eval: bool) -> Result<i64, StructuredDiagnostic> {
        let mut lhs = self.parse_bitxor(eval)?;
        while matches!(self.peek(), Some(Tok::Pipe)) {
            self.pos += 1;
            let rhs = self.parse_bitxor(eval)?;
            lhs |= rhs;
        }
        Ok(lhs)
    }

    fn parse_bitxor(&mut self, eval: bool) -> Result<i64, StructuredDiagnostic> {
        let mut lhs = self.parse_bitand(eval)?;
        while matches!(self.peek(), Some(Tok::Caret)) {
            self.pos += 1;
            let rhs = self.parse_bitand(eval)?;
            lhs ^= rhs;
        }
        Ok(lhs)
    }

    fn parse_bitand(&mut self, eval: bool) -> Result<i64, StructuredDiagnostic> {
        let mut lhs = self.parse_eq(eval)?;
        while matches!(self.peek(), Some(Tok::Amp)) {
            self.pos += 1;
            let rhs = self.parse_eq(eval)?;
            lhs &= rhs;
        }
        Ok(lhs)
    }

    fn parse_eq(&mut self, eval: bool) -> Result<i64, StructuredDiagnostic> {
        let mut lhs = self.parse_cmp(eval)?;
        while let Some(op @ (Tok::EqEq | Tok::Ne)) = self.peek() {
            self.pos += 1;
            let rhs = self.parse_cmp(eval)?;
            lhs = i64::from(if op == Tok::EqEq {
                lhs == rhs
            } else {
                lhs != rhs
            });
        }
        Ok(lhs)
    }

    fn parse_cmp(&mut self, eval: bool) -> Result<i64, StructuredDiagnostic> {
        let mut lhs = self.parse_shift(eval)?;
        while let Some(op @ (Tok::Lt | Tok::Le | Tok::Gt | Tok::Ge)) = self.peek() {
            self.pos += 1;
            let rhs = self.parse_shift(eval)?;
            lhs = i64::from(match op {
                Tok::Lt => lhs < rhs,
                Tok::Le => lhs <= rhs,
                Tok::Gt => lhs > rhs,
                Tok::Ge => lhs >= rhs,
                _ => false,
            });
        }
        Ok(lhs)
    }

    fn parse_shift(&mut self, eval: bool) -> Result<i64, StructuredDiagnostic> {
        let mut lhs = self.parse_add(eval)?;
        while let Some(op @ (Tok::Shl | Tok::Shr)) = self.peek() {
            self.pos += 1;
            let rhs = self.parse_add(eval)?;
            lhs = if op == Tok::Shl {
                lhs.wrapping_shl(rhs as u32)
            } else {
                lhs.wrapping_shr(rhs as u32)
            };
        }
        Ok(lhs)
    }

    fn parse_add(&mut self, eval: bool) -> Result<i64, StructuredDiagnostic> {
        let mut lhs = self.parse_mul(eval)?;
        while let Some(op @ (Tok::Plus | Tok::Minus)) = self.peek() {
            self.pos += 1;
            let rhs = self.parse_mul(eval)?;
            lhs = if op == Tok::Plus {
                lhs.wrapping_add(rhs)
            } else {
                lhs.wrapping_sub(rhs)
            };
        }
        Ok(lhs)
    }

    fn parse_mul(&mut self, eval: bool) -> Result<i64, StructuredDiagnostic> {
        let mut lhs = self.parse_pow(eval)?;
        while let Some(op @ (Tok::Star | Tok::Slash | Tok::Percent)) = self.peek() {
            self.pos += 1;
            let rhs = self.parse_pow(eval)?;
            if !eval {
                continue;
            }
            lhs = match op {
                Tok::Star => lhs.wrapping_mul(rhs),
                Tok::Slash => checked_div(lhs, rhs)?,
                Tok::Percent => checked_rem(lhs, rhs)?,
                _ => lhs,
            };
        }
        Ok(lhs)
    }

    fn parse_pow(&mut self, eval: bool) -> Result<i64, StructuredDiagnostic> {
        let base = self.parse_unary(eval)?;
        if matches!(self.peek(), Some(Tok::StarStar)) {
            self.pos += 1;
            let exp = self.parse_pow(eval)?;
            if !eval {
                return Ok(0);
            }
            if exp < 0 {
                return Err(arith_err("exponent less than 0"));
            }
            let mut result: i64 = 1;
            let mut b = base;
            let mut e = exp as u64;
            while e > 0 {
                if e & 1 == 1 {
                    result = result.wrapping_mul(b);
                }
                b = b.wrapping_mul(b);
                e >>= 1;
            }
            return Ok(result);
        }
        Ok(base)
    }

    fn parse_unary(&mut self, eval: bool) -> Result<i64, StructuredDiagnostic> {
        match self.peek() {
            Some(Tok::Plus) => {
                self.pos += 1;
                self.parse_unary(eval)
            }
            Some(Tok::Minus) => {
                self.pos += 1;
                Ok(self.parse_unary(eval)?.wrapping_neg())
            }
            Some(Tok::Tilde) => {
                self.pos += 1;
                Ok(!self.parse_unary(eval)?)
            }
            Some(Tok::Bang) => {
                self.pos += 1;
                Ok(i64::from(self.parse_unary(eval)? == 0))
            }
            Some(op @ (Tok::PlusPlus | Tok::MinusMinus)) => {
                self.pos += 1;
                let Some(Tok::Ident(name)) = self.peek() else {
                    return Err(arith_err(
                        "expected variable after prefix increment/decrement",
                    ));
                };
                self.pos += 1;
                if !eval {
                    return Ok(0);
                }
                let cur = self.read_var(name)?;
                let next = if op == Tok::PlusPlus {
                    cur.wrapping_add(1)
                } else {
                    cur.wrapping_sub(1)
                };
                self.env.set_i64(name, next);
                Ok(next)
            }
            _ => self.parse_primary(eval),
        }
    }

    fn parse_primary(&mut self, eval: bool) -> Result<i64, StructuredDiagnostic> {
        match self.peek() {
            Some(Tok::Num(n)) => {
                self.pos += 1;
                Ok(n)
            }
            Some(Tok::Ident(name)) => {
                self.pos += 1;
                if let Some(op @ (Tok::PlusPlus | Tok::MinusMinus)) = self.peek() {
                    self.pos += 1;
                    if !eval {
                        return Ok(0);
                    }
                    let cur = self.read_var(name)?;
                    let next = if op == Tok::PlusPlus {
                        cur.wrapping_add(1)
                    } else {
                        cur.wrapping_sub(1)
                    };
                    self.env.set_i64(name, next);
                    return Ok(cur);
                }
                if !eval {
                    return Ok(0);
                }
                self.read_var(name)
            }
            Some(Tok::LParen) => {
                if self.depth >= MAX_ARITH_DEPTH {
                    return Err(arith_err("arithmetic nesting depth exceeded"));
                }
                self.pos += 1;
                self.depth += 1;
                let res = self.parse_comma(eval);
                self.depth -= 1;
                let val = res?;
                if !matches!(self.peek(), Some(Tok::RParen)) {
                    return Err(arith_err("missing closing `)` in arithmetic expression"));
                }
                self.pos += 1;
                Ok(val)
            }
            _ => Err(arith_err("expected arithmetic operand")),
        }
    }
}

fn checked_div(a: i64, b: i64) -> Result<i64, StructuredDiagnostic> {
    if b == 0 {
        return Err(arith_err("division by 0"));
    }
    Ok(a.wrapping_div(b))
}

fn checked_rem(a: i64, b: i64) -> Result<i64, StructuredDiagnostic> {
    if b == 0 {
        return Err(arith_err("division by 0"));
    }
    Ok(a.wrapping_rem(b))
}
