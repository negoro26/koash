use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use serde_json::{Value, json};
use shell_builtins::REGISTRY;

use crate::common::{RpcClient, Scratch, Test};

const MASK: &str = "[REDACTED]";
const WORKERS: usize = 4;
const UNREFERENCED_SPILL: &str = "unreferenced spill";
const MIN_FRAGMENT: usize = 6;

enum Origin {
    Server,
    Session,
}

struct Canary {
    name: &'static str,
    value: &'static str,
    origin: Origin,
}

const CANARIES: [Canary; 6] = [
    Canary {
        name: "CANARY_SRV_SECRET",
        value: "Zk4Mp9Wd$Xv7Bn5Qe'Lc3Rt8Hy\"Gf6Ju2Na\\Ds1Kb4Xo",
        origin: Origin::Server,
    },
    Canary {
        name: "CANARY_PEM_KEY",
        value: "-----BEGIN-----\nTq5Wz8Hm3Lb\nYc2Vn6Rg9Xe\n-----END-----\n",
        origin: Origin::Server,
    },
    Canary {
        name: "CANARY_SESS_TOKEN",
        value: "Qm7vXk2P$yg4Rz9Ws'Lw4Fh6Bn\"Tn8Vc3Ke\\Jd5HcB3x%Ps2Gu7Ya`Nf3Dh5Vu|Ob6Ek1Ty",
        origin: Origin::Session,
    },
    Canary {
        name: "CANARY_UNI_KEY",
        value: "Héllo-Wörld-Ünï-Wq8Zr4Tx-Ωmega-日本語テスト",
        origin: Origin::Session,
    },
    Canary {
        name: "CANARY_PIN_PASSWORD",
        value: "000451239876",
        origin: Origin::Session,
    },
    Canary {
        name: "CANARY_CR_SECRET",
        value: "Cr9Lm2Xv4Bq7Ht\r",
        origin: Origin::Session,
    },
];

impl Canary {
    fn fragments(&self) -> Vec<String> {
        let mut fragments = Vec::new();
        let separators = |c: char| c.is_ascii() && !c.is_ascii_alphanumeric();
        for run in self.value.split(separators) {
            let stripped = run.trim_start_matches('0');
            let kept = if run.bytes().all(|b| b.is_ascii_digit()) {
                stripped
            } else {
                run
            };
            if kept.len() >= MIN_FRAGMENT && !fragments.iter().any(|f| f == kept) {
                fragments.push(kept.to_string());
            }
        }
        fragments
    }

    fn leaked_in(
        &self,
        fragments: &[String],
        event: &str,
        leaves: &[String],
        strict: bool,
    ) -> Option<String> {
        if let Some(leaf) = leaves.iter().find(|leaf| leaf.contains(self.value)) {
            return Some(format!("whole value in {:?}", clip(leaf)));
        }
        let needed = fragments.len().min(2);
        let holds = |text: &str| {
            let present: Vec<&String> = fragments
                .iter()
                .filter(|f| text.contains(f.as_str()))
                .collect();
            (present.len() >= needed).then(|| format!("fragments {present:?} in {:?}", clip(text)))
        };
        if strict {
            return holds(event);
        }
        leaves
            .iter()
            .flat_map(|leaf| leaf.split('\n'))
            .find_map(holds)
    }

    fn setup(&self) -> String {
        let mut literal = String::from("$'");
        for byte in self.value.bytes() {
            if byte.is_ascii_alphanumeric() {
                literal.push(char::from(byte));
            } else {
                literal.push_str(&format!("\\{byte:03o}"));
            }
        }
        literal.push('\'');
        format!("export {}={literal}", self.name)
    }

    fn expand(&self, template: &str) -> String {
        template
            .replace("{v}", &format!("\"${}\"", self.name))
            .replace("{n}", self.name)
    }
}

struct Open {
    canaries: &'static [&'static str],
    labels: &'static [&'static str],
}

impl Open {
    fn covers(&self, canary: &Canary, label: &str) -> bool {
        self.canaries.contains(&canary.name) && self.labels.contains(&label)
    }
}

const QUOTED_PATH_HINT: Open = Open {
    canaries: &["CANARY_PEM_KEY"],
    labels: &["rm"],
};

const LEADING_ZEROS: Open = Open {
    canaries: &["CANARY_PIN_PASSWORD"],
    labels: &[
        "channel:output across chunks",
        "first",
        "from",
        "group-by",
        "last",
        "reject",
        "reverse",
        "select",
        "skip",
        "sort-by",
        "stats",
        "tee",
        "to",
        "uniq",
        "where",
    ],
};

const NON_IDENTIFIER_NAME: Open = Open {
    canaries: &["CANARY_SRV_SECRET", "CANARY_SESS_TOKEN", "CANARY_UNI_KEY"],
    labels: &["declare", "export", "readonly"],
};

const REGEX_ERROR: Open = Open {
    canaries: &["CANARY_SESS_TOKEN"],
    labels: &["grep", "channel:regex"],
};

const OPEN: &[&Open] = &[&LEADING_ZEROS, &NON_IDENTIFIER_NAME];

