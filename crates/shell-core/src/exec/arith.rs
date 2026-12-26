use crate::Key;
use crate::state::io::decimal;
use crate::value::{Code, StructuredDiagnostic};
use shell_syntax::ast::{Arith, ArithPiece, BinaryOp, Index, Name, UnaryOp, WordPart};
use shell_syntax::parse_expanded_arith;

use super::diagnostics::diag;
use super::expand::{ExpandError, Expanded, Expander, Failure, unbound};
use super::xtrace;

const MAX_DEPTH: u32 = 64;
const TEXT_COST: u32 = 3;
const OPERAND_COST: u32 = 2;

pub fn parse_int(text: &str) -> Option<i64> {
    match parse_expanded_arith(text.trim()).ok()? {
        Arith::Number(n) => Some(n),
        Arith::Unary(UnaryOp::Minus, operand) => match *operand {
            Arith::Number(n) => Some(n.wrapping_neg()),
            _ => None,
        },
        _ => None,
    }
}

fn fail(message: impl Into<String>) -> ExpandError {
    ExpandError {
        diag: diag(Code::Arith, message),
        failure: Failure::Line,
    }
}

pub fn plain(mut err: ExpandError) -> ExpandError {
    if matches!(err.failure, Failure::Line) {
        err.failure = Failure::Plain;
    }
    err
}

fn plain_int(text: &str) -> Option<i64> {
    let (n, text) = match text.parse::<i64>() {
        Ok(n) => (n, text),
        Err(_) => (text.trim().parse().ok()?, text.trim()),
    };
    let digits = text.strip_prefix(['+', '-']).unwrap_or(text);
    (digits.len() == 1 || !digits.starts_with('0')).then_some(n)
}

fn pow(base: i64, exponent: i64) -> Expanded<i64> {
    let Ok(mut exp) = u64::try_from(exponent) else {
        return Err(fail("exponent less than 0"));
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

struct Place<'e> {
    name: &'e Name,
    key: Option<Key>,
}

fn is_escaped(part: &WordPart) -> bool {
    matches!(part, WordPart::Escaped { .. })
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
        BinaryOp::Div if b == 0 => Err(fail("division by 0")),
        BinaryOp::Div => Ok(a.wrapping_div(b)),
        BinaryOp::Rem if b == 0 => Err(fail("division by 0")),
        BinaryOp::Rem => Ok(a.wrapping_rem(b)),
        BinaryOp::Pow => pow(a, b),
    }
}

