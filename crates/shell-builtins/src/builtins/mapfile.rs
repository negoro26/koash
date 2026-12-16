use std::collections::BTreeMap;

use shell_kernel::{Endpoint, Session, VarValue, Variable};
use shell_syntax::ast::Name;
use shell_value::{StructuredDiagnostic, Value};

use super::fs_ops::fail;
use super::read::{ScanEnd, Source, open_source, scan_record};
use crate::args::Args;
use crate::builtin::{Builtin, Flag, InputMode, Placement, Signature, TxPolicy};

pub(super) struct Mapfile;

static SIGNATURE: Signature = Signature {
    name: "mapfile",
    aliases: &["readarray"],
    description: "Read input records into an array variable",
    flags: &[
        Flag::switch('t', "trim", "strip the delimiter from each record"),
        Flag::valued(
            'd',
            "delim",
            "end each record at the first character of DELIM",
        ),
        Flag::valued('n', "count", "store at most COUNT records"),
        Flag::valued('s', "skip", "skip the first SKIP records"),
    ],
    columns: &[],
    input: InputMode::None,
    placement: Placement::Any,
    tx: TxPolicy::Skip,
    strict_options: true,
};

impl Builtin for Mapfile {
    fn signature(&self) -> &'static Signature {
        &SIGNATURE
    }

    fn run(
        &self,
        session: &mut Session,
        args: &[String],
        input: Value,
    ) -> Result<Value, StructuredDiagnostic> {
        let args = Args::parse(&SIGNATURE, args)?;
        let trim = args.has("trim");
        let name_word = args.operands.first().copied().unwrap_or("MAPFILE");
        let name = match Name::parse(name_word) {
            Some(name) => name,
            None => {
                fail(
                    session,
                    "E_MAPFILE",
                    format!("mapfile: `{name_word}': not a valid identifier"),
                );
                return Ok(Value::Empty);
            }
        };
        if matches!(
            session.vars.get(name_word),
            Some(Variable {
                value: VarValue::Assoc(_),
                ..
            })
        ) {
            fail(
                session,
                "E_MAPFILE",
                format!("mapfile: {name_word}: not an indexed array"),
            );
            return Ok(Value::Empty);
        }
        let count = match args.value("count") {
            None => None,
            Some(v) => match v.parse::<usize>() {
                Ok(0) => None,
                Ok(n) => Some(n),
                Err(_) => {
                    fail(
                        session,
                        "E_MAPFILE",
                        format!("mapfile: {v}: invalid line count"),
                    );
                    return Ok(Value::Empty);
                }
            },
        };
        let skip = match args.value("skip") {
            None => 0,
            Some(v) => match v.parse::<usize>() {
                Ok(n) => n,
                Err(_) => {
                    fail(
                        session,
                        "E_MAPFILE",
                        format!("mapfile: {v}: invalid skip count"),
                    );
                    return Ok(Value::Empty);
                }
            },
        };
        let delim = match args.value("delim") {
            None => Some(b'\n'),
            Some(d) => d.bytes().next(),
        };

        let stdin = std::io::stdin();
        let endpoint = session.fds.get(0).cloned().unwrap_or(Endpoint::Closed);
        let owned = match input {
            Value::Empty => None,
            other => Some(other.into_text_bytes()),
        };
        let mut source = match &owned {
            Some(bytes) => Source::Slice(bytes, 0),
            None => open_source(&endpoint, &stdin).unwrap_or(Source::Dead),
        };

        let mut records: Vec<String> = Vec::new();
        let mut stored = 0usize;
        let mut skipped = 0usize;
        loop {
            if count.is_some_and(|c| stored >= c) {
                break;
            }
            let record = match scan_record(&mut source, delim, None, true) {
                Ok(record) => record,
                Err(_) => break,
            };
            let eof = record.end == ScanEnd::Eof;
            let mut bytes = record.bytes;
            if eof && bytes.is_empty() {
                break;
            }
            if trim && delim.is_some_and(|d| bytes.last() == Some(&d)) {
                bytes.pop();
            }
            if skipped < skip {
                skipped += 1;
                continue;
            }
            records.push(String::from_utf8_lossy(&bytes).into_owned());
            stored += 1;
        }
        let _ = source.rewind();

        let map: BTreeMap<u64, String> = records
            .into_iter()
            .enumerate()
            .map(|(i, r)| (i as u64, r))
            .collect();
        if let Err(err) = session.vars.assign(&name, VarValue::Indexed(map)) {
            fail(session, "E_MAPFILE", err.to_string());
        }
        Ok(Value::Empty)
    }
}