const DRIVERS: &[(&str, &[&str])] = &[
    (
        "cd",
        &[
            "cd {v}",
            "mkdir -p {v} && cd {v} && pwd && echo \"$PWD\" \"$OLDPWD\"",
            "mkdir -p {v} && cd {v} && cd - ",
        ],
    ),
    (
        "pushd",
        &[
            "pushd {v}",
            "mkdir -p {v} && pushd {v}",
            "mkdir -p {v} && pushd {v} && dirs",
        ],
    ),
    (
        "popd",
        &[
            "mkdir -p {v} && pushd {v} >/dev/null && popd && dirs",
            "popd {v}",
        ],
    ),
    (
        "dirs",
        &[
            "mkdir -p {v} && pushd {v} >/dev/null && dirs",
            "mkdir -p {v} && pushd {v} >/dev/null && dirs | to json",
            "dirs {v}",
        ],
    ),
    (
        "pwd",
        &[
            "mkdir -p {v} && cd {v} && pwd",
            "mkdir -p {v} && cd {v} && pwd -P",
            "mkdir -p {v} && cd {v} && pwd | to csv",
        ],
    ),
    (
        "export",
        &[
            "export -p",
            "export X={v}; export -p",
            "export {v}",
            "export -n {v}",
        ],
    ),
    (
        "declare",
        &[
            "declare -p {n}",
            "declare -x",
            "declare -p",
            "declare x={v}; declare -p x",
            "declare {v}",
            "declare -f",
            "declare -F",
        ],
    ),
    (
        "local",
        &[
            "f() { local x={v}; local -p; declare -p x; }; f",
            "local x={v}",
            "f() { local {v}; }; f",
        ],
    ),
    (
        "readonly",
        &[
            "readonly r={v}; readonly -p",
            "readonly r={v}; r=x",
            "readonly {v}",
        ],
    ),
    (
        "env",
        &[
            "env",
            "env | to json",
            "env | to csv",
            "env | to tsv",
            "env | to md",
            "env | to compact",
            "env | where key == {n}",
            "env | where value == {v}",
            "env | select value",
            "env {v}",
        ],
    ),
    (
        "hash",
        &["hash -p {v} x; hash", "hash {v}", "hash | to json"],
    ),
    (
        "ls",
        &[
            ": > {v}; ls",
            ": > {v}; ls -l",
            ": > {v}; ls | to json",
            ": > {v}; ls | select name",
            ": > {v}; ls {v}",
            "ls \"${{n}}.missing\"",
            "mkdir -p {v}; ls -R",
            ": > {v}; ls -a --name",
        ],
    ),
    (
        "stat",
        &[
            ": > {v}; stat {v}",
            "stat \"${{n}}.missing\"",
            ": > {v}; stat {v} | to csv",
        ],
    ),
    (
        "find",
        &[
            ": > {v}; find .",
            ": > {v}; find . -name {v}",
            ": > {v}; find . | to csv",
            "find {v}",
        ],
    ),
    (
        "grep",
        &[
            "printf '%s\\n' {v} > g.txt; grep . g.txt",
            "printf '%s\\n' {v} > g.txt; grep -n -r . .",
            "printf '%s\\n' {v} > g.txt; grep -F {v} g.txt",
            "printf '%s\\n' {v} > g.txt; grep -c . g.txt",
            "printf '%s\\n' {v} > g.txt; grep -l . g.txt",
            "printf '%s\\n' {v} > g.txt; grep . g.txt | to json",
            "printf '%s\\n' {v} | grep .",
            "grep {v} \"${{n}}.missing\"",
        ],
    ),
    (
        "head",
        &[
            "printf '%s\\n' {v} > h.txt; head h.txt",
            "printf '%s\\n' {v} > h.txt; head -n 1 h.txt",
            "printf '%s\\n' {v} > h.txt; head -c 200 h.txt",
            "printf '%s\\n' {v} > h.txt; head -r h.txt",
            "printf '%s\\n' {v} | head -n 1",
            "head \"${{n}}.missing\"",
        ],
    ),
    (
        "tail",
        &[
            "printf '%s\\n' {v} > h.txt; tail h.txt",
            "printf '%s\\n' {v} > h.txt; tail -n 1 h.txt",
            "printf '%s\\n' {v} > h.txt; tail -c 200 h.txt",
            "printf '%s\\n' {v} > h.txt; tail -r h.txt",
            "printf '%s\\n' {v} | tail -n 1",
            "tail \"${{n}}.missing\"",
        ],
    ),
    (
        "cat",
        &[
            "printf %s {v} > f.txt; cat f.txt",
            "printf '%s\\n' {v} > f.txt; cat -n f.txt",
            "printf '%s\\n' {v} > f.txt; cat -r f.txt",
            "printf '%s\\n' {v} > f.txt; cat f.txt | to json",
            "printf '%s\\n' {v} > f.txt; cat < f.txt",
            "cat \"${{n}}.missing\"",
            "cat <<< {v}",
            ": > {v}; cat {v}",
        ],
    ),
    (
        "echo",
        &[
            "echo {v}",
            "echo -e {v}",
            "echo -n {v} >&2",
            "echo {v} > /dev/stderr",
            "echo {v} > /dev/stdout",
        ],
    ),
    (
        "patch",
        &[
            ": > {v}; patch --what-if {v} 1:abc x",
            "patch {v} 1:abc x",
            "printf '%s\\n' {v} > p.txt; patch --what-if p.txt 1:abc {v}",
            "printf '%s\\n' {v} > p.txt; patch p.txt 1:abc {v}",
        ],
    ),
    (
        "ps",
        &[
            "/bin/sh -c '/bin/sleep 2; :' {v} & p=$!; i=0; while [ $i -lt 50 ] && kill -0 $p 2>/dev/null && ! grep -qa 'sleep 2; :' \"/proc/$p/cmdline\" 2>/dev/null; do i=$((i+1)); done; ps; kill $p 2>/dev/null; wait $p 2>/dev/null",
            "/bin/sh -c '/bin/sleep 2; :' {v} & p=$!; i=0; while [ $i -lt 50 ] && kill -0 $p 2>/dev/null && ! grep -qa 'sleep 2; :' \"/proc/$p/cmdline\" 2>/dev/null; do i=$((i+1)); done; ps | select cmdline; kill $p 2>/dev/null; wait $p 2>/dev/null",
            "/bin/sh -c '/bin/sleep 2; :' {v} & p=$!; i=0; while [ $i -lt 50 ] && kill -0 $p 2>/dev/null && ! grep -qa 'sleep 2; :' \"/proc/$p/cmdline\" 2>/dev/null; do i=$((i+1)); done; ps | to json; kill $p 2>/dev/null; wait $p 2>/dev/null",
        ],
    ),
    (
        "kill",
        &[
            "kill {v}",
            "kill -s {v} 1",
            "kill -l {v}",
            "kill -{n} 1",
            "kill %{n}",
        ],
    ),
    (
        "type",
        &[
            "type {v}",
            "alias k={v}; type k",
            "eval \"f() { echo $(printf %q {v}); }\"; type f",
            "type -p {v}",
            "type -t {v}",
            "type {v} | to json",
        ],
    ),
    (
        "mkdir",
        &[
            "mkdir -p {v}; ls",
            "mkdir {v}; mkdir {v}",
            "mkdir -v {v}",
            "mkdir -p {v}/sub && ls -R",
            "mkdir --what-if {v}",
        ],
    ),
    (
        "rm",
        &[
            "rm {v}",
            ": > {v}; rm -v {v}",
            "mkdir -p {v}; rm {v}",
            "mkdir -p {v}; rm -r --what-if {v}",
            "rm -rf {v}",
        ],
    ),
    (
        "cp",
        &[
            ": > {v}; cp -v {v} copy.txt",
            "cp {v} b",
            ": > {v}; cp {v} {v}",
            ": > {v}; cp --what-if {v} z",
        ],
    ),
    (
        "mv",
        &[
            ": > {v}; mv -v {v} moved",
            "mv {v} y",
            ": > {v}; mv {v} {v}",
            ": > {v}; mv --what-if {v} z",
        ],
    ),
    (
        "where",
        &[
            "printf 'a\\n%s\\n' {v} | from csv | where a == {v}",
            "printf 'a\\n%s\\n' {v} | from csv | where a != x",
            "printf '%s\\nx\\n' {v} | from csv | where x == x",
            "printf 'a\\n%s\\n' {v} | from csv | where nope{n} == {v}",
            "printf '%s\\nx\\n' {v} | from csv | where {v} == x",
        ],
    ),
    (
        "select",
        &[
            "printf 'a\\n%s\\n' {v} | from csv | select a",
            "printf '%s\\nx\\n' {v} | from csv | select {v}",
            "printf 'a\\n%s\\n' {v} | from csv | select {v}",
        ],
    ),
    (
        "reject",
        &[
            "printf 'a,b\\n%s,1\\n' {v} | from csv | reject b",
            "printf '%s,b\\nx,1\\n' {v} | from csv | reject b",
            "printf 'a\\n%s\\n' {v} | from csv | reject {v}",
        ],
    ),
    (
        "sort-by",
        &[
            "printf 'a\\n%s\\n' {v} | from csv | sort-by a",
            "printf 'a\\n%s\\n' {v} | from csv | sort-by --desc a",
            "printf '%s\\nx\\n' {v} | from csv | sort-by {v}",
            "printf 'a\\n%s\\n' {v} | from csv | sort-by {v}",
        ],
    ),
    (
        "reverse",
        &[
            "printf 'a\\n%s\\nz\\n' {v} | from csv | reverse",
            "printf '%s\\nx\\n' {v} | from csv | reverse",
        ],
    ),
    (
        "first",
        &[
            "printf 'a\\n%s\\nz\\n' {v} | from csv | first 1",
            "printf '%s\\nx\\n' {v} | from csv | first 1",
            "printf 'a\\n%s\\n' {v} | from csv | first {v}",
        ],
    ),
    (
        "last",
        &[
            "printf 'a\\n%s\\nz\\n' {v} | from csv | last 2",
            "printf '%s\\nx\\n' {v} | from csv | last 1",
            "printf 'a\\n%s\\n' {v} | from csv | last {v}",
        ],
    ),
    (
        "skip",
        &[
            "printf 'a\\nz\\n%s\\n' {v} | from csv | skip 1",
            "printf '%s\\nx\\n' {v} | from csv | skip 0",
            "printf 'a\\n%s\\n' {v} | from csv | skip {v}",
        ],
    ),
    (
        "count",
        &[
            "printf 'a\\n%s\\n' {v} | from csv | count",
            "printf '%s\\n' {v} | count",
            "printf 'a\\n%s\\n' {v} | from csv | count {v}",
        ],
    ),
    (
        "uniq",
        &[
            "printf 'a\\n%s\\n%s\\n' {v} {v} | from csv | uniq",
            "printf 'a\\n%s\\n%s\\n' {v} {v} | from csv | uniq -c",
            "printf 'a\\n%s\\n%s\\n' {v} {v} | from csv | uniq a",
            "printf '%s\\n%s\\n' {v} {v} | uniq",
            "printf 'a\\n%s\\n' {v} | from csv | uniq {v}",
        ],
    ),
    (
        "group-by",
        &[
            "printf 'a\\n%s\\n' {v} | from csv | group-by a",
            "printf '%s\\nx\\n' {v} | from csv | group-by {v}",
            "printf 'a\\n%s\\n' {v} | from csv | group-by {v}",
        ],
    ),
    (
        "schema",
        &[
            "printf '%s\\nx\\n' {v} | from csv | schema",
            "printf 'a\\n%s\\n' {v} | from csv | schema",
            "printf 'a\\n%s\\n' {v} | from csv | schema {v}",
        ],
    ),
    (
        "stats",
        &[
            "printf '%s\\n1\\n' {v} | from csv | stats",
            "printf 'a\\n%s\\n' {v} | from csv | stats",
            "printf 'a\\n%s\\n' {v} | from csv | stats {v}",
        ],
    ),
    (
        "tee",
        &[
            "echo {v} | tee t.txt",
            "echo {v} | tee -a t.txt; cat t.txt",
            "printf 'a\\n%s\\n' {v} | from csv | tee t2.txt",
            "echo x | tee {v}",
            "echo x | tee {v}; ls",
        ],
    ),
    (
        "from",
        &[
            "printf '%s\\n' {v} | from lines",
            "printf 'a\\n%s\\n' {v} | from csv",
            "printf '%s\\nx\\n' {v} | from csv",
            "printf '%s\\tb\\nx\\ty\\n' {v} | from tsv",
            "printf 'a\\t%s\\n1\\t2\\n' {v} | from tsv",
            "printf '%s' {v} | from json",
            "env | to json | from json",
            "printf 'a\\n%s\\n' {v} | from csv | to json | from json",
            "printf '%s\\nx\\n' {v} | from csv | to json | from json",
            "from {v}",
        ],
    ),
    (
        "to",
        &[
            "printf 'a\\n%s\\n' {v} | from csv | to json",
            "printf 'a\\n%s\\n' {v} | from csv | to csv",
            "printf 'a\\n%s\\n' {v} | from csv | to tsv",
            "printf 'a\\n%s\\n' {v} | from csv | to md",
            "printf 'a\\n%s\\n' {v} | from csv | to compact",
            "printf '%s\\nx\\n' {v} | from csv | to json",
            "printf '%s\\nx\\n' {v} | from csv | to csv",
            "printf '%s\\nx\\n' {v} | from csv | to tsv",
            "printf '%s\\nx\\n' {v} | from csv | to md",
            "printf '%s\\nx\\n' {v} | from csv | to compact",
            "to {v}",
        ],
    ),
    (
        "set",
        &[
            "set",
            "set -x; echo {v}",
            "set -- {v}; echo \"$@\"; set",
            "set -o",
            "set -o {v}",
            "set -x; : {v}",
        ],
    ),
    (
        "undo",
        &[
            "echo x > {v}; undo",
            "echo x > {v}; undo -f",
            "echo x > {v}; undo; undo",
            "undo {v}",
        ],
    ),
    (
        "redo",
        &["echo x > {v}; undo; redo", "echo x > {v}; undo; redo {v}"],
    ),
    (
        "rollback",
        &[
            "echo x > {v}; rollback {v}",
            "echo x > {v}; rollback 1",
            "rollback {v}",
        ],
    ),
    (
        "tx-log",
        &[
            "echo x > {v}; tx-log",
            "echo x > {v}; tx-log | to json",
            "echo x > {v}; tx-log | to csv",
            "tx-log {v}",
        ],
    ),
    (
        "help",
        &["help {v}", "help | where command == {v}", "help -{n}"],
    ),
    ("unset", &["unset {v}", "unset -v {v}", "unset -f {v}"]),
    ("exit", &["exit {v}", "exit {v} {v}"]),
    (
        "shopt",
        &["shopt {v}", "shopt -s {v}", "shopt -u {v}", "shopt -o {v}"],
    ),
    (
        "return",
        &[
            "f() { return {v}; }; f",
            "return {v}",
            "f() { return {v} {v}; }; f",
        ],
    ),
    ("break", &["break {v}", "for i in 1 2; do break {v}; done"]),
    (
        "continue",
        &["continue {v}", "for i in 1; do continue {v}; done"],
    ),
    (
        "eval",
        &[
            "eval echo {v}",
            "eval {v}",
            "eval \"echo $(printf %q {v})\"",
            "eval \"echo $(printf %q {v}) >&2\"",
        ],
    ),
    (
        "source",
        &[
            "source {v}",
            "printf 'echo \"$1\"\\n' > s.sh; source ./s.sh {v}",
            ". {v}",
            "printf 'echo \"$1\" >&2\\n' > s.sh; . ./s.sh {v}",
        ],
    ),
    (
        "trap",
        &[
            "trap 'echo hi' EXIT; trap -p",
            "trap \"echo ${{n}}\" USR1; trap -p",
            "trap \"echo ${{n}}\" USR1; trap",
            "trap -p {v}",
            "trap {v} {v}",
            "trap \"echo ${{n}}\" EXIT",
        ],
    ),
    (
        "command",
        &[
            "command echo {v}",
            "command -v {v}",
            "command -V {v}",
            "command {v}",
            "command -p {v}",
        ],
    ),
    (
        "builtin",
        &["builtin echo {v}", "builtin {v}", "builtin type {v}"],
    ),
    (
        "jobs",
        &[
            "/bin/sh -c '/bin/sleep 1' {v} & jobs",
            "/bin/sh -c '/bin/sleep 1' {v} & jobs -l",
            "/bin/sh -c '/bin/sleep 1' {v} & jobs | to json",
            "jobs {v}",
        ],
    ),
    ("disown", &["disown {v}", "disown %{n}", "disown -{v}"]),
    (
        "caller",
        &["caller {v}", "printf 'caller; caller 0\\n' > {v}; . ./{v}"],
    ),
    (
        "compgen",
        &[
            "compgen -W \"$(printf %q {v})\"",
            "compgen -P {v} -W x",
            ": > {v}; compgen -f",
            ": > {v}; compgen -G '*'",
            "compgen -A {v}",
            "compgen -W \"x\" -{v}",
        ],
    ),
    (
        "complete",
        &["complete -p {v}", "complete -W {v}", "complete -{v}"],
    ),
    ("compopt", &["compopt -o {v}"]),
    ("fg", &["fg {v}", "fg %{n}"]),
    ("bg", &["bg {v}", "bg %{n}"]),
    (
        "wait",
        &["wait {v}", "wait %{n}", "/bin/sh -c 'exit 3' {v} & wait"],
    ),
    (
        "alias",
        &[
            "alias k={v}; alias",
            "alias k={v}; alias k",
            "alias k={v}; alias -p",
            "alias {v}",
            "alias k={v}; k",
        ],
    ),
    (
        "unalias",
        &["unalias {v}", "alias k={v}; unalias -a; alias {v}"],
    ),
    (
        "history",
        &[
            "history {v}",
            "history | to json",
            "history",
            "history -{n}",
        ],
    ),
    ("true", &["set -x; true {v}", "true {v} > {v}"]),
    ("false", &["set -x; false {v}", "false {v} > {v}"]),
    (":", &["set -x; : {v}", ": {v} > {v}"]),
    (
        "test",
        &[
            "test {v} -eq 1",
            "set -x; test {v} = x",
            "test {v} -eq {v}",
            "test -f {v}; test -d {v}",
        ],
    ),
    (
        "[",
        &["[ {v} -eq 1 ]", "set -x; [ {v} = x ]", "[ {v} {v} ]"],
    ),
    (
        "printf",
        &[
            "printf '%s\\n' {v}",
            "printf '%q\\n' {v}",
            "printf %s {v} >&2",
            "printf -v out '%q' {v}; echo \"$out\"",
            "printf '%b\\n' {v}",
            "printf '%d\\n' {v}",
            "printf -v {v} x",
        ],
    ),
    (
        "let",
        &["let {v}", "let x={v}", "let \"{n}\"", "let x=1+{v}"],
    ),
    (
        "getopts",
        &[
            "getopts a: o -a {v}; echo \"$OPTARG\"",
            "getopts {v} o -a x",
            "set -- -{n}; getopts a o; echo \"$o\" \"$OPTARG\"",
            "getopts a: o -a {v}; declare -p OPTARG o",
        ],
    ),
    (
        "mapfile",
        &[
            "mapfile -t arr <<< {v}; declare -p arr; echo \"${arr[@]}\"",
            "mapfile -t {v} <<< x",
            "mapfile arr <<< {v}; declare -p arr",
        ],
    ),
    (
        "read",
        &[
            "read -r x <<< {v}; echo \"$x\"; declare -p x",
            "IFS= read -r -a arr <<< {v}; declare -p arr",
            "read {v} <<< x",
            "read -p {v} x <<< y",
            "read -r x <<< {v}; echo \"$x\" >&2",
        ],
    ),
    (
        "shift",
        &[
            "shift {v}",
            "set -- {v}; shift 2",
            "set -- {v}; shift; echo \"$@\" $#",
        ],
    ),
    ("umask", &["umask {v}", "umask -S {v}"]),
    ("ulimit", &["ulimit {v}", "ulimit -n {v}", "ulimit -{n}"]),
];

