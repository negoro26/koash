use shell_kernel::{Key, VarValue};
use shell_syntax::ast::{Arith, BinaryOp, Name, UnaryOp};

use crate::expand::{Expanded, Expander, error};

const MAX_DEPTH: u32 = 64;

pub(crate) fn parse_int(text: &str) -> Option<i64> {
    let (negative, digits) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text.strip_prefix('+').unwrap_or(text)),
    };
    let (base, body) = if let Some(hex) = digits
        .strip_prefix("0x")
        .or_else(|| digits.strip_prefix("0X"))
    {
        (16, hex)
    } else if let Some((base, body)) = digits.split_once('#') {
        let base: u32 = base.parse().ok()?;
        if !(2..=64).contains(&base) {
            return None;
        }
        (base, body)
    } else if digits.len() > 1 && digits.starts_with('0') {
        (8, &digits[1..])
    } else {
        (10, digits)
    };
    if body.is_empty() {
        return None;
    }
    let mut value: i64 = 0;
    for ch in body.chars() {
        let digit = match ch {
            '0'..='9' => ch as u32 - '0' as u32,
            'a'..='z' => ch as u32 - 'a' as u32 + 10,
            'A'..='Z' if base <= 36 => ch as u32 - 'A' as u32 + 10,
            'A'..='Z' => ch as u32 - 'A' as u32 + 36,
            '@' => 62,
            '_' => 63,
            _ => return None,
        };
        if digit >= base {
            return None;
        }
        value = value
            .wrapping_mul(i64::from(base))
            .wrapping_add(i64::from(digit));
    }
    Some(if negative {
        value.wrapping_neg()
    } else {
        value
    })
}

fn pow(base: i64, exponent: i64) -> Expanded<i64> {
    let Ok(mut exp) = u64::try_from(exponent) else {
        return Err(error("E_ARITH", "exponent less than 0"));
    };
    let (mut acc, mut square) = (1i64, base);
    while exp > 0 {
        if exp & 1 == 1 {
            acc = acc.wrapping_mul(square);
        }
        square = square.wrapping_mul(square);
        exp >>= 1;
    }
    Ok(acc)
}

fn binary(op: BinaryOp, a: i64, b: i64) -> Expanded<i64> {
    let truth = |t: bool| Ok(i64::from(t));
    match op {
        BinaryOp::Comma => Ok(b),
        BinaryOp::Or => truth(a != 0 || b != 0),
        BinaryOp::And => truth(a != 0 && b != 0),
        BinaryOp::BitOr => Ok(a | b),
        BinaryOp::BitXor => Ok(a ^ b),
        BinaryOp::BitAnd => Ok(a & b),
        BinaryOp::Eq => truth(a == b),
        BinaryOp::Ne => truth(a != b),
        BinaryOp::Lt => truth(a < b),
        BinaryOp::Le => truth(a <= b),
        BinaryOp::Gt => truth(a > b),
        BinaryOp::Ge => truth(a >= b),
        BinaryOp::Shl => Ok(a.wrapping_shl(b as u32)),
        BinaryOp::Shr => Ok(a.wrapping_shr(b as u32)),
        BinaryOp::Add => Ok(a.wrapping_add(b)),
        BinaryOp::Sub => Ok(a.wrapping_sub(b)),
        BinaryOp::Mul => Ok(a.wrapping_mul(b)),
        BinaryOp::Div if b == 0 => Err(error("E_ARITH", "division by 0")),
        BinaryOp::Div => Ok(a.wrapping_div(b)),
        BinaryOp::Rem if b == 0 => Err(error("E_ARITH", "division by 0")),
        BinaryOp::Rem => Ok(a.wrapping_rem(b)),
        BinaryOp::Pow => pow(a, b),
    }
}

