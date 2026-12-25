use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use shell_core::Session;
use shell_core::exec::args::Args;
use shell_core::exec::builtin::{Flag, Placement, Run, Signature, TxPolicy};
use shell_core::exec::expand::Expander;
use shell_core::exec::pipeline::Ctx;
use shell_core::exec::sink::{Sink, Terminal};
use shell_core::sys::pattern::Matcher;
use shell_core::value::{Status, StructuredDiagnostic, Value};
use shell_syntax::ast::{Command, Word, WordPart};

use super::common::usage_error;
use crate::{alone, simple};

const ACTIONS: [(&str, &str); 9] = [
    ("a", "alias"),
    ("b", "builtin"),
    ("c", "command"),
    ("d", "directory"),
    ("e", "export"),
    ("f", "file"),
    ("k", "keyword"),
    ("v", "variable"),
    ("", "function"),
];

const KEYWORDS: [&str; 22] = [
    "if", "then", "else", "elif", "fi", "case", "esac", "for", "select", "while", "until", "do",
    "done", "in", "function", "time", "{", "}", "!", "[[", "]]", "coproc",
];

const COMPGEN_USAGE: &str = "compgen [-abcdefkv] [-A action] [-G globpat] [-W wordlist] [-X filterpat] [-P prefix] [-S suffix] [word]";
const COMPLETE_USAGE: &str = "complete [-abcdefgjksuv] [-pr] [-DEI] [-o option] [-A action] [-G globpat] [-W wordlist] [-F function] [-C command] [-X filterpat] [-P prefix] [-S suffix] [name ...]";

static COMPGEN_SIG: Signature = Signature {
    name: "compgen",
    description: "Print the names or words that complete a prefix",
    flags: &[
        Flag::short_switch('a', "aliases"),
        Flag::short_switch('b', "builtins"),
        Flag::short_switch('c', "commands"),
        Flag::short_switch('d', "directories"),
        Flag::short_switch('e', "exported variables"),
        Flag::short_switch('f', "files"),
        Flag::short_switch('k', "reserved words"),
        Flag::short_switch('v', "variables"),
        Flag::valued(
            'A',
            "",
            "the names of one kind: alias, builtin, command, directory, export, file, function, keyword or variable",
        ),
        Flag::valued('G', "", "the paths a pattern matches"),
        Flag::valued('W', "", "the words of a list, expanded"),
        Flag::valued('X', "", "leave out what a pattern matches"),
        Flag::valued('P', "", "text to put before each result"),
        Flag::valued('S', "", "text to put after each result"),
    ],
    tx: TxPolicy::Skip,
    options_first: true,
    ..Signature::BASE
};

simple!(Compgen, &COMPGEN_SIG, run_compgen);

fn run_compgen(session: &mut Session, args: &[String]) -> Run {
    let args = Args::parse(&COMPGEN_SIG, args)?;
    let prefix = args.operands.first().copied().unwrap_or("");
    let mut kinds: Vec<&str> = Vec::new();
    for (letter, action) in ACTIONS {
        if !letter.is_empty() && args.has(letter) {
            kinds.push(action);
        }
    }
    for action in args.values("A") {
        match ACTIONS.iter().find(|(_, known)| *known == action) {
            Some((_, known)) => kinds.push(known),
            None => {
                return Err(usage_error(
                    format!("compgen: {action}: invalid action name"),
                    COMPGEN_USAGE,
                ));
            }
        }
    }
    let mut found = Vec::new();
    for kind in &kinds {
        names(session, kind, prefix, &mut found);
    }
    if let Some(pattern) = args.value("G") {
        found.extend(paths_matching(session, pattern)?);
    }
    if let Some(list) = args.value("W") {
        let words = list_words(session, list)?;
        found.extend(words.into_iter().filter(|word| word.starts_with(prefix)));
    }
    if let Some(pattern) = args.value("X") {
        let (pattern, keep) = match pattern.strip_prefix('!') {
            Some(rest) => (rest, true),
            None => (pattern, false),
        };
        let matcher = Matcher::compile(&[(pattern, false)], session.options.extglob, false);
        found.retain(|text| matcher.matches(text) == keep);
    }
    if found.is_empty() {
        if args.has_flags() {
            session.report_status(Status::FAILURE);
        }
        return Ok(Value::Empty);
    }
    let (before, after) = (args.value("P").unwrap_or(""), args.value("S").unwrap_or(""));
    let mut out = String::new();
    for text in found {
        out.extend([before, &text, after, "\n"]);
    }
    Ok(Value::from_bytes(out.into_bytes()))
}

