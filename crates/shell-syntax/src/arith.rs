use crate::ast::{Arith, BinaryOp, Name, UnaryOp, WordPart};
use crate::code::Code;
use crate::lexer::{PResult, SyntaxError};
use crate::parser::Parser;
use crate::scan;
use crate::word::Mode;

pub const TRAILING_INPUT: &str = "trailing input after the expression";

const ASSIGN_OPS: [(&[u8], BinaryOp); 10] = [
    (b"<<=", BinaryOp::Shl),
    (b">>=", BinaryOp::Shr),
    (b"+=", BinaryOp::Add),
    (b"-=", BinaryOp::Sub),
    (b"*=", BinaryOp::Mul),
    (b"/=", BinaryOp::Div),
    (b"%=", BinaryOp::Rem),
    (b"&=", BinaryOp::BitAnd),
    (b"^=", BinaryOp::BitXor),
    (b"|=", BinaryOp::BitOr),
];

const BIN_OPS: [(&[u8], BinaryOp, u8); 19] = [
    (b"||", BinaryOp::Or, 1),
    (b"&&", BinaryOp::And, 2),
    (b"==", BinaryOp::Eq, 6),
    (b"!=", BinaryOp::Ne, 6),
    (b"<<", BinaryOp::Shl, 8),
    (b">>", BinaryOp::Shr, 8),
    (b"<=", BinaryOp::Le, 7),
    (b">=", BinaryOp::Ge, 7),
    (b"**", BinaryOp::Pow, 11),
    (b"|", BinaryOp::BitOr, 3),
    (b"^", BinaryOp::BitXor, 4),
    (b"&", BinaryOp::BitAnd, 5),
    (b"<", BinaryOp::Lt, 7),
    (b">", BinaryOp::Gt, 7),
    (b"+", BinaryOp::Add, 9),
    (b"-", BinaryOp::Sub, 9),
    (b"*", BinaryOp::Mul, 10),
    (b"/", BinaryOp::Div, 10),
    (b"%", BinaryOp::Rem, 10),
];

fn is_lvalue(expr: &Arith) -> bool {
    matches!(
        expr,
        Arith::Var(_) | Arith::Element { .. } | Arith::Expand(_)
    )
}

fn number_value(token: &str) -> Option<i64> {
    let (base, digits) = match token.split_once('#') {
        Some((base, digits)) => (base.parse().ok().filter(|b| (2..=64).contains(b))?, digits),
        None => match token
            .strip_prefix("0x")
            .or_else(|| token.strip_prefix("0X"))
        {
            Some(hex) => (16, hex),
            None if token.len() > 1 && token.starts_with('0') => (8, token),
            None => (10, token),
        },
    };
    if digits.is_empty() {
        return (!token.contains('#')).then_some(0);
    }
    digits.bytes().try_fold(0i64, |acc, c| {
        let digit = match c {
            b'0'..=b'9' => u32::from(c - b'0'),
            b'a'..=b'z' => u32::from(c - b'a') + 10,
            b'A'..=b'Z' if base <= 36 => u32::from(c - b'A') + 10,
            b'A'..=b'Z' => u32::from(c - b'A') + 36,
            b'@' => 62,
            b'_' => 63,
            _ => return None,
        };
        (digit < base).then(|| {
            acc.wrapping_mul(i64::from(base))
                .wrapping_add(i64::from(digit))
        })
    })
}

impl<'a> Parser<'a> {
    pub(crate) fn arith_error(&mut self, message: &str) -> Box<SyntaxError> {
        let end = self.pos + self.char_at(self.pos).map_or(0, char::len_utf8);
        let eof = self.byte().is_none();
        let (code, what, hint) = if eof {
            (
                Code::UnclosedArith,
                "unterminated",
                "close the arithmetic expression",
            )
        } else {
            (
                Code::Arith,
                "invalid",
                "check operators, parentheses and variable names",
            )
        };
        self.err(
            eof,
            code,
            format!("{what} arithmetic expression: {message}"),
            (self.pos, end),
            hint,
        )
    }

    pub(crate) fn arith_close(&mut self, what: &str) -> PResult<()> {
        self.blanks(true, false);
        if self.eat(b"))") {
            return Ok(());
        }
        Err(self.arith_error(&format!("expected `))` to close {what}")))
    }

    pub(crate) fn arith_closes(&self, from: usize) -> bool {
        scan::skip(self.bytes, from, b')', 1, 0).is_some_and(|end| self.byte_at(end) == Some(b')'))
    }

