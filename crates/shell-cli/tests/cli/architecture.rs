use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use shell_builtins::REGISTRY;
use shell_core::exec::TxPolicy;
use syn::parse::ParseStream;
use syn::punctuated::Punctuated;
use syn::visit::{self, Visit};
use syn::{Expr, ExprLit, Lit, LitStr, Token, UseTree, token};

use crate::common::Test;

type Failure = Box<dyn std::error::Error>;

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn rust_files(dir: &Path) -> Result<Vec<PathBuf>, Failure> {
    let mut files = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() {
            files.extend(rust_files(&path)?);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            files.push(path);
        }
    }
    files.sort();
    Ok(files)
}

fn parse(path: &Path) -> Result<syn::File, Failure> {
    let text = std::fs::read_to_string(path)?;
    syn::parse_file(&text).map_err(|e| format!("{}: {e}", path.display()).into())
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map_or_else(String::new, |name| name.to_string_lossy().into_owned())
}

const SHELL_CRATES: &[&str] = &["shell_core", "shell_builtins", "shell_syntax", "shell_cli"];

const WORKER_SIDE: &[&str] = &["server", "worker"];

fn allowed_monitor_path(path: &[String]) -> bool {
    path.first().map(String::as_str) == Some("shell_core")
        && path.get(1).map(String::as_str) == Some("value")
}

#[derive(Default)]
struct Reach {
    found: BTreeSet<String>,
}

impl Reach {
    fn check(&mut self, path: &[String]) {
        let Some(first) = path.first() else {
            return;
        };
        if SHELL_CRATES.contains(&first.as_str()) {
            if !allowed_monitor_path(path) {
                self.found.insert(path.join("::"));
            }
            return;
        }
        let rooted = path
            .iter()
            .take_while(|s| matches!(s.as_str(), "crate" | "super" | "self"))
            .count();
        let climbs = path[..rooted].iter().any(|s| s != "self");
        if climbs
            && path
                .get(rooted)
                .is_some_and(|s| WORKER_SIDE.contains(&s.as_str()))
        {
            self.found.insert(path.join("::"));
        }
    }

    fn tree(&mut self, tree: &UseTree, prefix: &mut Vec<String>) {
        match tree {
            UseTree::Path(path) => {
                prefix.push(path.ident.to_string());
                self.tree(&path.tree, prefix);
                prefix.pop();
            }
            UseTree::Name(name) => {
                let mut full = prefix.clone();
                if name.ident != "self" {
                    full.push(name.ident.to_string());
                }
                self.check(&full);
            }
            UseTree::Rename(rename) => {
                let mut full = prefix.clone();
                if rename.ident != "self" {
                    full.push(rename.ident.to_string());
                }
                self.check(&full);
            }
            UseTree::Glob(_) => {
                self.check(prefix);
                if prefix.as_slice() == ["crate"] {
                    self.found.insert("crate::*".to_string());
                }
            }
            UseTree::Group(group) => {
                for item in &group.items {
                    self.tree(item, prefix);
                }
            }
        }
    }
}

impl<'ast> Visit<'ast> for Reach {
    fn visit_item_use(&mut self, item: &'ast syn::ItemUse) {
        self.tree(&item.tree, &mut Vec::new());
    }

    fn visit_path(&mut self, path: &'ast syn::Path) {
        let segments: Vec<String> = path.segments.iter().map(|s| s.ident.to_string()).collect();
        self.check(&segments);
        visit::visit_path(self, path);
    }

