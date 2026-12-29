use shell_core::Session;
use shell_core::value::{Code, Datum, StructuredDiagnostic, Value};

use super::common::find_column;
use crate::builtin;
use shell_core::exec::builtin::{InputMode, Run, Signature};

static SIGNATURE: Signature = Signature {
    name: "where",
    description: "Filter structured records by predicate",
    input: InputMode::Table,
    ..Signature::BASE
};

#[derive(Clone, Copy)]
enum Cmp {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    Contains,
}

impl Cmp {
    fn parse(op: &str) -> Option<Self> {
        Some(match op {
            "==" | "=" => Self::Eq,
            "!=" => Self::Ne,
            "<" => Self::Lt,
            "<=" => Self::Le,
            ">" => Self::Gt,
            ">=" => Self::Ge,
            "=~" | "contains" => Self::Contains,
            _ => return None,
        })
    }

    fn holds<T: PartialOrd>(self, lhs: T, rhs: T) -> bool {
        match self {
            Self::Eq => lhs == rhs,
            Self::Ne => lhs != rhs,
            Self::Lt => lhs < rhs,
            Self::Le => lhs <= rhs,
            Self::Gt => lhs > rhs,
            Self::Ge => lhs >= rhs,
            Self::Contains => false,
        }
    }
}

builtin!(Where, &SIGNATURE, run);

struct Clause<'a> {
    field: &'a str,
    predicate: Predicate<'a>,
}

fn usage() -> StructuredDiagnostic {
    StructuredDiagnostic::new(
        Code::Args,
        "where requires `<field> <op> <value> [(and|or) <field> <op> <value>]*`",
        None,
        Some("example: ls | where size > 10kb and kind == file".to_string()),
    )
}

fn parse(args: &[String]) -> Result<Vec<Vec<Clause<'_>>>, StructuredDiagnostic> {
    if args.len() % 4 != 3 {
        return Err(usage());
    }
    let mut any: Vec<Vec<Clause<'_>>> = vec![Vec::new()];
    for (index, chunk) in args.chunks(4).enumerate() {
        if index > 0 {
            match args[index * 4 - 1].as_str() {
                "and" => {}
                "or" => any.push(Vec::new()),
                other => {
                    return Err(StructuredDiagnostic::new(
                        Code::Args,
                        format!("where: expected `and` or `or`, got `{other}`"),
                        None,
                        None,
                    ));
                }
            }
        }
        let [field, op, rhs, ..] = chunk else {
            return Err(usage());
        };
        let Some(cmp) = Cmp::parse(op) else {
            return Err(StructuredDiagnostic::new(
                Code::Args,
                format!("where: unknown operator `{op}`"),
                None,
                Some("operators: == != < <= > >= =~".to_string()),
            ));
        };
        let clause = Clause {
            field,
            predicate: Predicate::new(cmp, rhs),
        };
        if let Some(all) = any.last_mut() {
            all.push(clause);
        }
    }
    Ok(any)
}

pub(super) fn reads_only(args: &[String], columns: &[&str]) -> bool {
    parse(args).is_ok_and(|any| {
        any.iter()
            .flatten()
            .all(|clause| columns.contains(&clause.field))
    })
}

fn run(_session: &mut Session, args: &[String], input: Value) -> Run {
    let any = parse(args)?;
    let mut batch = input.into_batch();
    let columns: Vec<Vec<Option<usize>>> = any
        .iter()
        .map(|all| all.iter().map(|c| find_column(&batch, c.field)).collect())
        .collect::<Result<_, _>>()?;
    let mut scratch = String::new();
    for (clause, col) in any
        .iter()
        .zip(&columns)
        .flat_map(|(all, cols)| all.iter().zip(cols))
    {
        if let Some(col) = *col
            && clause.predicate.orders_by_text()
            && batch.rows().any(|row| row.get(col).as_f64().is_some())
        {
            return Err(StructuredDiagnostic::new(
                Code::Args,
                format!(
                    "`{}` holds numbers and `{}` is not one",
                    clause.field, clause.predicate.rhs_raw
                ),
                None,
                Some("example: ls | where size > 10kb".to_string()),
            ));
        }
    }
    batch.retain_rows(|row| {
        any.iter().zip(&columns).any(|(all, cols)| {
            all.iter().zip(cols).all(|(clause, col)| {
                col.is_some_and(|i| clause.predicate.matches(row.get(i), &mut scratch))
            })
        })
    });
    Ok(Value::from_batch(batch))
}

struct Predicate<'a> {
    cmp: Cmp,
    rhs_raw: &'a str,
    rhs_num: Option<f64>,
}

impl<'a> Predicate<'a> {
    fn new(cmp: Cmp, rhs_raw: &'a str) -> Self {
        Self {
            cmp,
            rhs_raw,
            rhs_num: parse_size_or_number(rhs_raw),
        }
    }

    fn orders_by_text(&self) -> bool {
        matches!(self.cmp, Cmp::Lt | Cmp::Le | Cmp::Gt | Cmp::Ge) && self.rhs_num.is_none()
    }

    fn matches(&self, lhs: Datum<'_>, scratch: &mut String) -> bool {
        if !matches!(self.cmp, Cmp::Contains)
            && let Some(lhs_num) = lhs.as_f64()
            && let Some(rhs_num) = self.rhs_num
        {
            return self.cmp.holds(lhs_num, rhs_num);
        }

        let lhs_str = lhs.text(scratch);
        match self.cmp {
            Cmp::Contains => lhs_str.contains(self.rhs_raw),
            _ => self.cmp.holds(lhs_str, self.rhs_raw),
        }
    }
}

fn parse_size_or_number(s: &str) -> Option<f64> {
    let lower = s.trim().to_ascii_lowercase();
    if let Ok(n) = lower.parse::<f64>() {
        return Some(n);
    }
    let suffixes = [
        ("gb", 1024.0 * 1024.0 * 1024.0),
        ("mb", 1024.0 * 1024.0),
        ("kb", 1024.0),
        ("b", 1.0),
    ];
    for (suf, mult) in suffixes {
        if let Some(num_part) = lower.strip_suffix(suf)
            && let Ok(n) = num_part.trim().parse::<f64>()
        {
            return Some(n * mult);
        }
    }
    None
}