impl Expander<'_> {
    pub fn arith(&mut self, expr: &Arith) -> Expanded<i64> {
        match expr {
            Arith::Number(n) => Ok(*n),
            Arith::Var(name) => {
                let text = self
                    .session
                    .vars
                    .get_scalar(name.as_str())
                    .map(str::to_string);
                self.value_text(text)
            }
            Arith::Element { name, index } => {
                let key = self.arith_key(name, index)?;
                let text = match self.session.vars.get(name.as_str()).map(|v| &v.value) {
                    Some(VarValue::Indexed(m)) => match &key {
                        Key::Index(i) => m.get(i).cloned(),
                        Key::Text(_) => None,
                    },
                    Some(VarValue::Assoc(m)) => match &key {
                        Key::Text(k) => m.get(k).cloned(),
                        Key::Index(_) => None,
                    },
                    Some(VarValue::Scalar(s)) => (key == Key::Index(0)).then(|| s.clone()),
                    _ => None,
                };
                self.value_text(text)
            }
            Arith::Param(p) => {
                let text = self.param_text(p)?;
                self.arith_text(&text)
            }
            Arith::CommandSubst(body) => {
                let text = self.command_subst(body)?;
                self.arith_text(&text)
            }
            Arith::Expand(word) => {
                let text = self.string(word)?;
                self.arith_text(&text)
            }
            Arith::Unary(op, operand) => {
                let v = self.arith(operand)?;
                Ok(match op {
                    UnaryOp::Plus => v,
                    UnaryOp::Minus => v.wrapping_neg(),
                    UnaryOp::Not => i64::from(v == 0),
                    UnaryOp::BitNot => !v,
                })
            }
            Arith::Binary(BinaryOp::And, a, b) => {
                Ok(i64::from(self.arith(a)? != 0 && self.arith(b)? != 0))
            }
            Arith::Binary(BinaryOp::Or, a, b) => {
                Ok(i64::from(self.arith(a)? != 0 || self.arith(b)? != 0))
            }
            Arith::Binary(op, a, b) => {
                let a = self.arith(a)?;
                let b = self.arith(b)?;
                binary(*op, a, b)
            }
            Arith::Ternary(cond, yes, no) => {
                if self.arith(cond)? != 0 {
                    self.arith(yes)
                } else {
                    self.arith(no)
                }
            }
            Arith::Assign { op, target, value } => {
                let rhs = self.arith(value)?;
                let new = match op {
                    Some(op) => {
                        let current = self.arith(target)?;
                        binary(*op, current, rhs)?
                    }
                    None => rhs,
                };
                self.store(target, new)?;
                Ok(new)
            }
            Arith::Step {
                increment,
                prefix,
                target,
            } => {
                let old = self.arith(target)?;
                let new = if *increment {
                    old.wrapping_add(1)
                } else {
                    old.wrapping_sub(1)
                };
                self.store(target, new)?;
                Ok(if *prefix { new } else { old })
            }
        }
    }

    fn value_text(&mut self, text: Option<String>) -> Expanded<i64> {
        match text {
            Some(text) => self.arith_text(&text),
            None => Ok(0),
        }
    }

    fn arith_key(&mut self, name: &Name, index: &Arith) -> Expanded<Key> {
        if matches!(
            self.session.vars.get(name.as_str()).map(|v| &v.value),
            Some(VarValue::Assoc(_))
        ) {
            let text = match index {
                Arith::Var(n) => n.to_string(),
                other => self.arith(other)?.to_string(),
            };
            return Ok(Key::Text(text));
        }
        let n = self.arith(index)?;
        self.session
            .vars
            .resolve_index(name.as_str(), n)
            .map(Key::Index)
            .ok_or_else(|| error("E_SUBSCRIPT", format!("{name}: bad array subscript")))
    }

    fn store(&mut self, target: &Arith, value: i64) -> Expanded<()> {
        if !self.has_effects() {
            return Ok(());
        }
        match target {
            Arith::Var(name) => self.assign_scalar(name, value.to_string(), false),
            Arith::Element { name, index } => {
                let key = self.arith_key(name, index)?;
                self.session
                    .vars
                    .set_element(name, key, value.to_string(), false)?;
                Ok(())
            }
            _ => Err(error("E_ARITH", "assignment needs a variable on the left")),
        }
    }

    pub fn arith_text(&mut self, text: &str) -> Expanded<i64> {
        let text = text.trim();
        if text.is_empty() {
            return Ok(0);
        }
        if let Some(n) = parse_int(text) {
            return Ok(n);
        }
        if self.depth >= MAX_DEPTH {
            return Err(error(
                "E_ARITH",
                format!("{text}: expression recursion level exceeded"),
            ));
        }
        let expr = Parser::new(text).parse()?;
        self.depth += 1;
        let result = self.arith(&expr);
        self.depth -= 1;
        result
    }
}

struct Parser<'a> {
    text: &'a str,
    chars: Vec<char>,
    pos: usize,
}

