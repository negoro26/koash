use crate::ast::{Arith, BinaryOp, Name, UnaryOp, Word};
use crate::lexer::{PResult, SyntaxError};
use crate::parser::Parser;
use crate::word::Mode;

fn is_lvalue(expr: &Arith) -> bool {
    matches!(
        expr,
        Arith::Var(_) | Arith::Element { .. } | Arith::Expand(_)
    )
}

fn digit_value(c: u8, base: u32) -> Option<u32> {
    let value = match c {
        b'0'..=b'9' => u32::from(c - b'0'),
        b'a'..=b'z' => u32::from(c - b'a') + 10,
        b'A'..=b'Z' if base <= 36 => u32::from(c - b'A') + 10,
        b'A'..=b'Z' => u32::from(c - b'A') + 36,
        b'@' => 62,
        b'_' => 63,
        _ => return None,
    };
    (value < base).then_some(value)
}

fn fold_digits(digits: &str, base: u32) -> Option<i64> {
    if digits.is_empty() {
        return None;
    }
    digits.bytes().try_fold(0i64, |acc, c| {
        let digit = digit_value(c, base)?;
        Some(
            acc.wrapping_mul(i64::from(base))
                .wrapping_add(i64::from(digit)),
        )
    })
}

fn number_value(token: &str) -> Option<i64> {
    if let Some((base, digits)) = token.split_once('#') {
        let base: u32 = base.parse().ok()?;
        return if (2..=64).contains(&base) {
            fold_digits(digits, base)
        } else {
            None
        };
    }
    if let Some(hex) = token
        .strip_prefix("0x")
        .or_else(|| token.strip_prefix("0X"))
    {
        return fold_digits(hex, 16);
    }
    if token.len() > 1 && token.starts_with('0') {
        return fold_digits(token, 8);
    }
    fold_digits(token, 10)
}

impl<'a> Parser<'a> {
    pub(crate) fn arith_blanks(&mut self) {
        while let Some(b) = self.byte() {
            match b {
                b' ' | b'\t' | b'\r' | b'\n' => self.pos += 1,
                b'\\' if self.byte_at(self.pos + 1) == Some(b'\n') => self.pos += 2,
                _ => break,
            }
        }
    }

    pub(crate) fn arith_error(&mut self, message: &str) -> Box<SyntaxError> {
        let end = self
            .char_at(self.pos)
            .map_or(self.pos, |c| self.pos + c.len_utf8());
        if self.byte().is_none() {
            return self.eof_err(
                "E_UNCLOSED_ARITH",
                format!("unterminated arithmetic expression: {message}"),
                self.pos,
                end,
                Some("close the arithmetic expression"),
            );
        }
        self.err(
            "E_ARITH",
            format!("invalid arithmetic expression: {message}"),
            self.pos,
            end,
            Some("check operators, parentheses and variable names"),
        )
    }

    /// `((` or `$((` opens arithmetic only when a matching `))` follows; otherwise it is two nested parentheses.
    pub(crate) fn arith_closes(&self, from: usize) -> bool {
        let mut i = from;
        let mut depth = 0usize;
        while let Some(b) = self.byte_at(i) {
            match b {
                b'(' => depth += 1,
                b')' => {
                    if depth == 0 {
                        return self.byte_at(i + 1) == Some(b')');
                    }
                    depth -= 1;
                }
                b'\\' => i += 1,
                b'\'' | b'"' => {
                    i += 1;
                    while let Some(c) = self.byte_at(i) {
                        if c == b {
                            break;
                        }
                        if c == b'\\' && b == b'"' {
                            i += 1;
                        }
                        i += 1;
                    }
                }
                _ => {}
            }
            i += 1;
        }
        false
    }

    fn at_arith_end(&self) -> bool {
        matches!(self.byte(), None | Some(b')' | b';' | b':' | b'}' | b']'))
    }

    pub(crate) fn arith_or_zero(&mut self) -> PResult<Arith> {
        self.arith_blanks();
        if self.at_arith_end() {
            return Ok(Arith::Number(0));
        }
        self.arith_expr()
    }

