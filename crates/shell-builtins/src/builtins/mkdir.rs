use std::fs;
use std::path::Path;

use shell_core::Session;
use shell_core::value::{Code, Value};

use super::common::{resolve_path, usage_error, what_if};
use super::fs_ops::{fail, fail_io, writable};
use crate::builtin;
use shell_core::exec::args::Args;
use shell_core::exec::builtin::{Flag, Run, Signature};

static SIGNATURE: Signature = Signature {
    name: "mkdir",
    description: "Create directories",
    flags: &[
        Flag::switch(
            'p',
            "parents",
            "create missing parents; existing directories are fine",
        ),
        Flag::switch('v', "verbose", "say what was created"),
        Flag::long_switch(
            "what-if",
            "preview directories to create without modifying disk",
        ),
    ],
    strict_options: true,
    ..Signature::BASE
};

builtin!(Mkdir, &SIGNATURE, run);

fn run(session: &mut Session, args: &[String], _input: Value) -> Run {
    let args = Args::parse(&SIGNATURE, args)?;
    if args.operands.is_empty() {
        return Err(usage_error(
            "mkdir: missing operand",
            "mkdir [-pv] [--what-if] DIRECTORY...",
        ));
    }
    let parents = args.has("p");
    let verbose = args.has("v");
    if args.has("what-if") {
        let plan = args.operands.iter().map(|&operand| {
            let exists = fs::symlink_metadata(resolve_path(session, operand)).is_ok();
            let detail = match (exists, parents) {
                (true, true) => "already exists (ok with -p)",
                (true, false) => "error: file exists",
                (false, true) => "create directory and parents",
                (false, false) => "create directory",
            };
            ("mkdir", operand, detail.to_string())
        });
        return Ok(what_if(plan));
    }
    let mut out = Vec::new();
    for operand in &args.operands {
        if operand.is_empty() {
            fail(
                session,
                Code::Mkdir,
                "cannot create directory '': No such file or directory".to_string(),
            );
            continue;
        }
        let path = resolve_path(session, operand);
        let Some(place) = writable(session, &path) else {
            continue;
        };
        let missing: Vec<&Path> = path
            .ancestors()
            .take_while(|a| fs::symlink_metadata(a).is_err())
            .collect();
        // Outermost first, so that an undo removes what is inside before what holds it.
        for level in missing.iter().rev() {
            session.record_preimage(level);
        }
        let mode = session.creation_mode(0o777);
        let created = if parents {
            place.mkdir_all(mode)
        } else {
            place.mkdir(mode)
        };
        match created {
            Ok(()) => {
                session.record_mutation(path.to_string_lossy().to_string());
                if verbose {
                    announce(&mut out, operand, &path, &missing);
                }
            }
            Err(e) => {
                fail_io(
                    session,
                    Code::Mkdir,
                    format!("cannot create directory '{operand}'"),
                    &e,
                );
            }
        };
    }
    Ok(Value::from_bytes(out))
}

fn announce(out: &mut Vec<u8>, operand: &str, path: &Path, missing: &[&Path]) {
    for created in missing.iter().rev() {
        let depth = path.components().count() - created.components().count();
        let mut label = operand.trim_end_matches('/');
        for _ in 0..depth {
            label = label.rsplit_once('/').map_or(label, |(parent, _)| parent);
        }
        out.extend_from_slice(format!("mkdir: created directory '{label}'\n").as_bytes());
    }
}
