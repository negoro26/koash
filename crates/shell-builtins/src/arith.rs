use shell_kernel::Key;
use shell_kernel::io::decimal;
use shell_syntax::ast::{Arith, BinaryOp, Name, UnaryOp};
use shell_syntax::parse_arith;
use shell_value::{Code, StructuredDiagnostic};

use crate::expand::{ExpandError, Expanded, Expander, Failure, unbound};

const MAX_DEPTH: u32 = 64;

pub(crate) fn parse_int(text: &str) -> Option<i64> {
    match parse_arith(text.trim()).ok()? {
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
        diag: StructuredDiagnostic::new(Code::Arith, message, None, None),
        failure: Failure::Line,
    }
}

pub(crate) fn plain(mut err: ExpandError) -> ExpandError {
    if matches!(err.failure, Failure::Line) {
        err.failure = Failure::Plain;
    }
    err
}

fn plain_int(text: &str) -> Option<i64> {
    let text = text.trim();
    let digits = text.strip_prefix(['+', '-']).unwrap_or(text);
    let n = text.parse::<i64>().ok()?;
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

    fn operand(&mut self, expr: &Arith, root: bool) -> Expanded<i64> {
        match expr {
            Arith::Number(n) => Ok(*n),
            Arith::Var(name) => {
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
            Arith::Unary(op, operand) => {
                let v = self.operand(operand, false)?;
                Ok(match op {
                    UnaryOp::Plus => v,
                    UnaryOp::Minus => v.wrapping_neg(),
                    UnaryOp::Not => i64::from(v == 0),
                    UnaryOp::BitNot => !v,
                })
            }
            Arith::Binary(BinaryOp::And, a, b) => Ok(i64::from(
                self.operand(a, false)? != 0 && self.operand(b, false)? != 0,
            )),
            Arith::Binary(BinaryOp::Or, a, b) => Ok(i64::from(
                self.operand(a, false)? != 0 || self.operand(b, false)? != 0,
            )),
            Arith::Binary(op, a, b) => {
                let a = self.operand(a, false)?;
                let b = self.operand(b, false)?;
                binary(*op, a, b)
            }
            Arith::Ternary(cond, yes, no) => {
                let branch = if self.operand(cond, false)? != 0 {
                    yes
                } else {
                    no
                };
                self.operand(branch, false)
            }
            Arith::Assign { op, target, value } => {
                let current = op.map(|_| self.arith(target)).transpose()?;
                let rhs = self.operand(value, false)?;
                let new = match (op, current) {
                    (Some(op), Some(current)) => binary(*op, current, rhs)?,
                    _ => rhs,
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

    pub(crate) fn run_effects(&mut self, effects: Option<&Arith>) -> Expanded<()> {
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

    fn arith_key(&mut self, name: &Name, index: &Arith) -> Expanded<Key> {
        if self.is_assoc(name) {
            let text = match index {
                Arith::Var(n) => n.to_string(),
                other => self.arith(other)?.to_string(),
            };
            return Ok(Key::Text(text));
        }
        let n = self.arith(index)?;
        self.index_key(name, n)
    }

    fn store(&mut self, target: &Arith, value: i64) -> Expanded<()> {
        if !self.has_effects() {
            return Ok(());
        }
        match target {
            Arith::Var(name) => {
                self.assign_scalar(name, decimal(value, &mut [0; 20]).to_owned(), false)
            }
            Arith::Element { name, index } => {
                let key = self.arith_key(name, index)?;
                self.session.vars.set_element(
                    name,
                    key,
                    decimal(value, &mut [0; 20]).to_owned(),
                    false,
                )?;
                Ok(())
            }
            _ => Err(fail("assignment needs a variable on the left")),
        }
    }

    pub fn arith_text(&mut self, text: &str) -> Expanded<i64> {
        let text = text.trim();
        if let Some(n) = plain_int(text) {
            return Ok(n);
        }
        if self.depth >= MAX_DEPTH {
            return Err(fail(format!("{text}: expression recursion level exceeded")));
        }
        let expr = match parse_arith(text) {
            Ok(expr) => expr,
            Err(err) => {
                self.run_effects(err.effects.as_deref())?;
                return Err(ExpandError {
                    diag: StructuredDiagnostic::new(err.code, err.message, None, err.hint),
                    failure: Failure::Line,
                });
            }
        };
        self.depth += 1;
        let result = self.arith(&expr);
        self.depth -= 1;
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn power_wraps_and_rejects_negative_exponents() {
        assert_eq!(pow(2, 63).ok(), Some(i64::MIN));
        assert_eq!(pow(3, 0).ok(), Some(1));
        assert!(pow(2, -1).is_err());
    }
}