    pub(crate) fn arith_group(&mut self, what: &str) -> PResult<Arith> {
        let start = self.pos;
        let bytes = self.bytes;
        let expanding = scan::skip(bytes, start, b')', 1, 0)
            .map(|end| end - 1)
            .filter(|&at| {
                bytes
                    .get(start..at)
                    .is_some_and(|text| text.iter().any(|b| matches!(b, b'$' | b'`')))
            });
        let Some(close) = expanding else {
            let expr = self.arith_or_zero()?;
            self.arith_close(what)?;
            return Ok(expr);
        };
        let mut child = self.child(self.slice(start, close), self.coords.sub(start, close));
        let word = child.word(Mode::Heredoc)?;
        self.incomplete |= child.incomplete;
        self.pos = close + 2;
        Ok(Arith::Expand(word))
    }

    pub(crate) fn arith_or_zero(&mut self) -> PResult<Arith> {
        self.blanks(true, false);
        if matches!(self.byte(), None | Some(b')' | b';' | b':' | b'}' | b']')) {
            return Ok(Arith::Number(0));
        }
        self.arith_expr()
    }

    pub(crate) fn arith_bracket(&mut self, start: usize) -> PResult<WordPart> {
        self.pos += 1;
        let expr = self.nested(|p| {
            let expr = p.arith_or_zero()?;
            p.expect_arith_byte(b']')?;
            Ok(expr)
        })?;
        Ok(WordPart::Arith {
            expr,
            span: self.sp(start, self.pos),
        })
    }

    pub(crate) fn arith_clause(&mut self) -> PResult<Option<Arith>> {
        self.blanks(true, false);
        if matches!(self.byte(), Some(b';' | b')')) {
            return Ok(None);
        }
        self.arith_expr().map(Some)
    }

    pub(crate) fn expect_arith_byte(&mut self, byte: u8) -> PResult<()> {
        self.blanks(true, false);
        if self.eat(&[byte]) {
            return Ok(());
        }
        Err(self.arith_error(&format!("expected `{}`", char::from(byte))))
    }

    pub(crate) fn arith_expr(&mut self) -> PResult<Arith> {
        self.guarded(|p| {
            let mut lhs = p.arith_assign()?;
            loop {
                p.blanks(true, false);
                if !p.eat(b",") {
                    return Ok(lhs);
                }
                let rhs = p.arith_assign()?;
                lhs = Arith::Binary(BinaryOp::Comma, Box::new(lhs), Box::new(rhs));
            }
        })
    }