const ASSIGN_OPS: [(&str, Option<BinaryOp>); 11] = [
    ("<<=", Some(BinaryOp::Shl)),
    (">>=", Some(BinaryOp::Shr)),
    ("+=", Some(BinaryOp::Add)),
    ("-=", Some(BinaryOp::Sub)),
    ("*=", Some(BinaryOp::Mul)),
    ("/=", Some(BinaryOp::Div)),
    ("%=", Some(BinaryOp::Rem)),
    ("&=", Some(BinaryOp::BitAnd)),
    ("^=", Some(BinaryOp::BitXor)),
    ("|=", Some(BinaryOp::BitOr)),
    ("=", None),
];

const LEVELS: [&[(&str, BinaryOp)]; 10] = [
    &[("||", BinaryOp::Or)],
    &[("&&", BinaryOp::And)],
    &[("|", BinaryOp::BitOr)],
    &[("^", BinaryOp::BitXor)],
    &[("&", BinaryOp::BitAnd)],
    &[("==", BinaryOp::Eq), ("!=", BinaryOp::Ne)],
    &[
        ("<=", BinaryOp::Le),
        (">=", BinaryOp::Ge),
        ("<", BinaryOp::Lt),
        (">", BinaryOp::Gt),
    ],
    &[("<<", BinaryOp::Shl), (">>", BinaryOp::Shr)],
    &[("+", BinaryOp::Add), ("-", BinaryOp::Sub)],
    &[
        ("*", BinaryOp::Mul),
        ("/", BinaryOp::Div),
        ("%", BinaryOp::Rem),
    ],
];

fn extends(op: &str, next: Option<char>) -> bool {
    match (op, next) {
        (_, None) | ("||" | "&&" | "<=" | ">=" | "==" | "!=", _) => false,
        ("<<" | ">>", Some(c)) => c == '=',
        (_, Some('=')) => true,
        (op, Some(c)) => matches!(op, "|" | "&" | "<" | ">" | "+" | "-" | "*") && op.starts_with(c),
    }
}

impl<'a> Parser<'a> {
    fn new(text: &'a str) -> Self {
        Self {
            text,
            chars: text.chars().collect(),
            pos: 0,
        }
    }

    fn fail<T>(&self) -> Expanded<T> {
        Err(error(
            "E_ARITH",
            format!("{}: syntax error in expression", self.text),
        ))
    }

    fn parse(mut self) -> Expanded<Arith> {
        let expr = self.comma()?;
        self.skip();
        if self.pos < self.chars.len() {
            return self.fail();
        }
        Ok(expr)
    }

    fn skip(&mut self) {
        while self.chars.get(self.pos).is_some_and(|c| c.is_whitespace()) {
            self.pos += 1;
        }
    }

    fn eat(&mut self, op: &str) -> bool {
        self.skip();
        let n = op.chars().count();
        let matches = self.chars.len() >= self.pos + n
            && self.chars[self.pos..self.pos + n]
                .iter()
                .copied()
                .eq(op.chars());
        if matches {
            self.pos += n;
        }
        matches
    }

    fn peek_is(&mut self, op: &str) -> bool {
        let at = self.pos;
        let found = self.eat(op);
        self.pos = at;
        found
    }