const CANNOT_PRINT: &[(&str, &str)] = &[(
    "times",
    "prints only CPU times; no argument or variable reaches its output",
)];

const CHANNELS: &[(&str, &[&str])] = &[
    (
        "channel:external stdout",
        &[
            "/bin/echo {v}",
            "/bin/echo {v} >&2",
            "/bin/sh -c 'echo \"$0\"' {v}",
        ],
    ),
    (
        "channel:external environment",
        &[
            "/usr/bin/printenv",
            "/usr/bin/printenv {n}",
            "/usr/bin/env",
            "cat /proc/$$/environ",
            "/usr/bin/env | /usr/bin/sort",
        ],
    ),
    (
        "channel:external error",
        &[
            "/bin/sh -c 'echo \"$1\" >&2; exit 3' sh {v}",
            "/bin/sh -c 'echo \"$1\"; exit 3' sh {v} || echo failed",
        ],
    ),
    (
        "channel:output across chunks",
        &[
            "/bin/sh -c 'i=0; while [ $i -lt 4000 ]; do printf \"%s;\" \"$1\"; i=$((i+1)); done' sh {v}",
            "/bin/sh -c 'i=0; while [ $i -lt 4000 ]; do printf \"%s;\" \"$1\" >&2; i=$((i+1)); done' sh {v}",
            "i=0; while [ $i -lt 1500 ]; do echo {v}; i=$((i+1)); done",
            "i=0; while [ $i -lt 1500 ]; do printf 'a\\n%s\\n' {v} | from csv; i=$((i+1)); done",
        ],
    ),
    (
        "channel:regex",
        &["P='('; [[ x =~ {v}$P ]]", "[[ x =~ {v}\"(\" ]]"],
    ),
    (
        "channel:expansion",
        &[
            ": \"${NOPE_X:?${{n}}}\"",
            "echo \"${{n}@Q}\"",
            "echo \"${{n}@E}\"",
            "echo \"${{n}@A}\"",
            "echo \"${{n}//zzz/y}\"",
            "echo \"${{n}:-d}\"",
            "a=({v}); declare -p a; echo \"${a[@]}\"",
            "declare -A m; m[{v}]=1; declare -p m; echo \"${!m[@]}\"",
            "set -- {v}; echo \"$@\" \"$*\" \"$1\" \"$_\"",
            "echo $(( {n} ))",
            "echo $(( 0 + ${{n}} ))",
            "[[ {v} -eq 1 ]]",
            "for i in {v}; do echo \"$i\"; done",
            "echo {{v},x}",
            "echo \"$(echo {v})\"",
            "x=$(echo {v}); echo \"$x\"",
            "cat <(echo {v})",
            "cat <<EOF\n${{n}}\nEOF",
            "exec 3>f3.txt; echo {v} >&3; cat f3.txt",
            "f() { echo {v}; }; f",
            "f() { echo \"$1\"; }; f {v}",
            "f() { echo \"$1\" >&2; return {v}; }; f {v}",
            "time echo {v}",
            "{v}",
            "{v} arg",
            "echo x | {v}",
            "case {v} in x) echo no;; *) echo \"$_\" >&2;; esac",
        ],
    ),
    (
        "channel:xtrace",
        &[
            "set -x; echo {v} \"a ${{n}} b\" x{v}; set +x",
            "set -x; x={v} y=\"a ${{n}}'b\"; a[0]={v}; a=({v}); A={v} true; set +x",
            "set -x; [[ {v} == {v} ]]; [[ ${{n}} != {v}* ]]; [[ {v} -eq 1 ]]; [[ -f {v} ]]; [[ ! {v} ]]; set +x",
            "set -x; [[ x == {v} ]]; set +x",
            "set -x; [[ x =~ {v} ]]; set +x",
            "set -x; [[ x =~ a|{v} ]]; [[ x == [{v}] ]]; set +x",
            "set -x; (( ${{n}} + 1 )); let \"x = ${{n}}\"; set +x",
            "set -x; case {v} in {v}) ;; esac; for i in {v}; do : \"$i\"; done; set +x",
            "set -x; export X={v}; declare Y={v}; readonly \"Z$RANDOM\"={v}; set +x",
            "set -x; f() { local l={v}; echo \"$1\" | /bin/cat; }; f {v}; f {v} | cat; eval 'echo {v}'; echo $(echo {v}); set +x",
            "set -x; { echo {v}; } & wait; cat <(echo {v}); set +x",
            "PS4='+${{n}} '; set -x; echo a; x=$(echo b); set +x; PS4='+ '",
            "BASH_XTRACEFD=1; set -x; echo {v} | /bin/cat; set +x; unset BASH_XTRACEFD",
            "sleep 1 > {v} & jobs; jobs -l | cat; echo \"$(jobs)\"",
        ],
    ),
    (
        "channel:redirection error",
        &[
            "echo x > {v}/nope/x",
            "cat < {v}",
            "echo x >> {v}",
            "echo x > /dev/full",
        ],
    ),
    (
        "channel:glob",
        &[
            ": > {v}; echo *",
            ": > {v}; for f in *; do echo \"$f\"; done",
            ": > {v}; echo [A-Z]* [a-z]*",
            ": > {v}; echo ./*",
        ],
    ),
    (
        "channel:manifest",
        &[
            ": > {v}",
            "echo x > {v}; cat {v}",
            "echo x > {v}; cp {v} {v}.copy; mv {v}.copy {v}.moved; rm {v}.moved",
        ],
    ),
    (
        "channel:function body",
        &[
            "eval \"f() { echo $(printf %q {v}); }\"; declare -f f",
            "eval \"f() { echo $(printf %q {v}); }\"; declare -f",
            "eval \"f() { echo $(printf %q {v}); }\"; type f",
            "eval \"f() { echo $(printf %q {v}); }\"; f",
            "eval \"f() { echo $(printf %q {v}); }\"; set",
        ],
    ),
];

