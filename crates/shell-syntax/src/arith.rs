use crate::ast::{Arith, ArithPiece, BinaryOp, Index, Name, UnaryOp, WordPart};
use crate::code::Code;
use crate::lexer::{PResult, Skip, SyntaxError};
use crate::parser::Parser;
use crate::scan;
use crate::word::{Mode, is_name_byte};

const TRAILING_INPUT: &str = "trailing input after the expression";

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

fn chain(done: Arith, rest: Option<Arith>) -> Arith {
    match rest {
        Some(rest) => done.then(BinaryOp::Comma, rest),
        None => done,
    }
}

pub fn completed_operands(expr: Arith) -> Option<Arith> {
    match expr {
        Arith::Binary(first, mut rest) => {
            let (op, last) = rest.pop()?;
            let done = if rest.is_empty() {
                *first
            } else {
                Arith::Binary(first, rest)
            };
            Some(match (op, completed_operands(last)) {
                (BinaryOp::And | BinaryOp::Or, Some(last)) => done.then(op, last),
                (_, last) => chain(done, last),
            })
        }
        Arith::Assign { op, target, value } => match (op, completed_operands(*value)) {
            (Some(_), value) => Some(chain(*target, value)),
            (None, value) => value,
        },
        Arith::Ternary(arms, no) => Some(Arith::Ternary(
            arms,
            Box::new(completed_operands(*no).unwrap_or(Arith::Number(0))),
        )),
        Arith::Unary(_, operand) => completed_operands(*operand),
        leaf => Some(leaf),
    }
}

fn reads_as_token(rest: &[u8]) -> bool {
    let token_end = rest
        .iter()
        .position(|c| !(c.is_ascii_alphanumeric() || matches!(c, b'_' | b'@' | b'#')))
        .unwrap_or(rest.len());
    match rest.first() {
        Some(c) if c.is_ascii_digit() => std::str::from_utf8(&rest[..token_end])
            .ok()
            .and_then(number_value)
            .is_some(),
        Some(c) => c.is_ascii_alphabetic() || matches!(c, b'_' | b':' | b'(' | b')' | b'!' | b'~'),
        None => true,
    }
}

trait Effects: Sized {
    fn effects(self, build: impl FnOnce(Option<Arith>) -> Option<Arith>) -> Self;
}

impl<T> Effects for PResult<T> {
    fn effects(self, build: impl FnOnce(Option<Arith>) -> Option<Arith>) -> Self {
        self.map_err(|mut err| {
            err.effects = build(err.effects.take().map(|b| *b)).map(Box::new);
            err
        })
    }
}