    pub(crate) fn arith_clause(&mut self) -> PResult<Option<Arith>> {
        self.arith_blanks();
        if matches!(self.byte(), Some(b';' | b')')) {
            return Ok(None);
        }
        self.arith_expr().map(Some)
    }

    pub(crate) fn expect_arith_byte(&mut self, byte: u8) -> PResult<()> {
        self.arith_blanks();
        if self.byte() == Some(byte) {
            self.pos += 1;
            return Ok(());
        }
        Err(self.arith_error(&format!("expected `{}`", char::from(byte))))
    }

    pub(crate) fn arith_expr(&mut self) -> PResult<Arith> {
        self.guarded(|p| {
            let mut lhs = p.arith_assign()?;
            loop {
                p.arith_blanks();
                if p.byte() != Some(b',') {
                    return Ok(lhs);
                }
                p.pos += 1;
                let rhs = p.arith_assign()?;
                lhs = Arith::Binary(BinaryOp::Comma, Box::new(lhs), Box::new(rhs));
            }
        })
    }

    fn arith_assign(&mut self) -> PResult<Arith> {
        self.guarded(|p| {
            let lhs = p.arith_ternary()?;
            p.arith_blanks();
            let Some((op, len)) = p.peek_assign_op() else {
                return Ok(lhs);
            };
            if !is_lvalue(&lhs) {
                return Err(p.arith_error("an assignment needs a variable on the left"));
            }
            p.pos += len;
            let value = p.arith_assign()?;
            Ok(Arith::Assign {
                op,
                target: Box::new(lhs),
                value: Box::new(value),
            })
        })
    }

    fn peek_assign_op(&self) -> Option<(Option<BinaryOp>, usize)> {
        let b0 = self.byte()?;
        let b1 = self.byte_at(self.pos + 1);
        let b2 = self.byte_at(self.pos + 2);
        match (b0, b1, b2) {
            (b'=', Some(b'='), _) => None,
            (b'=', _, _) => Some((None, 1)),
            (b'<', Some(b'<'), Some(b'=')) => Some((Some(BinaryOp::Shl), 3)),
            (b'>', Some(b'>'), Some(b'=')) => Some((Some(BinaryOp::Shr), 3)),
            (b'+', Some(b'='), _) => Some((Some(BinaryOp::Add), 2)),
            (b'-', Some(b'='), _) => Some((Some(BinaryOp::Sub), 2)),
            (b'*', Some(b'='), _) => Some((Some(BinaryOp::Mul), 2)),
            (b'/', Some(b'='), _) => Some((Some(BinaryOp::Div), 2)),
            (b'%', Some(b'='), _) => Some((Some(BinaryOp::Rem), 2)),
            (b'&', Some(b'='), _) => Some((Some(BinaryOp::BitAnd), 2)),
            (b'^', Some(b'='), _) => Some((Some(BinaryOp::BitXor), 2)),
            (b'|', Some(b'='), _) => Some((Some(BinaryOp::BitOr), 2)),
            _ => None,
        }
    }

    fn arith_ternary(&mut self) -> PResult<Arith> {
        let cond = self.arith_bin(1)?;
        self.arith_blanks();
        if self.byte() != Some(b'?') {
            return Ok(cond);
        }
        self.pos += 1;
        let yes = self.arith_assign()?;
        self.arith_blanks();
        if self.byte() != Some(b':') {
            return Err(self.arith_error("expected `:` in the conditional expression"));
        }
        self.pos += 1;
        let no = self.arith_assign()?;
        Ok(Arith::Ternary(Box::new(cond), Box::new(yes), Box::new(no)))
    }

