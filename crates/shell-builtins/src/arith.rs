use shell_kernel::{Key, VarValue};
use shell_syntax::ast::{Arith, BinaryOp, Name, UnaryOp};
use shell_syntax::parse_arith;
use shell_value::StructuredDiagnostic;

use crate::expand::{ExpandError, Expanded, Expander, error};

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
        let digits = text.strip_prefix(['+', '-']).unwrap_or(text);
        if let Ok(n) = text.parse::<i64>()
            && (digits.len() == 1 || !digits.starts_with('0'))
        {
            return Ok(n);
        }
        if self.depth >= MAX_DEPTH {
            return Err(error(
                "E_ARITH",
                format!("{text}: expression recursion level exceeded"),
            ));
        }
        let expr = parse_arith(text).map_err(|e| {
            ExpandError::from(StructuredDiagnostic::new(e.code, e.message, None, e.hint))
        })?;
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
