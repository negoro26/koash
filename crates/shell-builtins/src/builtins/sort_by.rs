use std::borrow::Cow;
use std::cmp::{Ordering, Reverse};

use shell_core::Session;
use shell_core::value::{Datum, Value};

use super::common::{find_column, usage_error};
use crate::builtin;
use shell_core::exec::args::Args;
use shell_core::exec::builtin::{Flag, InputMode, Run, Signature};

static SIGNATURE: Signature = Signature {
    name: "sort-by",
    aliases: &["sort_by"],
    description: "Sort structured records by column",
    flags: &[Flag::switch('r', "desc", "sort in descending order")],
    input: InputMode::Table,
    strict_options: true,
    ..Signature::BASE
};

builtin!(SortBy, &SIGNATURE, run);

pub(super) fn sorts_only(args: &[String], columns: &[&str]) -> bool {
    Args::parse(&SIGNATURE, args)
        .is_ok_and(|a| matches!(a.operands.as_slice(), [col] if columns.contains(col)))
}

fn run(_session: &mut Session, args: &[String], input: Value) -> Run {
    let args = Args::parse(&SIGNATURE, args)?;
    let desc = args.has("desc");
    let col = match args.operands.as_slice() {
        [col] => (*col).to_string(),
        operands => {
            let problem = if operands.is_empty() {
                "sort-by requires a column name"
            } else {
                "sort-by takes one column name"
            };
            return Err(usage_error(problem, "sort-by [--desc] <column>"));
        }
    };
    let mut batch = input.into_batch();
    let Some(col_idx) = find_column(&batch, &col)? else {
        return Ok(Value::from_batch(batch));
    };
    let order = if desc {
        batch.order_by(|row| Reverse(SortKey::of(row.get(col_idx))))
    } else {
        batch.order_by(|row| SortKey::of(row.get(col_idx)))
    };
    batch.take_rows(order);
    Ok(Value::from_batch(batch))
}

struct SortKey<'a> {
    num: Option<f64>,
    text: Cow<'a, str>,
}

impl<'a> SortKey<'a> {
    fn of(cell: Datum<'a>) -> Self {
        let text = match cell {
            Datum::Time(time) => Cow::Owned(time.to_string()),
            Datum::Mode(mode) => Cow::Owned(mode.to_string()),
            _ => Cow::Borrowed(cell.as_str().unwrap_or("")),
        };
        Self {
            num: cell.as_f64(),
            text,
        }
    }
}

impl Ord for SortKey<'_> {
    fn cmp(&self, other: &Self) -> Ordering {
        match (self.num, other.num) {
            (Some(a), Some(b)) => a.partial_cmp(&b).unwrap_or(Ordering::Equal),
            _ => self.text.cmp(&other.text),
        }
    }
}

impl PartialOrd for SortKey<'_> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl PartialEq for SortKey<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for SortKey<'_> {}