    fn visit_macro(&mut self, mac: &'ast syn::Macro) {
        let text: String = mac
            .tokens
            .to_string()
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect();
        for root in ["crate", "super"] {
            for side in WORKER_SIDE {
                if text.contains(&format!("{root}::{side}")) {
                    self.found.insert(format!("{root}::{side} in a macro body"));
                }
            }
        }
        for name in SHELL_CRATES {
            let needle = format!("{name}::");
            if *name == "shell_core" {
                let mut rest = text.as_str();
                while let Some(at) = rest.find(&needle) {
                    let after = &rest[at + needle.len()..];
                    if !after.starts_with("value::") {
                        self.found
                            .insert("shell_core:: in a macro body".to_string());
                        break;
                    }
                    rest = after;
                }
            } else if text.contains(&needle) {
                self.found.insert(format!("{name}:: in a macro body"));
            }
        }
        visit::visit_macro(self, mac);
    }
}

fn reaches(file: &syn::File) -> BTreeSet<String> {
    let mut reach = Reach::default();
    reach.visit_file(file);
    reach.found
}

fn monitor_files() -> Result<Vec<PathBuf>, Failure> {
    let src = repo().join("crates/shell-rpc/src");
    let mut files = vec![src.join("monitor.rs")];
    let submodules = src.join("monitor");
    if submodules.is_dir() {
        files.extend(rust_files(&submodules)?);
    }
    Ok(files)
}

#[test]
fn the_monitor_reaches_no_shell_code() -> Test {
    let mut offences = Vec::new();
    for path in monitor_files()? {
        for found in reaches(&parse(&path)?) {
            offences.push(format!("{}: {found}", file_name(&path)));
        }
    }
    assert!(
        offences.is_empty(),
        "the monitor reaches shell code through {offences:?}; it only routes lines and spawns workers, so put the logic in a worker (crates/shell-rpc/src/worker.rs or server.rs) and send it an Order over link.rs"
    );
    Ok(())
}

#[test]
fn the_reach_check_sees_every_way_to_name_shell_code() -> Test {
    let planted = [
        ("use crate::{server, worker};", "crate::server"),
        ("use crate::{frame, worker::run};", "crate::worker::run"),
        ("use crate::server as s;", "crate::server"),
        ("use crate::*;", "crate::*"),
        (
            "use ::shell_builtins::REGISTRY;",
            "shell_builtins::REGISTRY",
        ),
        ("use shell_core as k;", "shell_core"),
        ("use shell_core::Session;", "shell_core::Session"),
        (
            "use shell_core::state::session;",
            "shell_core::state::session",
        ),
        (
            "use super::super::{server::Reaped};",
            "super::super::server::Reaped",
        ),
        ("fn f() { let _ = crate::server::X; }", "crate::server::X"),
        ("fn f(_: crate::worker::W) {}", "crate::worker::W"),
        (
            "fn f() { assert!(crate::server::X > 0); }",
            "crate::server in a macro body",
        ),
        (
            "fn f() { shell_syntax::parse(\"\"); }",
            "shell_syntax::parse",
        ),
    ];
    for (code, expected) in planted {
        let found = reaches(&syn::parse_file(code)?);
        assert!(
            found.contains(expected),
            "{code:?} should be caught as {expected:?}, found {found:?}"
        );
    }
    let clean = "use crate::{frame, link::Order, protocol::diag};\nuse shell_core::value::Code;\nuse super::*;\nfn f() { let _ = crate::frame::X; }";
    assert!(reaches(&syn::parse_file(clean)?).is_empty());
    Ok(())
}

const POLICY_TYPES: &[&str] = &["SandboxPolicy", "Confinement", "Gate", "WriteRoots"];

#[derive(Default)]
struct PolicyNames {
    found: BTreeSet<String>,
}

impl PolicyNames {
    fn tokens(&mut self, input: ParseStream) -> syn::Result<()> {
        while !input.is_empty() {
            if input.peek(token::Paren) {
                let inner;
                syn::parenthesized!(inner in input);
                self.tokens(&inner)?;
            } else if input.peek(token::Bracket) {
                let inner;
                syn::bracketed!(inner in input);
                self.tokens(&inner)?;
            } else if input.peek(token::Brace) {
                let inner;
                syn::braced!(inner in input);
                self.tokens(&inner)?;
            } else {
                input.step(|cursor| {
                    if let Some((ident, rest)) = cursor.ident() {
                        let name = ident.to_string();
                        if POLICY_TYPES.contains(&name.as_str()) {
                            self.found.insert(format!("{name} in a macro body"));
                        }
                        Ok(((), rest))
                    } else {
                        Ok(cursor
                            .token_tree()
                            .map_or(((), *cursor), |(_, rest)| ((), rest)))
                    }
                })?;
            }
        }
        Ok(())
    }
}