    fn peek_binop(&self) -> Option<(BinaryOp, u8, usize)> {
        let b0 = self.byte()?;
        let b1 = self.byte_at(self.pos + 1);
        let b2 = self.byte_at(self.pos + 2);
        let assigns = b1 == Some(b'=');
        Some(match (b0, b1) {
            (b'|', Some(b'|')) => (BinaryOp::Or, 1, 2),
            (b'&', Some(b'&')) => (BinaryOp::And, 2, 2),
            (b'|', _) if !assigns => (BinaryOp::BitOr, 3, 1),
            (b'^', _) if !assigns => (BinaryOp::BitXor, 4, 1),
            (b'&', _) if !assigns => (BinaryOp::BitAnd, 5, 1),
            (b'=', Some(b'=')) => (BinaryOp::Eq, 6, 2),
            (b'!', Some(b'=')) => (BinaryOp::Ne, 6, 2),
            (b'<', Some(b'<')) if b2 != Some(b'=') => (BinaryOp::Shl, 8, 2),
            (b'>', Some(b'>')) if b2 != Some(b'=') => (BinaryOp::Shr, 8, 2),
            (b'<', Some(b'=')) => (BinaryOp::Le, 7, 2),
            (b'>', Some(b'=')) => (BinaryOp::Ge, 7, 2),
            (b'<', Some(b'<')) | (b'>', Some(b'>')) => return None,
            (b'<', _) => (BinaryOp::Lt, 7, 1),
            (b'>', _) => (BinaryOp::Gt, 7, 1),
            (b'+', Some(b'+')) | (b'-', Some(b'-')) => return None,
            (b'+', _) if !assigns => (BinaryOp::Add, 9, 1),
            (b'-', _) if !assigns => (BinaryOp::Sub, 9, 1),
            (b'*', Some(b'*')) => (BinaryOp::Pow, 11, 2),
            (b'*', _) if !assigns => (BinaryOp::Mul, 10, 1),
            (b'/', _) if !assigns => (BinaryOp::Div, 10, 1),
            (b'%', _) if !assigns => (BinaryOp::Rem, 10, 1),
            _ => return None,
        })
    }

    fn arith_bin(&mut self, min: u8) -> PResult<Arith> {
        let mut lhs = self.arith_unary()?;
        loop {
            self.arith_blanks();
            let Some((op, prec, len)) = self.peek_binop() else {
                return Ok(lhs);
            };
            if prec < min {
                return Ok(lhs);
            }
            self.pos += len;
            let next = if op == BinaryOp::Pow { prec } else { prec + 1 };
            let rhs = self.guarded(|p| p.arith_bin(next))?;
            lhs = Arith::Binary(op, Box::new(lhs), Box::new(rhs));
        }
    }

    fn arith_unary(&mut self) -> PResult<Arith> {
        self.guarded(|p| {
            p.arith_blanks();
            let b0 = p.byte();
            let b1 = p.byte_at(p.pos + 1);
            match (b0, b1) {
                (Some(b'+'), Some(b'+')) | (Some(b'-'), Some(b'-')) => {
                    p.pos += 2;
                    let target = p.arith_unary()?;
                    if !is_lvalue(&target) {
                        return Err(p.arith_error("`++` and `--` need a variable"));
                    }
                    Ok(Arith::Step {
                        increment: b0 == Some(b'+'),
                        prefix: true,
                        target: Box::new(target),
                    })
                }
                (Some(b'!'), _) => p.unary_op(UnaryOp::Not),
                (Some(b'~'), _) => p.unary_op(UnaryOp::BitNot),
                (Some(b'+'), _) => p.unary_op(UnaryOp::Plus),
                (Some(b'-'), _) => p.unary_op(UnaryOp::Minus),
                _ => p.arith_postfix(),
            }
        })
    }

    fn unary_op(&mut self, op: UnaryOp) -> PResult<Arith> {
        self.pos += 1;
        let operand = self.arith_unary()?;
        Ok(Arith::Unary(op, Box::new(operand)))
    }

    fn glued_error(&self) -> Box<SyntaxError> {
        self.err(
            "E_UNSUPPORTED",
            "a name or expansion glued after an indexed element inside arithmetic is not supported",
            self.pos,
            self.pos + 1,
            Some("separate the element from what follows with an operator, or run it explicitly with `bash -c '...'`"),
        )
    }