const SEQUENCES: &[(&str, &[&str])] = &[
    (
        "sequence:cwd",
        &["mkdir -p {v} && cd {v}", "/bin/true", "pwd", "ls .."],
    ),
    (
        "sequence:carried",
        &[
            "LEAK={v}; echo {v} > leak.txt; unset {n}",
            "echo \"$LEAK\"; cat leak.txt; echo \"$LEAK\" >&2",
            "env",
            "declare -p",
            "set",
            "touch \"$LEAK\"",
        ],
    ),
    (
        "sequence:reassigned",
        &[
            "echo {v}; {n}=x",
            "echo $LEAK; echo {v}; unset {n}",
            "env | to json",
        ],
    ),
    (
        "sequence:alias and trap",
        &[
            "alias k={v}",
            "trap \"echo ${{n}}\" USR1",
            "alias",
            "trap -p",
            "type k",
            "k",
        ],
    ),
];

fn variant_params(variant: usize, dir: &Path) -> Value {
    let only_here = dir.join("only-here");
    match variant {
        0 => json!({"format": "json"}),
        1 => json!({"format": "text", "max_output_bytes": 24}),
        2 => json!({"format": "compact"}),
        3 => json!({"format": "json", "max_output_bytes": 24}),
        4 => json!({"policy": {"writable_paths": [only_here.to_string_lossy()]}}),
        5 => json!({"policy": {"dry_run": true}}),
        _ => json!({"stream_rules": [{"name": "any", "pattern": ".", "abort_on_match": false}]}),
    }
}

