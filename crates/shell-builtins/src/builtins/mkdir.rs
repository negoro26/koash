use std::fs;
use std::os::unix::fs::DirBuilderExt;
use std::path::Path;

use shell_kernel::Session;
use shell_value::{Code, StructuredDiagnostic, Value};

use super::common::resolve_path;
use super::fs_ops::{fail, fail_io};
use crate::args::Args;
use crate::builtin::{Flag, Run, Signature, builtin};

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
    ],
    strict_options: true,
    ..Signature::BASE
};

builtin!(Mkdir, &SIGNATURE, run);

fn run(session: &mut Session, args: &[String], _input: Value) -> Run {
    let args = Args::parse(&SIGNATURE, args)?;
    if args.operands.is_empty() {
        return Err(StructuredDiagnostic::new(
            Code::Args,
            "mkdir: missing operand",
            None,
            Some("usage: mkdir [-pv] DIRECTORY...".to_string()),
        ));
    }
    let parents = args.has("p");
    let verbose = args.has("v");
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
        let missing: Vec<&Path> = path
            .ancestors()
            .take_while(|a| fs::symlink_metadata(a).is_err())
            .collect();
        if let Some(top) = missing.last() {
            session.record_preimage(top);
        }
        let created = fs::DirBuilder::new()
            .recursive(parents)
            .mode(session.creation_mode(0o777))
            .create(&path);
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