    fn comma(&mut self) -> Expanded<Arith> {
        let mut left = self.assign()?;
        while self.eat(",") {
            let right = self.assign()?;
            left = Arith::Binary(BinaryOp::Comma, Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    fn assign(&mut self) -> Expanded<Arith> {
        let left = self.ternary()?;
        if matches!(left, Arith::Var(_) | Arith::Element { .. }) {
            for (spelling, op) in ASSIGN_OPS {
                let at = self.pos;
                if self.eat(spelling) && !(spelling == "=" && self.peek_is("=")) {
                    let value = self.assign()?;
                    return Ok(Arith::Assign {
                        op,
                        target: Box::new(left),
                        value: Box::new(value),
                    });
                }
                self.pos = at;
            }
        }
        Ok(left)
    }

    fn ternary(&mut self) -> Expanded<Arith> {
        let cond = self.level(0)?;
        if !self.eat("?") {
            return Ok(cond);
        }
        let yes = self.assign()?;
        if !self.eat(":") {
            return self.fail();
        }
        let no = self.ternary()?;
        Ok(Arith::Ternary(Box::new(cond), Box::new(yes), Box::new(no)))
    }

    fn eat_binary(&mut self, op: &str) -> bool {
        let at = self.pos;
        if self.eat(op) && !extends(op, self.chars.get(self.pos).copied()) {
            return true;
        }
        self.pos = at;
        false
    }

    fn level(&mut self, index: usize) -> Expanded<Arith> {
        let Some(ops) = LEVELS.get(index) else {
            return self.power();
        };
        let mut left = self.level(index + 1)?;
        'again: loop {
            for &(spelling, op) in *ops {
                if self.eat_binary(spelling) {
                    let right = self.level(index + 1)?;
                    left = Arith::Binary(op, Box::new(left), Box::new(right));
                    continue 'again;
                }
            }
            return Ok(left);
        }
    }

    fn power(&mut self) -> Expanded<Arith> {
        let base = self.unary()?;
        if self.eat("**") {
            let exponent = self.power()?;
            return Ok(Arith::Binary(
                BinaryOp::Pow,
                Box::new(base),
                Box::new(exponent),
            ));
        }
        Ok(base)
    }

    fn unary(&mut self) -> Expanded<Arith> {
        for (spelling, increment) in [("++", true), ("--", false)] {
            if self.eat(spelling) {
                let target = self.unary()?;
                return self.step(target, increment, true);
            }
        }
        for (spelling, op) in [
            ("!", UnaryOp::Not),
            ("~", UnaryOp::BitNot),
            ("+", UnaryOp::Plus),
            ("-", UnaryOp::Minus),
        ] {
            if self.eat(spelling) {
                let operand = self.unary()?;
                return Ok(Arith::Unary(op, Box::new(operand)));
            }
        }
        let primary = self.primary()?;
        for (spelling, increment) in [("++", true), ("--", false)] {
            if matches!(primary, Arith::Var(_) | Arith::Element { .. }) && self.eat(spelling) {
                return self.step(primary, increment, false);
            }
        }
        Ok(primary)
    }

    fn step(&self, target: Arith, increment: bool, prefix: bool) -> Expanded<Arith> {
        if !matches!(target, Arith::Var(_) | Arith::Element { .. }) {
            return self.fail();
        }
        Ok(Arith::Step {
            increment,
            prefix,
            target: Box::new(target),
        })
    }

    fn primary(&mut self) -> Expanded<Arith> {
        self.skip();
        let Some(&c) = self.chars.get(self.pos) else {
            return self.fail();
        };
        if c == '(' {
            self.pos += 1;
            let inner = self.comma()?;
            return if self.eat(")") {
                Ok(inner)
            } else {
                self.fail()
            };
        }
        let start = self.pos;
        if c.is_ascii_digit() {
            while self
                .chars
                .get(self.pos)
                .is_some_and(|c| c.is_ascii_alphanumeric() || matches!(c, '#' | '@' | '_'))
            {
                self.pos += 1;
            }
            let word: String = self.chars[start..self.pos].iter().collect();
            return parse_int(&word)
                .map(Arith::Number)
                .map_or_else(|| self.fail(), Ok);
        }
        if c == '_' || c.is_ascii_alphabetic() {
            while self
                .chars
                .get(self.pos)
                .is_some_and(|c| c.is_ascii_alphanumeric() || *c == '_')
            {
                self.pos += 1;
            }
            let word: String = self.chars[start..self.pos].iter().collect();
            let Some(name) = Name::parse(&word) else {
                return self.fail();
            };
            if self.eat("[") {
                let index = self.comma()?;
                if !self.eat("]") {
                    return self.fail();
                }
                return Ok(Arith::Element {
                    name,
                    index: Box::new(index),
                });
            }
            return Ok(Arith::Var(name));
        }
        self.fail()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn integer_literals_follow_bash() {
        assert_eq!(parse_int("0x1F"), Some(31));
        assert_eq!(parse_int("017"), Some(15));
        assert_eq!(parse_int("2#101"), Some(5));
        assert_eq!(parse_int("64#zZ"), Some(35 * 64 + 61));
        assert_eq!(parse_int("08"), None);
        assert_eq!(parse_int("12x"), None);
    }

    #[test]
    fn power_wraps_and_rejects_negative_exponents() {
        assert_eq!(pow(2, 63).ok(), Some(i64::MIN));
        assert_eq!(pow(3, 0).ok(), Some(1));
        assert!(pow(2, -1).is_err());
    }
}