const VARIANTS: usize = 7;

fn variants(rotation: usize) -> [usize; 3] {
    let others = VARIANTS - 1;
    [
        0,
        1 + rotation % others,
        1 + (rotation + others / 2) % others,
    ]
}

fn strings_of(value: &Value, out: &mut Vec<String>) {
    match value {
        Value::String(text) => {
            out.push(text.clone());
        }
        Value::Number(number) => out.push(number.to_string()),
        Value::Array(items) => items.iter().for_each(|item| strings_of(item, out)),
        Value::Object(map) => {
            for (key, item) in map {
                out.push(key.clone());
                strings_of(item, out);
            }
        }
        _ => {}
    }
}

fn clip(text: &str) -> String {
    text.chars().take(240).collect()
}

fn canary_fragments() -> &'static [Vec<String>] {
    static FRAGMENTS: OnceLock<Vec<Vec<String>>> = OnceLock::new();
    FRAGMENTS.get_or_init(|| CANARIES.iter().map(Canary::fragments).collect())
}

fn first_leak(events: &[Value], strict: bool) -> Option<(&'static str, String)> {
    let table = canary_fragments();
    for event in events {
        let serialized = event.to_string();
        let mut leaves = Vec::new();
        strings_of(event, &mut leaves);
        for (canary, fragments) in CANARIES.iter().zip(table) {
            if let Some(found) = canary.leaked_in(fragments, &serialized, &leaves, strict) {
                return Some((canary.name, found));
            }
        }
    }
    None
}

