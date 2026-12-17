use shell_kernel::Session;
use shell_value::{Record, Rows, Value, record};

use crate::builtin::{Run, Signature, simple};

static SIGNATURE: Signature = Signature {
    name: "which",
    description: "Locate a shell function or an executable in PATH",
    columns: <WhichRow<'static> as Record>::COLUMNS,
    ..Signature::BASE
};

record! { struct WhichRow<'a> { name: &'a str, path: &'a str } }

simple!(Which, &SIGNATURE, run_which);

fn run_which(session: &mut Session, args: &[String]) -> Run {
    let path_var = session
        .vars
        .get_scalar("PATH")
        .unwrap_or_default()
        .to_string();

    let mut rows = Rows::of::<WhichRow>(0);
    for name in args {
        let found = if session.function(name).is_some() {
            Some("function".to_string())
        } else {
            std::env::split_paths(&path_var)
                .map(|dir| dir.join(name))
                .find(|candidate| candidate.is_file())
                .map(|candidate| candidate.to_string_lossy().into_owned())
        };
        if let Some(path) = found {
            rows.push(&WhichRow { name, path: &path });
        }
    }
    Ok(Value::from_batch(rows.finish_or_empty()))
}