impl<'ast> Visit<'ast> for PolicyNames {
    fn visit_ident(&mut self, ident: &'ast syn::Ident) {
        let name = ident.to_string();
        if POLICY_TYPES.contains(&name.as_str()) {
            self.found.insert(name);
        }
    }

    fn visit_macro(&mut self, mac: &'ast syn::Macro) {
        let _ = mac.parse_body_with(|input: ParseStream| self.tokens(input));
        visit::visit_macro(self, mac);
    }
}

fn policy_names(file: &syn::File) -> BTreeSet<String> {
    let mut names = PolicyNames::default();
    names.visit_file(file);
    names.found
}

#[test]
fn the_monitor_never_names_a_policy_type() -> Test {
    let planted = [
        ("use foo::SandboxPolicy;", "SandboxPolicy"),
        ("fn f(_: Confinement) {}", "Confinement"),
        ("fn f() { let _ = Gate::Dry; }", "Gate"),
        ("fn f() { WriteRoots::open(&[]); }", "WriteRoots"),
        (
            "fn f() { assert!(size_of::<Confinement>() > 0); }",
            "Confinement in a macro body",
        ),
    ];
    for (code, expected) in planted {
        let found = policy_names(&syn::parse_file(code)?);
        assert!(
            found.contains(expected),
            "{code:?} should be caught as {expected:?}, found {found:?}"
        );
    }
    let clean = "use crate::protocol::CeilingText;\nfn f(c: Option<CeilingText>) -> Option<CeilingText> { c }";
    assert!(policy_names(&syn::parse_file(clean)?).is_empty());

    let mut offences = Vec::new();
    for path in monitor_files()? {
        for found in policy_names(&parse(&path)?) {
            offences.push(format!("{}: {found}", file_name(&path)));
        }
    }
    assert!(
        offences.is_empty(),
        "the monitor names policy types {offences:?}; keep only opaque protocol::CeilingText in the monitor"
    );
    Ok(())
}

struct LayerCheck<'a> {
    forbidden: &'a [&'a str],
    found: BTreeSet<String>,
}

impl LayerCheck<'_> {
    fn check(&mut self, path: &[String]) {
        if path.first().map(String::as_str) == Some("crate")
            && let Some(module) = path.get(1)
            && self.forbidden.contains(&module.as_str())
        {
            self.found.insert(path.join("::"));
        }
    }

    fn tree(&mut self, tree: &UseTree, prefix: &mut Vec<String>) {
        match tree {
            UseTree::Path(path) => {
                prefix.push(path.ident.to_string());
                self.tree(&path.tree, prefix);
                prefix.pop();
            }
            UseTree::Name(name) => {
                let mut full = prefix.clone();
                if name.ident != "self" {
                    full.push(name.ident.to_string());
                }
                self.check(&full);
            }
            UseTree::Rename(rename) => {
                let mut full = prefix.clone();
                if rename.ident != "self" {
                    full.push(rename.ident.to_string());
                }
                self.check(&full);
            }
            UseTree::Glob(_) => self.check(prefix),
            UseTree::Group(group) => {
                for item in &group.items {
                    self.tree(item, prefix);
                }
            }
        }
    }
}

impl<'ast> Visit<'ast> for LayerCheck<'_> {
    fn visit_item_use(&mut self, item: &'ast syn::ItemUse) {
        self.tree(&item.tree, &mut Vec::new());
    }

    fn visit_path(&mut self, path: &'ast syn::Path) {
        let segments: Vec<String> = path.segments.iter().map(|s| s.ident.to_string()).collect();
        self.check(&segments);
        visit::visit_path(self, path);
    }
}

