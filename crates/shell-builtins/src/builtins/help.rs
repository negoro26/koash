use shell_core::Session;
use shell_core::value::{Record, Rows, Value, record};

use super::BUILTINS;
use crate::simple;
use shell_core::exec::builtin::{Run, Signature, catalog, flag_spellings};

record! {
    struct HelpRow<'a> {
        command: &'a str,
        #[detail]
        flags: &'a str,
        columns: &'a str,
        description: &'a str,
    }
}

static SIGNATURE: Signature = Signature {
    name: "help",
    description: "Show builtin commands and flags; other options run the system command",
    columns: <HelpRow<'static> as Record>::COLUMNS,
    ..Signature::BASE
};

simple!(Help, &SIGNATURE, run_help);

fn run_help(_session: &mut Session, args: &[String]) -> Run {
    let filter = args.first().map(|s| s.as_str());
    let exact = filter.filter(|q| {
        catalog(&BUILTINS).any(|s| s.name.eq_ignore_ascii_case(q) || s.aliases.contains(q))
    });
    let mut rows = Rows::of::<HelpRow>(catalog(&BUILTINS).count());
    for schema in catalog(&BUILTINS) {
        if let Some(q) = exact {
            if !schema.name.eq_ignore_ascii_case(q) && !schema.aliases.contains(&q) {
                continue;
            }
        } else if let Some(q) = filter
            && !schema.name.contains(q)
            && !schema.description.contains(q)
        {
            continue;
        }
        rows.push(&HelpRow {
            command: schema.name,
            flags: &flag_spellings(schema.flags).join(" "),
            columns: &schema.column_names().collect::<Vec<_>>().join(", "),
            description: schema.description,
        });
    }
    Ok(Value::from_batch(rows.finish()))
}