    /// A number or name glued to an expansion is one operand: the evaluator
    /// expands the whole word at run time and reads the result as arithmetic.
    fn glued_operand(&mut self, start: usize) -> PResult<Arith> {
        self.pos = start;
        let (parts, _) = self.word_parts(Mode::Arith, false)?;
        Ok(Arith::Expand(Word {
            parts,
            span: self.sp(start, self.pos),
        }))
    }

    fn arith_postfix(&mut self) -> PResult<Arith> {
        let primary = self.arith_primary()?;
        if self
            .byte()
            .is_some_and(|b| b == b'$' || b == b'_' || b.is_ascii_alphanumeric())
        {
            return Err(self.glued_error());
        }
        if is_lvalue(&primary) {
            let step = if self.eat(b"++") {
                Some(true)
            } else if self.eat(b"--") {
                Some(false)
            } else {
                None
            };
            if let Some(increment) = step {
                return Ok(Arith::Step {
                    increment,
                    prefix: false,
                    target: Box::new(primary),
                });
            }
        }
        Ok(primary)
    }

    fn arith_primary(&mut self) -> PResult<Arith> {
        self.arith_blanks();
        let Some(b) = self.byte() else {
            return Err(self.arith_error("expected an expression"));
        };
        match b {
            b'(' => {
                self.pos += 1;
                let inner = self.arith_expr()?;
                self.arith_blanks();
                if self.byte() != Some(b')') {
                    return Err(self.arith_error("expected `)`"));
                }
                self.pos += 1;
                Ok(inner)
            }
            b'$' => self.arith_part(),
            b'"' => {
                self.pos += 1;
                let inner = self.arith_expr()?;
                self.arith_blanks();
                if self.byte() != Some(b'"') {
                    return Err(self.arith_error("expected a closing `\"`"));
                }
                self.pos += 1;
                Ok(inner)
            }
            b'0'..=b'9' => {
                let start = self.pos;
                while self
                    .byte()
                    .is_some_and(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'@' | b'#'))
                {
                    self.pos += 1;
                }
                if self.byte() == Some(b'$') {
                    return self.glued_operand(start);
                }
                match number_value(self.slice(start, self.pos)) {
                    Some(value) => Ok(Arith::Number(value)),
                    None => {
                        self.pos = start;
                        Err(self.arith_error("invalid number"))
                    }
                }
            }
            _ if b == b'_' || b.is_ascii_alphabetic() => {
                let start = self.pos;
                while self
                    .byte()
                    .is_some_and(|c| c == b'_' || c.is_ascii_alphanumeric())
                {
                    self.pos += 1;
                }
                if self.byte() == Some(b'$') {
                    return self.glued_operand(start);
                }
                let Some(name) = Name::parse(self.slice(start, self.pos)) else {
                    return Err(self.arith_error("invalid variable name"));
                };
                if self.byte() != Some(b'[') {
                    return Ok(Arith::Var(name));
                }
                self.pos += 1;
                self.arith_blanks();
                if self.byte() == Some(b']') {
                    return Err(self.arith_error("expected an index expression"));
                }
                let index = self.arith_expr()?;
                self.arith_blanks();
                if self.byte() != Some(b']') {
                    return Err(self.arith_error("expected `]`"));
                }
                self.pos += 1;
                Ok(Arith::Element {
                    name,
                    index: Box::new(index),
                })
            }
            _ => Err(self.arith_error("expected an expression")),
        }
    }
}

/// Parse arithmetic held as text: the interpreter reads the value of a
/// variable it must evaluate arithmetically at run time.
pub fn parse_arith(text: &str) -> Result<Arith, SyntaxError> {
    let mut parser = Parser::new(text);
    let expr = parser.arith_or_zero().map_err(|e| *e)?;
    parser.arith_blanks();
    if parser.byte().is_some() {
        return Err(*parser.arith_error("trailing input after the expression"));
    }
    Ok(expr)
}