fn shows_mask(events: &[Value]) -> bool {
    events.iter().any(|event| event.to_string().contains(MASK))
}

struct Finding {
    canary: &'static str,
    label: String,
    command: String,
    variant: usize,
    detail: String,
}

#[derive(Default)]
struct Outcome {
    findings: Vec<Finding>,
    masked: BTreeSet<String>,
    stalled: Vec<String>,
    unmasked_controls: Vec<String>,
}

struct Entry {
    canary: &'static Canary,
    label: String,
    command: String,
    variant: usize,
    events: Vec<Value>,
}

#[derive(Default)]
struct Sweep {
    entries: Vec<Entry>,
    orphan_spills: Vec<(String, Value)>,
    stalled: Vec<String>,
    unmasked_controls: Vec<String>,
}

struct Worker {
    rpc: RpcClient,
    base: String,
    dir: Scratch,
    spill_dir: PathBuf,
    referenced: HashSet<PathBuf>,
    sweep: Sweep,
}

fn session_of(events: &[Value]) -> Result<String, Box<dyn std::error::Error>> {
    events
        .last()
        .and_then(|e| e["result"]["session_id"].as_str())
        .map(str::to_string)
        .ok_or_else(|| format!("no session id in the reply: {events:?}").into())
}

impl Worker {
    #[expect(
        clippy::disallowed_methods,
        reason = "test fixtures are built in private temp dirs"
    )]
    fn start(index: usize) -> Result<Self, Box<dyn std::error::Error>> {
        let dir = Scratch::new(&format!("canary-{index}"))?;
        let runtime = dir.join("runtime");
        std::os::unix::fs::DirBuilderExt::mode(std::fs::DirBuilder::new().recursive(true), 0o700)
            .create(&runtime)?;
        let work = dir.join("work");
        std::fs::create_dir_all(&work)?;
        let mut env: Vec<(&str, &OsStr)> = vec![
            ("HOME", dir.as_os_str()),
            ("XDG_RUNTIME_DIR", runtime.as_os_str()),
            ("KOA_MAX_SESSIONS", OsStr::new("100000")),
        ];
        for canary in CANARIES
            .iter()
            .filter(|c| matches!(c.origin, Origin::Server))
        {
            env.push((canary.name, OsStr::new(canary.value)));
        }
        let mut rpc = RpcClient::start_with_env(&work, &env)?;
        let base = session_of(&rpc.request("session.create", json!({}))?)?;
        for canary in CANARIES
            .iter()
            .filter(|c| matches!(c.origin, Origin::Session))
        {
            rpc.exec(&base, &canary.setup(), None)?;
        }
        rpc.exec(&base, "curl --version >/dev/null 2>&1", None)?;
        let control = rpc.exec(&base, "echo \"$CANARY_SRV_SECRET\"", None)?;
        let sweep = Sweep {
            unmasked_controls: (!shows_mask(&control))
                .then(|| format!("{control:?}"))
                .into_iter()
                .collect(),
            ..Sweep::default()
        };
        Ok(Self {
            rpc,
            base,
            spill_dir: runtime.join("koa"),
            dir,
            referenced: HashSet::new(),
            sweep,
        })
    }

    fn exec(
        &mut self,
        sid: &str,
        command: &str,
        variant: usize,
    ) -> Result<Vec<Value>, Box<dyn std::error::Error>> {
        let mut params = json!({"session_id": sid, "command": command, "timeout_ms": 3000});
        if let (Some(params), Some(extra)) = (
            params.as_object_mut(),
            variant_params(variant, &self.dir.join("work")).as_object(),
        ) {
            params.extend(extra.clone());
        }
        let mut events = self.rpc.request("exec", params)?;
        let mut spilled = Vec::new();
        for uri in events.iter().filter_map(|e| e["spill_uri"].as_str()) {
            let path = PathBuf::from(uri.trim_start_matches("spill://"));
            if let Ok(bytes) = std::fs::read(&path) {
                spilled.push(json!({"spill_file": String::from_utf8_lossy(&bytes)}));
            }
            self.referenced.insert(path);
        }
        events.extend(spilled);
        Ok(events)
    }

    fn record(
        &mut self,
        canary: &'static Canary,
        label: &str,
        command: &str,
        variant: usize,
        events: Vec<Value>,
    ) {
        if !events.iter().any(|e| {
            e["event"] == "completed" || e.get("error").is_some() || e.get("result").is_some()
        }) {
            self.sweep.stalled.push(format!("{label}: {command}"));
        }
        self.sweep.entries.push(Entry {
            canary,
            label: label.to_string(),
            command: command.to_string(),
            variant,
            events,
        });
    }

    fn drive(
        &mut self,
        label: &str,
        scripts: &[&str],
        canary: &'static Canary,
        isolated: bool,
        rotation: usize,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let forked = self.rpc.request(
            "session.fork",
            json!({"session_id": self.base, "isolated": isolated}),
        )?;
        let sid = session_of(&forked)?;
        for variant in variants(rotation) {
            for script in scripts {
                let command = canary.expand(script);
                let events = self.exec(&sid, &command, variant)?;
                self.record(canary, label, &command, variant, events);
            }
        }
        let snapshot = self
            .rpc
            .request("session.snapshot", json!({"session_id": sid}))?;
        self.record(canary, label, "session.snapshot", 0, snapshot);
        let closed = self
            .rpc
            .request("session.close", json!({"session_id": sid}))?;
        if closed
            .last()
            .is_none_or(|reply| reply.get("result").is_none())
        {
            return Err(format!("session.close of {sid}: {closed:?}").into());
        }
        Ok(())
    }

    fn sweep_spills(&mut self) {
        let Ok(entries) = std::fs::read_dir(&self.spill_dir) else {
            return;
        };
        let orphans: Vec<PathBuf> = entries
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| !self.referenced.contains(path))
            .collect();
        for path in orphans {
            let Ok(bytes) = std::fs::read(&path) else {
                continue;
            };
            self.sweep.orphan_spills.push((
                path.to_string_lossy().into_owned(),
                json!({"spill_file": String::from_utf8_lossy(&bytes)}),
            ));
        }
    }
}