#[test]
fn shell_core_module_layers_hold() -> Test {
    let rules: &[(&str, &[&str])] = &[
        ("value", &["policy", "state", "sys", "exec"]),
        ("policy", &["state", "sys", "exec"]),
        ("state", &["exec"]),
        ("sys", &["exec"]),
    ];
    let root = repo().join("crates/shell-core/src");
    let mut offences = Vec::new();
    for (dir, forbidden) in rules {
        let mut files = rust_files(&root.join(dir))?;
        let sibling = root.join(format!("{dir}.rs"));
        if sibling.is_file() {
            files.push(sibling);
        }
        for path in files {
            let mut check = LayerCheck {
                forbidden,
                found: BTreeSet::new(),
            };
            check.visit_file(&parse(&path)?);
            for hit in check.found {
                offences.push(format!("{dir}/{}: {hit}", file_name(&path)));
            }
        }
    }
    assert!(
        offences.is_empty(),
        "shell-core internal module layering violated: {offences:?}"
    );
    Ok(())
}

#[test]
fn shell_rpc_does_not_depend_on_shell_builtins() -> Test {
    let manifest = std::fs::read_to_string(repo().join("crates/shell-rpc/Cargo.toml"))?;
    assert!(
        !manifest.contains("shell-builtins"),
        "shell-rpc must depend only on shell-core and shell-syntax, receiving Registry from shell-cli"
    );
    Ok(())
}

const PARSER_KNOWS: &[(&str, &str)] = &[
    ("parser.rs", "select"),
    ("parser.rs", "where"),
    ("code.rs", "printf"),
];

#[derive(Default)]
struct Strings {
    found: BTreeSet<String>,
}

impl Strings {
    fn tokens(&mut self, input: ParseStream) -> syn::Result<()> {
        while !input.is_empty() {
            if input.peek(LitStr) {
                self.found.insert(input.parse::<LitStr>()?.value());
            } else if input.peek(token::Paren) {
                let inner;
                syn::parenthesized!(inner in input);
                self.tokens(&inner)?;
            } else if input.peek(token::Bracket) {
                let inner;
                syn::bracketed!(inner in input);
                self.tokens(&inner)?;
            } else if input.peek(token::Brace) {
                let inner;
                syn::braced!(inner in input);
                self.tokens(&inner)?;
            } else {
                input.step(|cursor| {
                    Ok(cursor
                        .token_tree()
                        .map_or(((), *cursor), |(_, rest)| ((), rest)))
                })?;
            }
        }
        Ok(())
    }
}

fn concat_value(args: &Punctuated<Expr, Token![,]>) -> Option<String> {
    let mut text = String::new();
    for arg in args {
        match arg {
            Expr::Lit(ExprLit {
                lit: Lit::Str(s), ..
            }) => text.push_str(&s.value()),
            Expr::Lit(ExprLit {
                lit: Lit::Char(c), ..
            }) => text.push(c.value()),
            Expr::Lit(ExprLit {
                lit: Lit::Int(n), ..
            }) => text.push_str(n.base10_digits()),
            Expr::Lit(ExprLit {
                lit: Lit::Bool(b), ..
            }) => text.push_str(&b.value.to_string()),
            Expr::Macro(inner) if inner.mac.path.is_ident("concat") => {
                let nested = inner
                    .mac
                    .parse_body_with(Punctuated::<Expr, Token![,]>::parse_terminated)
                    .ok()?;
                text.push_str(&concat_value(&nested)?);
            }
            _ => return None,
        }
    }
    Some(text)
}

impl<'ast> Visit<'ast> for Strings {
    fn visit_item_const(&mut self, item: &'ast syn::ItemConst) {
        if item.ident != "DECLARATION_UTILITIES" {
            visit::visit_item_const(self, item);
        }
    }