fn names(session: &Session, kind: &str, prefix: &str, out: &mut Vec<String>) {
    let mut add = |names: &mut dyn Iterator<Item = &str>| {
        out.extend(names.filter(|n| n.starts_with(prefix)).map(str::to_string));
    };
    let builtins = || {
        let mut names: Vec<&str> = super::REGISTRY
            .iter()
            .map(|builtin| builtin.signature())
            .flat_map(|sig| std::iter::once(sig.name).chain(sig.aliases.iter().copied()))
            .chain(shell_core::exec::INTERPRETER_BUILTINS.iter().copied())
            .collect();
        names.sort_unstable();
        names.dedup();
        names
    };
    match kind {
        "alias" => add(&mut session.aliases.keys().map(String::as_str)),
        "builtin" => add(&mut builtins().into_iter()),
        "keyword" => add(&mut KEYWORDS.into_iter()),
        "function" => add(&mut session.functions.keys().map(|name| name.as_str())),
        "export" => add(&mut session.vars.environment().keys().map(String::as_str)),
        "variable" => {
            let mut names: Vec<&str> = session.vars.names().collect();
            names.sort_unstable();
            add(&mut names.into_iter());
        }
        "command" => {
            add(&mut session.aliases.keys().map(String::as_str));
            add(&mut KEYWORDS.into_iter());
            add(&mut session.functions.keys().map(|name| name.as_str()));
            add(&mut builtins().into_iter());
            out.extend(programs(session, prefix));
        }
        _ => entries(session, prefix, kind == "directory", out),
    }
}

fn programs(session: &Session, prefix: &str) -> Vec<String> {
    let path = session.vars.get_scalar("PATH").unwrap_or("");
    let mut found = Vec::new();
    for dir in std::env::split_paths(path) {
        for (name, entry) in listing(&session.cwd.join(dir)) {
            let runs =
                |meta: std::fs::Metadata| meta.is_file() && meta.permissions().mode() & 0o111 != 0;
            if name.starts_with(prefix) && std::fs::metadata(entry.path()).is_ok_and(runs) {
                found.push(name);
            }
        }
    }
    found.sort_unstable();
    found
}

fn listing(dir: &Path) -> impl Iterator<Item = (String, std::fs::DirEntry)> {
    let entries = std::fs::read_dir(dir).into_iter().flatten().flatten();
    entries.filter_map(|entry| Some((entry.file_name().into_string().ok()?, entry)))
}

fn entries(session: &Session, prefix: &str, dirs_only: bool, out: &mut Vec<String>) {
    let (dir, start) = prefix.split_at(prefix.rfind('/').map_or(0, |at| at + 1));
    let mut found: Vec<String> = listing(&session.cwd.join(dir))
        .filter(|(name, _)| name.starts_with(start))
        .filter(|(_, entry)| {
            !dirs_only || std::fs::metadata(entry.path()).is_ok_and(|meta| meta.is_dir())
        })
        .map(|(name, _)| format!("{dir}{name}"))
        .collect();
    found.sort_unstable();
    out.extend(found);
}

fn expand(
    session: &mut Session,
    source: &str,
    words: &[Word],
    glob: bool,
) -> Result<Vec<String>, StructuredDiagnostic> {
    let kept = session.options;
    session.options.noglob = !glob;
    session.options.nullglob = true;
    session.options.failglob = false;
    let ctx = Ctx::new(Terminal::PLAIN, &crate::BUILTINS, source);
    let expanded = Expander::new(session, &ctx).words(words);
    session.options = kept;
    expanded.map_err(|err| err.diag)
}

