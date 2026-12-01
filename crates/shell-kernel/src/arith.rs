use shell_value::StructuredDiagnostic;

use crate::env::SessionEnv;

pub fn eval_arith(
    expr: &str,
    env: &mut SessionEnv,
    last_status: i32,
) -> Result<i64, StructuredDiagnostic> {
    let tokens = tokenize(expr)?;
    if tokens.is_empty() {
        return Ok(0);
    }
    let mut parser = ArithParser {
        tokens: &tokens,
        pos: 0,
        env,
        last_status,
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

#[derive(Debug, Clone, PartialEq, Eq)]
enum Tok {
    Num(i64),
    Ident(String),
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

fn tokenize(src: &str) -> Result<Vec<Tok>, StructuredDiagnostic> {
    let bytes = src.as_bytes();
    let mut i = 0;
    let mut out = Vec::new();
    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if b.is_ascii_digit() {
            let start = i;
            while i < bytes.len()
                && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'#' || bytes[i] == b'_')
            {
                i += 1;
            }
            let raw = &src[start..i];
            out.push(Tok::Num(parse_int(raw)?));
            continue;
        }
        if b.is_ascii_alphabetic() || b == b'_' {
            let start = i;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            out.push(Tok::Ident(src[start..i].to_string()));
            continue;
        }
        let rest = &src[i..];
        let (tok, len) = if rest.starts_with("<<=") {
            (Tok::ShlEq, 3)
        } else if rest.starts_with(">>=") {
            (Tok::ShrEq, 3)
        } else if rest.starts_with("**") {
            (Tok::StarStar, 2)
        } else if rest.starts_with("++") {
            (Tok::PlusPlus, 2)
        } else if rest.starts_with("--") {
            (Tok::MinusMinus, 2)
        } else if rest.starts_with("<<") {
            (Tok::Shl, 2)
        } else if rest.starts_with(">>") {
            (Tok::Shr, 2)
        } else if rest.starts_with("<=") {
            (Tok::Le, 2)
        } else if rest.starts_with(">=") {
            (Tok::Ge, 2)
        } else if rest.starts_with("==") {
            (Tok::EqEq, 2)
        } else if rest.starts_with("!=") {
            (Tok::Ne, 2)
        } else if rest.starts_with("&&") {
            (Tok::AmpAmp, 2)
        } else if rest.starts_with("||") {
            (Tok::PipePipe, 2)
        } else if rest.starts_with("+=") {
            (Tok::PlusEq, 2)
        } else if rest.starts_with("-=") {
            (Tok::MinusEq, 2)
        } else if rest.starts_with("*=") {
            (Tok::StarEq, 2)
        } else if rest.starts_with("/=") {
            (Tok::SlashEq, 2)
        } else if rest.starts_with("%=") {
            (Tok::PercentEq, 2)
        } else if rest.starts_with("&=") {
            (Tok::AmpEq, 2)
        } else if rest.starts_with("^=") {
            (Tok::CaretEq, 2)
        } else if rest.starts_with("|=") {
            (Tok::PipeEq, 2)
        } else {
            match b {
                b'+' => (Tok::Plus, 1),
                b'-' => (Tok::Minus, 1),
                b'*' => (Tok::Star, 1),
                b'/' => (Tok::Slash, 1),
                b'%' => (Tok::Percent, 1),
                b'~' => (Tok::Tilde, 1),
                b'!' => (Tok::Bang, 1),
                b'(' => (Tok::LParen, 1),
                b')' => (Tok::RParen, 1),
                b'?' => (Tok::Question, 1),
                b':' => (Tok::Colon, 1),
                b',' => (Tok::Comma, 1),
                b'<' => (Tok::Lt, 1),
                b'>' => (Tok::Gt, 1),
                b'&' => (Tok::Amp, 1),
                b'^' => (Tok::Caret, 1),
                b'|' => (Tok::Pipe, 1),
                b'=' => (Tok::Eq, 1),
                _ => {
                    return Err(arith_err(format!(
                        "invalid arithmetic token `{}` in `{src}`",
                        b as char
                    )));
                }
            }
        };
        out.push(tok);
        i += len;
    }
    Ok(out)
}

fn parse_int(raw: &str) -> Result<i64, StructuredDiagnostic> {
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

struct ArithParser<'a> {
    tokens: &'a [Tok],
    pos: usize,
    env: &'a mut SessionEnv,
    last_status: i32,
}

impl<'a> ArithParser<'a> {
    fn peek(&self) -> Option<&Tok> {
        self.tokens.get(self.pos)
    }

    fn peek_at(&self, offset: usize) -> Option<&Tok> {
        self.tokens.get(self.pos + offset)
    }

    fn read_var(&mut self, name: &str, depth: usize) -> Result<i64, StructuredDiagnostic> {
        if depth > 16 {
            return Err(arith_err(format!("recursive variable `{name}`")));
        }
        let Some(raw) = self.env.get(name) else {
            return Ok(0);
        };
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Ok(0);
        }
        if let Ok(n) = parse_int(trimmed) {
            return Ok(n);
        }
        let tokens = tokenize(trimmed)?;
        if tokens.is_empty() {
            return Ok(0);
        }
        let mut sub = ArithParser {
            tokens: &tokens,
            pos: 0,
            env: self.env,
            last_status: self.last_status,
        };
        let _ = depth;
        sub.parse_comma(true)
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
        if let (Some(Tok::Ident(name)), Some(op)) = (self.peek().cloned(), self.peek_at(1).cloned())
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
                self.read_var(&name, 0)?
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
            self.env.insert(name, next.to_string());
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
        while let Some(op @ (Tok::EqEq | Tok::Ne)) = self.peek().cloned() {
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
        while let Some(op @ (Tok::Lt | Tok::Le | Tok::Gt | Tok::Ge)) = self.peek().cloned() {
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
        while let Some(op @ (Tok::Shl | Tok::Shr)) = self.peek().cloned() {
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
        while let Some(op @ (Tok::Plus | Tok::Minus)) = self.peek().cloned() {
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
        while let Some(op @ (Tok::Star | Tok::Slash | Tok::Percent)) = self.peek().cloned() {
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
        match self.peek().cloned() {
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
                let Some(Tok::Ident(name)) = self.peek().cloned() else {
                    return Err(arith_err(
                        "expected variable after prefix increment/decrement",
                    ));
                };
                self.pos += 1;
                if !eval {
                    return Ok(0);
                }
                let cur = self.read_var(&name, 0)?;
                let next = if op == Tok::PlusPlus {
                    cur.wrapping_add(1)
                } else {
                    cur.wrapping_sub(1)
                };
                self.env.insert(name, next.to_string());
                Ok(next)
            }
            _ => self.parse_primary(eval),
        }
    }

    fn parse_primary(&mut self, eval: bool) -> Result<i64, StructuredDiagnostic> {
        match self.peek().cloned() {
            Some(Tok::Num(n)) => {
                self.pos += 1;
                Ok(n)
            }
            Some(Tok::Ident(name)) => {
                self.pos += 1;
                if let Some(op @ (Tok::PlusPlus | Tok::MinusMinus)) = self.peek().cloned() {
                    self.pos += 1;
                    if !eval {
                        return Ok(0);
                    }
                    let cur = self.read_var(&name, 0)?;
                    let next = if op == Tok::PlusPlus {
                        cur.wrapping_add(1)
                    } else {
                        cur.wrapping_sub(1)
                    };
                    self.env.insert(name, next.to_string());
                    return Ok(cur);
                }
                if !eval {
                    return Ok(0);
                }
                self.read_var(&name, 0)
            }
            Some(Tok::LParen) => {
                self.pos += 1;
                let val = self.parse_comma(eval)?;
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
