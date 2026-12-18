use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use shell_builtins::{REGISTRY, TxPolicy};

use crate::common::Test;

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn sources(dir: &Path) -> Result<Vec<(PathBuf, String)>, Box<dyn std::error::Error>> {
    let mut files = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        if path.extension().is_some_and(|ext| ext == "rs") {
            let text = std::fs::read_to_string(&path)?;
            files.push((path, text));
        }
    }
    files.sort();
    Ok(files)
}

const PARSER_KNOWS: &[(&str, &str)] = &[
    ("parser.rs", "select"),
    ("parser.rs", "where"),
    ("code.rs", "printf"),
];

fn registered_words() -> BTreeSet<&'static str> {
    REGISTRY
        .iter()
        .flat_map(|b| {
            let signature = b.signature();
            std::iter::once(signature.name).chain(signature.aliases.iter().copied())
        })
        .filter(|name| name.chars().all(|c| c.is_ascii_alphabetic() || c == '-'))
        .collect()
}

fn names_in(
    files: &[(PathBuf, String)],
    names: &BTreeSet<&'static str>,
) -> BTreeSet<(String, &'static str)> {
    let mut found = BTreeSet::new();
    for (path, text) in files {
        let file = path
            .file_name()
            .map_or_else(String::new, |f| f.to_string_lossy().into_owned());
        for line in text
            .lines()
            .filter(|line| !line.starts_with("const DECLARATION_UTILITIES"))
        {
            for name in names {
                if line.contains(&format!("\"{name}\"")) {
                    found.insert((file.clone(), *name));
                }
            }
        }
    }
    found
}

fn unexplained(files: &[(PathBuf, String)]) -> (Vec<String>, Vec<String>) {
    let found = names_in(files, &registered_words());
    let known: BTreeSet<(String, &str)> = PARSER_KNOWS
        .iter()
        .map(|(f, n)| (f.to_string(), *n))
        .collect();
    let show =
        |set: BTreeSet<&(String, &str)>| set.iter().map(|(f, n)| format!("{f}: \"{n}\"")).collect();
    (
        show(found.difference(&known).collect()),
        show(known.difference(&found).collect()),
    )
}

#[test]
fn the_parser_names_only_the_builtins_its_grammar_needs() -> Test {
    let files = sources(&repo().join("crates/shell-syntax/src"))?;
    let (new, gone) = unexplained(&files);
    assert!(
        new.is_empty() && gone.is_empty(),
        "shell-syntax names builtins {new:?} that PARSER_KNOWS in crates/shell-cli/tests/cli/architecture.rs does not list, and PARSER_KNOWS lists {gone:?} that it no longer names; the parser decides by grammar, so move a command-specific rule into shell-builtins (the executor reads the Signature), or list the name there only when bash grammar needs it"
    );
    Ok(())
}

#[test]
fn the_name_check_sees_a_builtin_name_planted_in_the_parser() {
    let planted = vec![(
        PathBuf::from("lexer.rs"),
        "if word == \"echo\" {}\n".to_string(),
    )];
    assert_eq!(unexplained(&planted).0, ["lexer.rs: \"echo\""]);
}

#[test]
fn commands_that_read_the_ledger_open_no_entry_in_it() {
    for name in ["undo", "redo", "rollback", "tx-log"] {
        let tx = REGISTRY
            .iter()
            .map(|b| b.signature())
            .find(|s| s.name == name)
            .map(|s| s.tx);
        assert_eq!(
            tx,
            Some(TxPolicy::Skip),
            "`{name}` must declare `tx: TxPolicy::Skip` in its Signature, otherwise it records itself in the ledger it reads and undo would undo the undo"
        );
    }
}