fn paths_matching(
    session: &mut Session,
    pattern: &str,
) -> Result<Vec<String>, StructuredDiagnostic> {
    let word = Word {
        parts: vec![WordPart::Literal {
            text: pattern.to_string(),
            span: shell_syntax::Span::empty(0),
        }],
        span: shell_syntax::Span::empty(0),
    };
    let found = expand(session, pattern, &[word], true)?;
    Ok(found
        .into_iter()
        .filter(|path| session.cwd.join(path).symlink_metadata().is_ok())
        .collect())
}

fn list_words(session: &mut Session, list: &str) -> Result<Vec<String>, StructuredDiagnostic> {
    let source = shell_syntax::word_list(list, session.vars.ifs());
    let program = shell_syntax::parse(&source)?;
    let commands = program
        .items
        .iter()
        .flat_map(|item| &item.pipeline.commands);
    let words = commands.filter_map(|command| match command {
        Command::Simple(simple) => simple.words.get(1..),
        _ => None,
    });
    let words: Vec<Word> = words.flatten().cloned().collect();
    expand(session, &source, &words, false)
}

static COMPLETE_SIG: Signature = Signature {
    name: "complete",
    description: "Accept bash completion rules, which koa's own completion does not use",
    flags: &[
        Flag::short_switch('a', "aliases"),
        Flag::short_switch('b', "builtins"),
        Flag::short_switch('c', "commands"),
        Flag::short_switch('d', "directories"),
        Flag::short_switch('e', "exported variables"),
        Flag::short_switch('f', "files"),
        Flag::short_switch('g', "groups"),
        Flag::short_switch('j', "jobs"),
        Flag::short_switch('k', "reserved words"),
        Flag::short_switch('s', "services"),
        Flag::short_switch('u', "users"),
        Flag::short_switch('v', "variables"),
        Flag::short_switch('p', "print rules"),
        Flag::short_switch('r', "remove rules"),
        Flag::short_switch('D', "the default rule"),
        Flag::short_switch('E', "the rule for an empty line"),
        Flag::short_switch('I', "the rule for the first word"),
        Flag::valued('o', "", "option of the rule"),
        Flag::valued('A', "", "names of one kind"),
        Flag::valued('G', "", "paths a pattern matches"),
        Flag::valued('W', "", "word list"),
        Flag::valued('F', "", "function to call"),
        Flag::valued('C', "", "command to run"),
        Flag::valued('X', "", "filter pattern"),
        Flag::valued('P', "", "text before each result"),
        Flag::valued('S', "", "text after each result"),
    ],
    placement: Placement::SoleStage,
    tx: TxPolicy::Skip,
    options_first: true,
    ..Signature::BASE
};

alone!(Complete, &COMPLETE_SIG, run_complete);

fn run_complete(_session: &mut Session, args: &[String], sink: &Sink) -> Status {
    let args = match Args::parse(&COMPLETE_SIG, args) {
        Ok(args) => args,
        Err(diag) => {
            sink.diag(&diag);
            return Status::USAGE;
        }
    };
    if args.has("p") {
        for name in &args.operands {
            sink.stderr_line(&format!(
                "koa: complete: {name}: no completion specification"
            ));
        }
        return Status::from_success(args.operands.is_empty());
    }
    let default = ["D", "E", "I"].iter().any(|flag| args.has(flag));
    let defines = !args.has("r") && args.has_flags();
    if defines && !default && args.operands.is_empty() {
        sink.diag(&usage_error(
            "complete: a rule needs a command name",
            COMPLETE_USAGE,
        ));
        return Status::USAGE;
    }
    Status::OK
}

static COMPOPT_SIG: Signature = Signature {
    name: "compopt",
    description: "Change the options of a running completion, which koa never has",
    placement: Placement::SoleStage,
    tx: TxPolicy::Skip,
    options_first: true,
    ..Signature::BASE
};

alone!(Compopt, &COMPOPT_SIG, run_compopt);

fn run_compopt(_session: &mut Session, _args: &[String], sink: &Sink) -> Status {
    sink.stderr_line("koa: compopt: not currently executing completion function");
    Status::FAILURE
}
