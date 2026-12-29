use std::cmp::Reverse;
use std::collections::HashMap;

use shell_core::Session;
use shell_core::value::{Record, RecordBatch, Rows, Value, record};

use super::common::{find_column, usage_error};
use crate::builtin;
use shell_core::exec::args::Args;
use shell_core::exec::builtin::{Flag, InputMode, Run, Signature};

record! {
    struct GroupRow<'a> {
        #[text] group: &'a str,
        count: u64,
    }
}

static SIGNATURE: Signature = Signature {
    name: "group-by",
    aliases: &["group_by"],
    description: "Group structured records by column and count each group",
    flags: &[Flag::switch('a', "asc", "sort groups by count ascending")],
    columns: <GroupRow<'static> as Record>::COLUMNS,
    input: InputMode::Table,
    strict_options: true,
    ..Signature::BASE
};

builtin!(GroupBy, &SIGNATURE, run);

fn run(_session: &mut Session, args: &[String], input: Value) -> Run {
    let parsed = Args::parse(&SIGNATURE, args)?;
    let asc = parsed.has("asc");
    let col = match parsed.operands.as_slice() {
        [col] => *col,
        _ => {
            return Err(usage_error(
                "group-by requires one column name",
                "group-by [--asc] <column>",
            ));
        }
    };

    let batch = input.into_batch();
    let Some(col_idx) = find_column(&batch, col)? else {
        return Ok(Value::from_batch(RecordBatch::empty()));
    };

    let mut counts: HashMap<String, u64> = HashMap::new();
    let mut scratch = String::new();
    for row in batch.rows() {
        let key = row.get(col_idx).text(&mut scratch);
        if let Some(entry) = counts.get_mut(key) {
            *entry += 1;
        } else {
            counts.insert(key.to_string(), 1);
        }
    }

    let mut groups: Vec<(String, u64)> = counts.into_iter().collect();
    if asc {
        groups.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
    } else {
        groups.sort_by(|a, b| Reverse(a.1).cmp(&Reverse(b.1)).then_with(|| a.0.cmp(&b.0)));
    }

    let mut rows = Rows::of::<GroupRow>(groups.len());
    for (group, count) in &groups {
        rows.push(&GroupRow {
            group: group.as_str(),
            count: *count,
        });
    }
    Ok(Value::from_batch(rows.finish_or_empty()))
}