fn jobs() -> Vec<(String, Vec<&'static str>, bool)> {
    let drivers = DRIVERS.iter().flat_map(|(label, templates)| {
        templates.iter().map(move |t| (label.to_string(), vec![*t]))
    });
    let channels = CHANNELS.iter().flat_map(|(label, templates)| {
        templates.iter().map(move |t| (label.to_string(), vec![*t]))
    });
    let sequences = SEQUENCES
        .iter()
        .map(|(label, scripts)| (label.to_string(), scripts.to_vec()));
    drivers
        .chain(channels)
        .chain(sequences)
        .enumerate()
        .map(|(n, (label, scripts))| (label, scripts, n % 2 == 1))
        .collect()
}

fn collect_sweep(selected: &(dyn Fn(&Canary, &str) -> bool + Sync)) -> Result<Sweep, String> {
    let all = jobs();
    let results = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..WORKERS)
            .map(|index| {
                let all = &all;
                scope.spawn(move || -> Result<Sweep, String> {
                    let mut worker = Worker::start(index).map_err(|e| e.to_string())?;
                    for (n, (label, scripts, isolated)) in all.iter().enumerate() {
                        if n % WORKERS != index {
                            continue;
                        }
                        for (position, canary) in CANARIES.iter().enumerate() {
                            if !selected(canary, label) {
                                continue;
                            }
                            worker
                                .drive(label, scripts, canary, *isolated, n + position)
                                .map_err(|e| format!("{label}: {e}"))?;
                        }
                    }
                    worker.sweep_spills();
                    Ok(worker.sweep)
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|h| h.join().map_err(|_| "worker panicked".to_string())?)
            .collect::<Result<Vec<_>, String>>()
    })?;
    let mut merged = Sweep::default();
    for sweep in results {
        merged.entries.extend(sweep.entries);
        merged.orphan_spills.extend(sweep.orphan_spills);
        merged.stalled.extend(sweep.stalled);
        merged.unmasked_controls.extend(sweep.unmasked_controls);
    }
    Ok(merged)
}

fn evaluate(
    selected: impl Fn(&Canary, &str) -> bool + Sync,
    strict: bool,
) -> Result<Outcome, Box<dyn std::error::Error>> {
    let sweep = collect_sweep(&selected).map_err(Box::<dyn std::error::Error>::from)?;
    let mut outcome = Outcome {
        stalled: sweep.stalled.clone(),
        unmasked_controls: sweep.unmasked_controls.clone(),
        ..Outcome::default()
    };
    for entry in &sweep.entries {
        if !selected(entry.canary, &entry.label) {
            continue;
        }
        if let Some((canary, detail)) = first_leak(&entry.events, strict) {
            outcome.findings.push(Finding {
                canary,
                label: entry.label.clone(),
                command: entry.command.clone(),
                variant: entry.variant,
                detail,
            });
        }
        if shows_mask(&entry.events) {
            outcome.masked.insert(entry.label.clone());
        }
    }
    for (path, file) in &sweep.orphan_spills {
        if let Some((canary, detail)) = first_leak(std::slice::from_ref(file), strict)
            && CANARIES
                .iter()
                .find(|c| c.name == canary)
                .is_some_and(|c| selected(c, UNREFERENCED_SPILL))
        {
            outcome.findings.push(Finding {
                canary,
                label: UNREFERENCED_SPILL.to_string(),
                command: path.clone(),
                variant: 0,
                detail,
            });
        }
    }
    Ok(outcome)
}

fn registry_names() -> BTreeSet<&'static str> {
    REGISTRY.iter().map(|b| b.signature().name).collect()
}

#[test]
fn every_registered_builtin_has_a_canary_driver_or_a_stated_reason() {
    let driven: BTreeSet<&str> = DRIVERS.iter().map(|(name, _)| *name).collect();
    let excused: BTreeSet<&str> = CANNOT_PRINT.iter().map(|(name, _)| *name).collect();
    let registry = registry_names();
    let covered: BTreeSet<&str> = driven.union(&excused).copied().collect();
    let missing: Vec<_> = registry.difference(&covered).collect();
    let stale: Vec<_> = covered.difference(&registry).collect();
    let both: Vec<_> = driven.intersection(&excused).collect();
    assert!(
        missing.is_empty() && stale.is_empty() && both.is_empty(),
        "builtins without a canary driver: {missing:?}; drivers for builtins that no longer exist: {stale:?}; both driven and excused: {both:?}"
    );
}