    fn visit_lit_str(&mut self, lit: &'ast LitStr) {
        self.found.insert(lit.value());
    }

    fn visit_macro(&mut self, mac: &'ast syn::Macro) {
        let args = mac.parse_body_with(Punctuated::<Expr, Token![,]>::parse_terminated);
        match args {
            Ok(args) if mac.path.is_ident("concat") => {
                if let Some(joined) = concat_value(&args) {
                    self.found.insert(joined);
                }
            }
            Ok(args) => args.iter().for_each(|arg| self.visit_expr(arg)),
            Err(_) => {
                let _ = syn::parse::Parser::parse2(
                    |input: ParseStream| self.tokens(input),
                    mac.tokens.clone(),
                );
            }
        }
    }
}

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

fn names_in(files: &[(String, syn::File)]) -> BTreeSet<(String, String)> {
    let words = registered_words();
    let mut found = BTreeSet::new();
    for (name, file) in files {
        let mut strings = Strings::default();
        strings.visit_file(file);
        for literal in strings.found {
            if words.contains(literal.as_str()) {
                found.insert((name.clone(), literal));
            }
        }
    }
    found
}

fn unexplained(files: &[(String, syn::File)]) -> (Vec<String>, Vec<String>) {
    let found = names_in(files);
    let known: BTreeSet<(String, String)> = PARSER_KNOWS
        .iter()
        .map(|(f, n)| (f.to_string(), n.to_string()))
        .collect();
    let show =
        |set: BTreeSet<&(String, String)>| set.iter().map(|(f, n)| format!("{f}: {n:?}")).collect();
    (
        show(found.difference(&known).collect()),
        show(known.difference(&found).collect()),
    )
}

#[test]
fn the_parser_names_only_the_builtins_its_grammar_needs() -> Test {
    let src = repo().join("crates/shell-syntax/src");
    let mut files = Vec::new();
    for path in rust_files(&src)? {
        files.push((file_name(&path), parse(&path)?));
    }
    let (new, gone) = unexplained(&files);
    assert!(
        new.is_empty() && gone.is_empty(),
        "shell-syntax names builtins {new:?} that PARSER_KNOWS in crates/shell-cli/tests/cli/architecture.rs does not list, and PARSER_KNOWS lists {gone:?} that it no longer names; the parser decides by grammar, so move a command-specific rule into shell-builtins (the executor reads the Signature), or list the name there only when bash grammar needs it"
    );
    Ok(())
}

#[test]
fn the_name_check_sees_a_builtin_name_however_the_parser_spells_it() -> Test {
    let planted = [
        "fn f(w: &str) -> bool { w == \"echo\" }",
        "fn f(w: &str) -> bool { w == concat!(\"ec\", \"ho\") }",
        "fn f(w: &str) -> bool { w == concat!(\"e\", concat!(\"c\", 'h'), \"o\") }",
        "fn f(w: &str) -> bool { w == \"ech\\x6f\" }",
        "fn f(w: &str) -> bool { w == r#\"echo\"# }",
        "fn f(w: &str) -> bool { matches!(w, \"echo\" | \"x\") }",
        "fn f(w: &str) -> bool { assert_eq!(w, \"echo\"); true }",
        "const NAMES: &[&str] = &[\"cat\", \"echo\"];",
    ];
    for code in planted {
        let files = [("lexer.rs".to_string(), syn::parse_file(code)?)];
        let (new, _) = unexplained(&files);
        assert!(
            new.iter().any(|n| n.starts_with("lexer.rs")),
            "{code:?} should be caught, found {new:?}"
        );
    }
    let exempt = "const DECLARATION_UTILITIES: &[&str] = &[\"declare\", \"local\"];";
    let files = [("parser.rs".to_string(), syn::parse_file(exempt)?)];
    assert!(unexplained(&files).0.is_empty());
    Ok(())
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