    fn arith_assign(&mut self) -> PResult<Arith> {
        self.guarded(|p| {
            let lhs = p.arith_ternary()?;
            p.blanks(true, false);
            let Some((op, len)) = p.assign_op() else {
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

    fn assign_op(&self) -> Option<(Option<BinaryOp>, usize)> {
        let rest = self.bytes.get(self.pos..)?;
        match ASSIGN_OPS.iter().find(|(text, _)| rest.starts_with(text)) {
            Some((text, op)) => Some((Some(*op), text.len())),
            None => (rest.starts_with(b"=") && !rest.starts_with(b"==")).then_some((None, 1)),
        }
    }

    fn arith_ternary(&mut self) -> PResult<Arith> {
        let cond = self.arith_bin(1)?;
        self.blanks(true, false);
        if !self.eat(b"?") {
            return Ok(cond);
        }
        let yes = self.arith_expr()?;
        self.blanks(true, false);
        if !self.eat(b":") {
            return Err(self.arith_error("expected `:` in the conditional expression"));
        }
        let no = self.arith_ternary()?;
        Ok(Arith::Ternary(Box::new(cond), Box::new(yes), Box::new(no)))
    }

    fn binop(&self) -> Option<(BinaryOp, u8, usize)> {
        let rest = self.bytes.get(self.pos..)?;
        if self.assign_op().is_some_and(|(op, _)| op.is_some())
            || rest.starts_with(b"++")
            || rest.starts_with(b"--")
        {
            return None;
        }
        let (text, op, prec) = BIN_OPS.iter().find(|(text, ..)| rest.starts_with(text))?;
        Some((*op, *prec, text.len()))
    }

    fn arith_bin(&mut self, min: u8) -> PResult<Arith> {
        let mut lhs = self.arith_unary()?;
        loop {
            self.blanks(true, false);
            let Some((op, prec, len)) = self.binop().filter(|&(_, prec, _)| prec >= min) else {
                return Ok(lhs);
            };
            self.pos += len;
            let next = if op == BinaryOp::Pow { prec } else { prec + 1 };
            let rhs = self.guarded(|p| p.arith_bin(next))?;
            lhs = Arith::Binary(op, Box::new(lhs), Box::new(rhs));
        }
    }

    fn arith_unary(&mut self) -> PResult<Arith> {
        self.guarded(|p| {
            p.blanks(true, false);
            let op = match p.byte() {
                Some(b'+' | b'-')
                    if matches!(p.bytes.get(p.pos..p.pos + 2), Some(b"++" | b"--"))
                        && p.bytes[p.pos + 2..]
                            .iter()
                            .find(|b| !matches!(b, b' ' | b'\t'))
                            .is_some_and(|b| *b == b'_' || b.is_ascii_alphabetic()) =>
                {
                    let increment = p.byte() == Some(b'+');
                    p.pos += 2;
                    let target = p.arith_unary()?;
                    if !is_lvalue(&target) {
                        return Err(p.arith_error("`++` and `--` need a variable"));
                    }
                    return Ok(Arith::Step {
                        increment,
                        prefix: true,
                        target: Box::new(target),
                    });
                }
                Some(b'!') => UnaryOp::Not,
                Some(b'~') => UnaryOp::BitNot,
                Some(b'+') => UnaryOp::Plus,
                Some(b'-') => UnaryOp::Minus,
                _ => return p.arith_postfix(),
            };
            p.pos += 1;
            Ok(Arith::Unary(op, Box::new(p.arith_unary()?)))
        })
    }

    fn arith_postfix(&mut self) -> PResult<Arith> {
        let primary = self.arith_primary()?;
        if self
            .byte()
            .is_some_and(|b| b == b'$' || b == b'_' || b.is_ascii_alphanumeric())
        {
            return Err(self.err(
                false,
                Code::Unsupported,
                "a name or expansion glued after an indexed element inside arithmetic is not supported",
                (self.pos, self.pos + 1),
                "separate the element from what follows with an operator, or run it explicitly with `bash -c '...'`",
            ));
        }
        self.blanks(true, false);
        let step = if !is_lvalue(&primary) {
            None
        } else if self.eat(b"++") {
            Some(true)
        } else {
            self.eat(b"--").then_some(false)
        };
        Ok(match step {
            Some(increment) => Arith::Step {
                increment,
                prefix: false,
                target: Box::new(primary),
            },
            None => primary,
        })
    }

    fn glued_operand(&mut self, start: usize) -> PResult<Arith> {
        self.pos = start;
        Ok(Arith::Expand(self.word(Mode::Arith)?))
    }

    fn arith_primary(&mut self) -> PResult<Arith> {
        self.blanks(true, false);
        let start = self.pos;
        let Some(b) = self.byte() else {
            return Err(self.arith_error("expected an expression"));
        };
        match b {
            b'(' | b'"' => {
                self.pos += 1;
                let inner = self.arith_expr()?;
                self.blanks(true, false);
                let (close, message) = match b {
                    b'(' => (b')', "expected `)`"),
                    _ => (b'"', "expected a closing `\"`"),
                };
                if !self.eat(&[close]) {
                    return Err(self.arith_error(message));
                }
                Ok(inner)
            }
            b'$' => self.arith_part(),
            b'`' => {
                let part = self.lex_backtick(false)?;
                match part {
                    WordPart::CommandSubst { body, .. } => Ok(Arith::CommandSubst(body)),
                    _ => Err(self.arith_error("expected an expression")),
                }
            }
            b'0'..=b'9' => {
                let token =
                    self.take(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'@' | b'#'));
                if self.byte() == Some(b'$') {
                    return self.glued_operand(start);
                }
                number_value(token).map(Arith::Number).ok_or_else(|| {
                    self.pos = start;
                    self.arith_error("invalid number")
                })
            }
            _ => {
                let Some(name) = self.name() else {
                    return Err(self.arith_error("expected an expression"));
                };
                if self.byte() == Some(b'$') {
                    return self.glued_operand(start);
                }
                self.arith_element(name)
            }
        }
    }

    fn arith_element(&mut self, name: Name) -> PResult<Arith> {
        if !self.eat(b"[") {
            return Ok(Arith::Var(name));
        }
        self.blanks(true, false);
        if self.byte() == Some(b']') {
            return Err(self.arith_error("expected an index expression"));
        }
        let index = self.arith_expr()?;
        self.blanks(true, false);
        if !self.eat(b"]") {
            return Err(self.arith_error("expected `]`"));
        }
        Ok(Arith::Element {
            name,
            index: Box::new(index),
        })
    }

    fn arith_part(&mut self) -> PResult<Arith> {
        let at = self.pos;
        let part = self.lex_dollar(false)?;
        if self
            .byte()
            .is_some_and(|b| b == b'$' || b == b'_' || b.is_ascii_alphanumeric())
        {
            self.pos = at;
            return Ok(Arith::Expand(self.word(Mode::Arith)?));
        }
        match part {
            WordPart::Param(param) => Ok(Arith::Param(param)),
            WordPart::CommandSubst { body, .. } => Ok(Arith::CommandSubst(body)),
            WordPart::Arith { expr, .. } => Ok(expr),
            _ => {
                self.pos = at + 1;
                Err(self.arith_error("expected a variable or number after `$`"))
            }
        }
    }
}

pub fn parse_arith(text: &str) -> Result<Arith, SyntaxError> {
    let mut parser = Parser::new(text);
    let expr = parser.arith_or_zero().map_err(|e| *e)?;
    parser.blanks(true, false);
    if parser.byte().is_some() {
        return Err(*parser.arith_error(TRAILING_INPUT));
    }
    Ok(expr)
}