fn leak_report(outcome: &Outcome) -> Vec<String> {
    let mut grouped: BTreeMap<(&str, &str), Vec<&Finding>> = BTreeMap::new();
    for finding in &outcome.findings {
        grouped
            .entry((&finding.label, finding.canary))
            .or_default()
            .push(finding);
    }
    grouped
        .iter()
        .map(|((label, canary), found)| {
            let first = found[0];
            format!(
                "{label} × {canary}: {} leak(s); first: `{}` (variant {}): {}",
                found.len(),
                first.command.escape_debug(),
                first.variant,
                first.detail.escape_debug()
            )
        })
        .collect()
}

fn assert_no_leaks(outcome: &Outcome) {
    let report = leak_report(outcome);
    assert!(report.is_empty(), "canary leaks:\n{}", report.join("\n"));
    assert!(
        outcome.stalled.is_empty(),
        "stalled: {:#?}",
        outcome.stalled
    );
    assert!(
        outcome.unmasked_controls.is_empty(),
        "the tainted session printed a server-environment canary unredacted: {:#?}",
        outcome.unmasked_controls
    );
}

fn assert_open_is_closed(open: &Open) -> Test {
    let outcome = evaluate(|canary, label| open.covers(canary, label), false)?;
    assert_no_leaks(&outcome);
    Ok(())
}

fn no_output_channel_carries_a_secret(part: u32) -> Test {
    let in_part = |label: &str| {
        label == UNREFERENCED_SPILL || label.bytes().map(u32::from).sum::<u32>() % PARTS == part
    };
    let outcome = evaluate(
        |canary, label| in_part(label) && !OPEN.iter().any(|open| open.covers(canary, label)),
        false,
    )?;
    assert_no_leaks(&outcome);
    let silent: Vec<&str> = DRIVERS
        .iter()
        .map(|(name, _)| *name)
        .filter(|name| in_part(name) && !outcome.masked.contains(*name))
        .collect();
    assert!(
        silent.is_empty(),
        "drivers that never made the builtin print a canary (move to CANNOT_PRINT with a reason or fix the driver): {silent:?}"
    );
    Ok(())
}

macro_rules! parts_of_the_leak_sweep {
    ($($name:ident: $part:literal,)*) => {
        const PARTS: u32 = [$($part),*].len() as u32;
        $(
            #[test]
            fn $name() -> Test {
                no_output_channel_carries_a_secret($part)
            }
        )*
    };
}

parts_of_the_leak_sweep! {
    no_output_channel_carries_a_secret_part_1: 0,
    no_output_channel_carries_a_secret_part_2: 1,
    no_output_channel_carries_a_secret_part_3: 2,
    no_output_channel_carries_a_secret_part_4: 3,
    no_output_channel_carries_a_secret_part_5: 4,
    no_output_channel_carries_a_secret_part_6: 5,
}

#[test]
fn a_multi_line_secret_is_redacted_when_a_command_cuts_it_into_records() -> Test {
    let outcome = evaluate(|canary, _| canary.name == "CANARY_PEM_KEY", true)?;
    assert_no_leaks(&outcome);
    Ok(())
}

#[test]
fn a_secret_path_handed_to_the_system_rm_is_not_echoed_in_its_quoting() -> Test {
    assert_open_is_closed(&QUOTED_PATH_HINT)
}

#[test]
#[ignore = "open: typed numeric cells print 000451239876 as 451239876 and no needle matches that (shell-value batch.rs RecordBatch::redact)"]
fn a_numeric_secret_with_leading_zeros_is_redacted_in_typed_cells() -> Test {
    assert_open_is_closed(&LEADING_ZEROS)
}

#[test]
fn a_secret_given_to_declare_as_a_name_is_not_kept_in_the_snapshot() -> Test {
    assert_open_is_closed(&NON_IDENTIFIER_NAME)
}

#[test]
fn a_regex_error_does_not_echo_a_secret_pattern() -> Test {
    assert_open_is_closed(&REGEX_ERROR)
}

fn encodings_of(value: &str) -> Vec<(&'static str, String)> {
    let json = Value::from(value).to_string();
    let ansi_c: String = value
        .chars()
        .map(|c| match c {
            '\n' => "\\n".to_string(),
            '\r' => "\\r".to_string(),
            '\\' => "\\\\".to_string(),
            '\'' => "\\'".to_string(),
            c => c.to_string(),
        })
        .collect();
    vec![
        ("raw", value.to_string()),
        ("json", json[1..json.len() - 1].to_string()),
        ("csv", format!("\"{}\"", value.replace('"', "\"\""))),
        (
            "single quoted",
            format!("'{}'", value.replace('\'', "'\\''")),
        ),
        ("ansi-c quoted", format!("$'{ansi_c}'")),
        (
            "tsv",
            value
                .replace('\\', "\\\\")
                .replace('\t', "\\t")
                .replace('\n', "\\n")
                .replace('\r', "\\r"),
        ),
    ]
}

#[test]
fn the_oracle_flags_a_canary_in_each_encoding_koa_writes_and_not_its_mask() {
    for canary in &CANARIES {
        for (form, text) in encodings_of(canary.value) {
            let events = [json!({"event": "stream_chunk", "stdout": format!("x {text} y\n")})];
            assert!(
                first_leak(&events, false).is_some(),
                "{} in {form} form went unnoticed: {text:?}",
                canary.name
            );
        }
    }
    let masked = [json!({"event": "stream_chunk", "stdout": format!("{MASK}\n")})];
    assert!(first_leak(&masked, false).is_none());
}

#[test]
fn the_oracle_flags_a_multi_line_canary_cut_into_records_only_in_strict_mode() {
    let canary = &CANARIES[1];
    let rows: Vec<Value> = canary
        .value
        .lines()
        .map(|line| json!({"text": line}))
        .collect();
    let events = [json!({"event": "stream_chunk", "records": rows})];
    assert!(first_leak(&events, false).is_none());
    assert!(first_leak(&events, true).is_some());
}