fn with_effects(mut err: Box<SyntaxError>, done: Arith) -> Box<SyntaxError> {
    err.effects = Some(Box::new(done));
    err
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
    pub(crate) fn arith_error(&self, message: &str) -> Box<SyntaxError> {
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
        self.blanks(Skip::Newlines);
        if self.eat(b"))") {
            return Ok(());
        }
        Err(self.arith_error(&format!("expected `))` to close {what}")))
    }

    pub(crate) fn arith_closes(&self, from: usize) -> bool {
        scan::skip(self.bytes, from, b')').is_some_and(|end| self.byte_at(end) == Some(b')'))
    }

    pub(crate) fn arith_group(&mut self, what: &str) -> PResult<Arith> {
        let start = self.pos;
        let quoting = scan::skip(self.bytes, start, b')')
            .map(|end| end - 1)
            .filter(|&at| self.has_quoting(start, at));
        let Some(close) = quoting else {
            self.misread_number = false;
            let expr = self.arith_or_zero()?;
            let end = self.pos;
            self.arith_close(what)?;
            if self.misread_number {
                return self.arith_pieces(start, end);
            }
            return Ok(expr);
        };
        let source = self.arith_pieces(start, close)?;
        self.pos = close + 2;
        Ok(source)
    }

    fn has_quoting(&self, start: usize, end: usize) -> bool {
        let text = self.slice(start, end).as_bytes();
        text.iter().any(|b| matches!(b, b'$' | b'`' | b'"'))
    }

    fn arith_pieces(&self, start: usize, end: usize) -> PResult<Arith> {
        let word = |from, to, mode| {
            let coords = self.coords.sub(from, to);
            self.child(self.slice(from, to), coords).word(mode)
        };
        let text = |from, to| -> PResult<ArithPiece> {
            let mut text = word(from, to, Mode::Heredoc)?;
            for part in &mut text.parts {
                if let WordPart::Literal { text, .. } = part {
                    text.retain(|c| c != '"');
                }
            }
            text.parts
                .retain(|part| !matches!(part, WordPart::Literal { text, .. } if text.is_empty()));
            Ok(ArithPiece::Text(text))
        };
        let mut pieces = Vec::new();
        let (mut from, mut at) = (start, start);
        while at < end {
            let after = |skip: usize, close| scan::skip(self.bytes, at + skip, close);
            let next = match (self.bytes[at], self.byte_at(at + 1)) {
                (b'\\', _) => Some(at + 2),
                (b'`', _) => after(1, b'`'),
                (b'$', Some(b'(')) => after(2, b')'),
                (b'$', Some(b'{')) => after(2, b'}'),
                (b'$', Some(b'[')) => after(2, b']'),
                (b'[', _) if at > start && is_name_byte(self.bytes[at - 1]) => {
                    let close = after(1, b']').filter(|&close| close <= end);
                    if let Some(close) = close {
                        pieces.push(text(from, at)?);
                        let key = word(at + 1, close - 1, Mode::AssignSubscript)?;
                        pieces.push(ArithPiece::Subscript(key));
                        from = close;
                    }
                    close
                }
                _ => Some(at + 1),
            };
            at = next.unwrap_or(end);
        }
        pieces.push(text(from, end)?);
        Ok(Arith::Source(pieces))
    }

    pub(crate) fn arith_or_zero(&mut self) -> PResult<Arith> {
        self.blanks(Skip::Newlines);
        if matches!(self.byte(), None | Some(b')' | b';' | b':' | b'}' | b']')) {
            return Ok(Arith::Number(0));
        }
        self.arith_expr()
    }

    pub(crate) fn arith_source(
        &mut self,
        parse: impl FnOnce(&mut Self) -> PResult<Arith>,
    ) -> PResult<Arith> {
        let start = self.pos;
        self.misread_number = false;
        let expr = parse(self)?;
        let end = self.pos;
        if self.misread_number || self.has_quoting(start, end) {
            return self.arith_pieces(start, end);
        }
        Ok(expr)
    }

    pub(crate) fn arith_bracket(&mut self, start: usize) -> PResult<WordPart> {
        self.pos += 1;
        let expr = self.nested(|p| {
            let expr = p.arith_source(Self::arith_or_zero)?;
            p.expect_arith_byte(b']')?;
            Ok(expr)
        })?;
        Ok(WordPart::Arith {
            expr,
            span: self.sp(start, self.pos),
        })
    }

    pub(crate) fn arith_clause(&mut self) -> PResult<Option<Arith>> {
        self.blanks(Skip::Newlines);
        if matches!(self.byte(), Some(b';' | b')')) {
            return Ok(None);
        }
        self.arith_source(Self::arith_expr).map(Some)
    }

    pub(crate) fn expect_arith_byte(&mut self, byte: u8) -> PResult<()> {
        self.blanks(Skip::Newlines);
        if self.eat(&[byte]) {
            return Ok(());
        }
        Err(self.arith_error(&format!("expected `{}`", char::from(byte))))
    }

    pub(crate) fn arith_expr(&mut self) -> PResult<Arith> {
        self.guarded(|p| {
            let mut lhs = p.arith_assign()?;
            loop {
                p.blanks(Skip::Newlines);
                if !p.eat(b",") {
                    return Ok(lhs);
                }
                let rhs = p
                    .arith_assign()
                    .effects(|rest| Some(chain(lhs.clone(), rest)))?;
                lhs = lhs.then(BinaryOp::Comma, rhs);
            }
        })
    }

    fn arith_assign(&mut self) -> PResult<Arith> {
        self.guarded(|p| {
            let lhs = p.arith_ternary()?;
            p.blanks(Skip::Newlines);
            let Some((op, len)) = p.assign_op() else {
                return Ok(lhs);
            };
            if !is_lvalue(&lhs) {
                return Err(with_effects(
                    p.arith_error("an assignment needs a variable on the left"),
                    lhs,
                ));
            }
            p.pos += len;
            let value = p.arith_assign().effects(|rest| {
                Some(match (op, rest) {
                    (Some(_), Some(rest)) => chain(lhs.clone(), Some(rest)),
                    (Some(_), None) => lhs.clone(),
                    (None, rest) => rest?,
                })
            })?;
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
        let choice = |arms: &[(Arith, Arith)], other: Option<Arith>| {
            let other = other.unwrap_or(Arith::Number(0));
            Arith::Ternary(arms.to_vec(), Box::new(other))
        };
        let mut cond = self.arith_bin(1)?;
        self.blanks(Skip::Newlines);
        if self.byte() != Some(b'?') {
            return Ok(cond);
        }
        let mut arms = Vec::new();
        loop {
            self.blanks(Skip::Newlines);
            if !self.eat(b"?") {
                return Ok(Arith::Ternary(arms, Box::new(cond)));
            }
            let yes = self.arith_expr().effects(|rest| {
                let mut arms = arms.clone();
                arms.push((cond.clone(), rest.unwrap_or(Arith::Number(0))));
                Some(choice(&arms, None))
            })?;
            arms.push((cond, yes));
            self.blanks(Skip::Newlines);
            if !self.eat(b":") {
                return Err(with_effects(
                    self.arith_error("expected `:` in the conditional expression"),
                    choice(&arms, None),
                ));
            }
            cond = self
                .arith_bin(1)
                .effects(|rest| Some(choice(&arms, rest)))?;
        }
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
            self.blanks(Skip::Newlines);
            let Some((op, prec, len)) = self.binop().filter(|&(_, prec, _)| prec >= min) else {
                return Ok(lhs);
            };
            self.pos += len;
            let next = if op == BinaryOp::Pow { prec } else { prec + 1 };
            let rhs = self.guarded(|p| p.arith_bin(next)).effects(|rest| {
                Some(match rest {
                    None => lhs.clone(),
                    Some(rest) if matches!(op, BinaryOp::And | BinaryOp::Or) => {
                        lhs.clone().then(op, rest)
                    }
                    Some(rest) => chain(lhs.clone(), Some(rest)),
                })
            })?;
            lhs = lhs.then(op, rhs);
        }
    }

    fn arith_unary(&mut self) -> PResult<Arith> {
        self.guarded(|p| {
            p.blanks(Skip::Newlines);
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
                        return Err(with_effects(
                            p.arith_error("`++` and `--` need a variable"),
                            target,
                        ));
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
            return Err(with_effects(
                self.err(
                    false,
                    Code::Unsupported,
                    "a name or expansion glued after an indexed element inside arithmetic is not supported",
                    (self.pos, self.pos + 1),
                    "separate the element from what follows with an operator, or run it explicitly with `bash -c '...'`",
                ),
                primary,
            ));
        }
        self.blanks(Skip::Newlines);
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
        self.blanks(Skip::Newlines);
        let start = self.pos;
        let Some(b) = self.byte() else {
            return Err(self.arith_error("expected an expression"));
        };
        match b {
            b'$' | b'`' | b'"' if self.expanded => Err(self.arith_error("expected an expression")),
            b'(' | b'"' => {
                self.pos += 1;
                let inner = self.arith_expr()?;
                self.blanks(Skip::Newlines);
                let (close, message) = match b {
                    b'(' => (b')', "expected `)`"),
                    _ => (b'"', "expected a closing `\"`"),
                };
                if !self.eat(&[close]) {
                    return Err(with_effects(self.arith_error(message), inner));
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
                if self.byte() == Some(b'$') && !self.expanded {
                    return self.glued_operand(start);
                }
                match number_value(token) {
                    Some(number) => Ok(Arith::Number(number)),
                    None if self.expanded => {
                        self.pos = start;
                        Err(self.arith_error("invalid number"))
                    }
                    None => {
                        self.misread_number = true;
                        Ok(Arith::Number(0))
                    }
                }
            }
            _ => {
                let Some(name) = self.name() else {
                    return Err(self.arith_error("expected an expression"));
                };
                if self.byte() == Some(b'$') && !self.expanded {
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
        let start = self.pos;
        let Some(close) = scan::skip(self.bytes, start, b']') else {
            return Err(self.arith_error("expected `]`"));
        };
        let raw = self.slice(start, close - 1);
        if raw.trim().is_empty() {
            return Err(self.arith_error("expected an index expression"));
        }
        self.pos = close;
        let child = || self.child(raw, self.coords.sub(start, close - 1));
        let plain = !raw.bytes().any(|b| b"$`\"'\\".contains(&b));
        let number = plain.then(|| child().whole_arith()).flatten();
        Ok(Arith::Element {
            name,
            index: Index {
                key: child().word(Mode::AssignSubscript)?,
                number: number.map(Box::new),
            },
        })
    }

    fn whole_arith(mut self) -> Option<Arith> {
        let expr = self.arith_expr().ok()?;
        self.blanks(Skip::Newlines);
        (self.byte().is_none() && !self.misread_number).then_some(expr)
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

pub fn parse_expanded_arith(text: &str) -> Result<Arith, SyntaxError> {
    let mut parser = Parser::new(text);
    parser.expanded = true;
    let expr = parser.arith_or_zero().map_err(|e| *e)?;
    parser.blanks(Skip::Newlines);
    if parser.byte().is_some() {
        let mut err = parser.arith_error(TRAILING_INPUT);
        let done = if reads_as_token(&parser.bytes[parser.pos..]) {
            Some(expr)
        } else {
            completed_operands(expr)
        };
        err.effects = done.map(Box::new);
        return Err(*err);
    }
    Ok(expr)
}