impl Expander<'_> {
    pub fn arith(&mut self, expr: &Arith) -> Expanded<i64> {
        self.operand(expr, true)
    }

    pub fn arith_command(&mut self, expr: &Arith) -> Expanded<i64> {
        self.arith(expr).map_err(plain)
    }

    #[cold]
    #[inline(never)]
    pub(super) fn arith_traced(&mut self, expr: &Arith, written: &str) -> Expanded<i64> {
        if let Arith::Source(pieces) = expr {
            let text = self.source_text(pieces)?;
            let gap = &written[written.trim_end().len()..];
            let shown = format!("(( {}{gap} ))", text.trim_end());
            xtrace::line(self.session, self.ctx, &shown);
            return self.expanded_text(&text, true).map_err(plain);
        }
        xtrace::line(self.session, self.ctx, &format!("(( {written} ))"));
        self.arith_command(expr)
    }

    fn operand(&mut self, expr: &Arith, root: bool) -> Expanded<i64> {
        match expr {
            Arith::Number(n) => Ok(*n),
            Arith::Var(name) => self.variable(name),
            _ => self.deeper(OPERAND_COST, |e| e.compute(expr, root)),
        }
    }

    fn compute(&mut self, expr: &Arith, root: bool) -> Expanded<i64> {
        match expr {
            Arith::Number(_) | Arith::Var(_) => self.operand(expr, root),
            Arith::Element { name, index } => {
                let key = self.arith_key(name, index);
                let Some(key) = self.readable(key)? else {
                    return Ok(0);
                };
                let text = self.element(name.as_str(), &key);
                self.value_text(text)
            }
            Arith::Param(p) => {
                let text = self.param_text(p)?;
                self.expanded_text(&text, root)
            }
            Arith::CommandSubst(body) => {
                let text = self.command_subst(body)?;
                self.expanded_text(&text, root)
            }
            Arith::Expand(word) => {
                let text = self.string(word)?;
                self.expanded_text(&text, root)
            }
            Arith::Source(pieces) => {
                let text = self.source_text(pieces)?;
                self.expanded_text(&text, root)
            }
            Arith::Unary(op, operand) => {
                let v = self.operand(operand, false)?;
                Ok(match op {
                    UnaryOp::Plus => v,
                    UnaryOp::Minus => v.wrapping_neg(),
                    UnaryOp::Not => i64::from(v == 0),
                    UnaryOp::BitNot => !v,
                })
            }
            Arith::Binary(first, rest) => {
                let mut value = self.operand(first, false)?;
                for (op, operand) in rest {
                    value = match op {
                        BinaryOp::And => {
                            i64::from(value != 0 && self.operand(operand, false)? != 0)
                        }
                        BinaryOp::Or => i64::from(value != 0 || self.operand(operand, false)? != 0),
                        op => binary(*op, value, self.operand(operand, false)?)?,
                    };
                }
                Ok(value)
            }
            Arith::Ternary(arms, other) => {
                for (cond, yes) in arms {
                    if self.operand(cond, false)? != 0 {
                        return self.operand(yes, false);
                    }
                }
                self.operand(other, false)
            }
            Arith::Assign {
                op: None,
                target,
                value,
            } => {
                let new = self.operand(value, false)?;
                let place = self.place(target)?;
                self.store(place, new)?;
                Ok(new)
            }
            Arith::Assign {
                op: Some(op),
                target,
                value,
            } => {
                let place = self.place(target)?;
                let current = self.load(&place)?;
                let new = binary(*op, current, self.operand(value, false)?)?;
                self.store(place, new)?;
                Ok(new)
            }
            Arith::Step {
                increment,
                prefix,
                target,
            } => {
                let place = self.place(target)?;
                let old = self.load(&place)?;
                let new = if *increment {
                    old.wrapping_add(1)
                } else {
                    old.wrapping_sub(1)
                };
                self.store(place, new)?;
                Ok(if *prefix { new } else { old })
            }
        }
    }

    fn variable(&mut self, name: &Name) -> Expanded<i64> {
        let text = self
            .session
            .vars
            .scalar(name.as_str(), &self.session.options);
        if let Some(n) = text.as_deref().and_then(plain_int) {
            return Ok(n);
        }
        if text.is_none() && self.session.options.nounset {
            return Err(unbound(name.to_string()));
        }
        let text = text.map(std::borrow::Cow::into_owned);
        self.value_text(text)
    }

    fn place<'e>(&mut self, target: &'e Arith) -> Expanded<Place<'e>> {
        match target {
            Arith::Var(name) => Ok(Place { name, key: None }),
            Arith::Element { name, index } => Ok(Place {
                name,
                key: Some(self.arith_key(name, index)?),
            }),
            _ => Err(fail("assignment needs a variable on the left")),
        }
    }

    fn load(&mut self, place: &Place<'_>) -> Expanded<i64> {
        let text = match &place.key {
            None => return self.variable(place.name),
            Some(key) => self.element(place.name.as_str(), key),
        };
        self.value_text(text)
    }

    pub fn run_effects(&mut self, effects: Option<&Arith>) -> Expanded<()> {
        effects.map_or(Ok(()), |effects| self.arith(effects).map(drop))
    }

    fn expanded_text(&mut self, text: &str, root: bool) -> Expanded<i64> {
        if !root && text.trim().is_empty() {
            return Err(fail("operand expected"));
        }
        self.arith_text(text)
    }

    fn value_text(&mut self, text: Option<String>) -> Expanded<i64> {
        match text {
            Some(text) => self.arith_text(&text),
            None => Ok(0),
        }
    }

    fn source_text(&mut self, pieces: &[ArithPiece]) -> Expanded<String> {
        let mut text = String::new();
        for piece in pieces {
            match piece {
                ArithPiece::Text(word) => text.push_str(&self.string(word)?),
                ArithPiece::Subscript(word) => {
                    text.push('[');
                    for c in self.string(word)?.chars() {
                        if "\\$`\"'[]()~".contains(c) {
                            text.push('\\');
                        }
                        text.push(c);
                    }
                    text.push(']');
                }
            }
        }
        Ok(text)
    }

    fn arith_key(&mut self, name: &Name, index: &Index) -> Expanded<Key> {
        if self.is_assoc(name) {
            return Ok(Key::Text(self.string(&index.key)?));
        }
        let n = match &index.number {
            Some(number) => self.arith(number)?,
            None if index.key.parts.iter().any(is_escaped) => {
                return Err(fail(format!("{name}: bad array subscript")));
            }
            None => {
                let text = self.string(&index.key)?;
                self.arith_text(&text)?
            }
        };
        self.index_key(name, n)
    }

    fn store(&mut self, place: Place<'_>, value: i64) -> Expanded<()> {
        if !self.has_effects() {
            return Ok(());
        }
        let mut digits = [0; 20];
        let text = decimal(value, &mut digits);
        let vars = &mut self.session.vars;
        match place.key {
            None => vars.set_scalar_str(place.name, text)?,
            Some(key) => vars.set_element(place.name, key, text.to_owned(), false)?,
        }
        Ok(())
    }

    pub fn arith_text(&mut self, text: &str) -> Expanded<i64> {
        let text = text.trim();
        if let Some(n) = plain_int(text) {
            return Ok(n);
        }
        if self.depth >= MAX_DEPTH {
            return Err(fail(format!("{text}: expression recursion level exceeded")));
        }
        self.depth += 1;
        let result = self.deeper(TEXT_COST, |e| match parse_expanded_arith(text) {
            Ok(expr) => e.arith(&expr),
            Err(err) => e.run_effects(err.effects.as_deref()).and_then(|()| {
                Err(ExpandError {
                    diag: StructuredDiagnostic::new(err.code, err.message, None, err.hint),
                    failure: Failure::Line,
                })
            }),
        });
        self.depth -= 1;
        result
    }
}

#[cfg(test)]
#[path = "../../tests/unit/exec/arith.rs"]
mod tests;
