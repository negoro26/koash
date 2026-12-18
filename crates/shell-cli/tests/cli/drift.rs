#![expect(
    clippy::disallowed_methods,
    reason = "test fixtures are built in private temp dirs"
)]
use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::path::Path;

use serde_json::Value;

use crate::common::{Scratch, Test, koa, koa_args};

const LETTERS: &[(&str, char)] = &[
    ("allexport", 'a'),
    ("braceexpand", 'B'),
    ("errexit", 'e'),
    ("errtrace", 'E'),
    ("functrace", 'T'),
    ("hashall", 'h'),
    ("histexpand", 'H'),
    ("keyword", 'k'),
    ("monitor", 'm'),
    ("noclobber", 'C'),
    ("noexec", 'n'),
    ("noglob", 'f'),
    ("nounset", 'u'),
    ("onecmd", 't'),
    ("physical", 'P'),
    ("privileged", 'p'),
    ("verbose", 'v'),
    ("xtrace", 'x'),
];

const EFFECTS: &[(&str, &str, &str)] = &[
    ("errexit", "(false; echo survived)", ""),
    (
        "noclobber",
        "rm -f pf; echo a > pf; echo b > pf 2>/dev/null; cat pf",
        "a",
    ),
    ("noglob", "echo nf*", "nf*"),
    ("nounset", "(: $unset_zz) 2>/dev/null && echo ran", ""),
    ("pipefail", "false | true; echo $?", "1"),
];

fn letter(name: &str) -> Option<char> {
    LETTERS.iter().find(|(n, _)| *n == name).map(|(_, l)| *l)
}

#[derive(Debug, Default)]
struct Reads {
    row: Option<bool>,
    test: Option<bool>,
    cond: Option<bool>,
    flag: Option<bool>,
    effect: Option<bool>,
}

fn section<'a>(out: &'a str, name: &str) -> &'a str {
    let start = format!("@{name}\n");
    let Some(at) = out.find(&start) else {
        return "";
    };
    let rest = &out[at + start.len()..];
    rest.split("\n@").next().unwrap_or("")
}

fn reads(out: &str, name: &str) -> Result<Reads, Box<dyn std::error::Error>> {
    let rows: Value = serde_json::from_str(section(out, "set").trim())?;
    let row = rows
        .as_array()
        .and_then(|rows| rows.iter().find(|r| r["option"] == name))
        .and_then(|r| r["enabled"].as_bool());
    let status = |key| section(out, key).trim().parse::<i32>().ok().map(|c| c == 0);
    let flag = letter(name).map(|l| section(out, "flags").contains(l));
    Ok(Reads {
        row,
        test: status("test"),
        cond: status("cond"),
        flag,
        effect: EFFECTS
            .iter()
            .find(|(n, _, _)| *n == name)
            .map(|(_, _, on)| section(out, "effect").trim() == *on),
    })
}

fn read_script(name: &str) -> String {
    let effect = EFFECTS
        .iter()
        .find(|(n, _, _)| *n == name)
        .map_or(String::new(), |(_, probe, _)| {
            format!("echo @effect; {probe}\n")
        });
    format!(
        "echo @set; set -o | to json; echo @flags; echo \"$-\"; echo @test; [ -o {name} ]; echo $?; echo @cond; [[ -o {name} ]]; echo $?\n{effect}"
    )
}

fn names(dir: &Path) -> Result<Vec<String>, Box<dyn std::error::Error>> {
    let out = koa(dir, "set -o | to json")?;
    let rows: Vec<Value> = serde_json::from_str(&out.stdout)?;
    Ok(rows
        .iter()
        .filter_map(|r| r["option"].as_str().map(str::to_string))
        .collect())
}

struct Attempt {
    accepted: bool,
    ignored: bool,
    out: String,
}

fn in_session(dir: &Path, set: &str, tail: &str) -> Result<Attempt, Box<dyn std::error::Error>> {
    let run = koa(dir, &format!("{set}; rc=$?; echo @rc; echo $rc; {tail}"))?;
    Ok(Attempt {
        accepted: section(&run.stdout, "rc").trim() == "0",
        ignored: run.stderr.contains("W_UNSUPPORTED"),
        out: run.stdout,
    })
}

fn invoked(dir: &Path, flags: &[&str], tail: &str) -> Result<Attempt, Box<dyn std::error::Error>> {
    let mut args = flags.to_vec();
    args.extend(["-c", tail]);
    let run = koa_args(dir, &args, "", &[] as &[(&str, &OsStr)])?;
    Ok(Attempt {
        accepted: run.stdout.contains("@set"),
        ignored: false,
        out: run.stdout,
    })
}

const READERS: [&str; 5] = ["set -o", "[ -o ]", "[[ -o ]]", "$-", "effect"];

fn states(got: &Reads) -> [Option<bool>; 5] {
    [got.row, got.test, got.cond, got.flag, got.effect]
}

#[test]
fn every_interface_that_sets_a_shell_option_agrees_with_every_interface_that_reports_it() -> Test {
    let dir = Scratch::new("drift-options")?;
    std::fs::write(dir.join("nf"), "")?;
    let mut found = Vec::new();
    for name in names(&dir)? {
        let tail = read_script(&name);
        let letter = letter(&name);
        let mut enable = vec![(
            "set -o".to_string(),
            in_session(&dir, &format!("set -o {name}"), &tail)?,
        )];
        let probeable = name != "noexec" && name != "onecmd";
        if let Some(l) = letter {
            enable.push((
                format!("set -{l}"),
                in_session(&dir, &format!("set -{l}"), &tail)?,
            ));
            if probeable {
                enable.push((
                    format!("koa -{l}"),
                    invoked(&dir, &[&format!("-{l}")], &tail)?,
                ));
            }
        }
        if probeable {
            enable.push(("koa -o".to_string(), invoked(&dir, &["-o", &name], &tail)?));
        }
        let (accepted, ignored) = (enable[0].1.accepted, enable[0].1.ignored);
        for (via, attempt) in &enable {
            if !ignored && attempt.accepted != accepted {
                found.push(format!(
                    "{name}: `{via}` accepted={} but `set -o` accepted={accepted}",
                    attempt.accepted
                ));
            }
            if !attempt.accepted {
                continue;
            }
            let got = reads(&attempt.out, &name)?;
            for (reader, value) in READERS
                .iter()
                .zip(states(&got))
                .filter(|(r, v)| **r != "effect" || v.is_some())
            {
                let skip = (*reader == "$-" && (letter.is_none() || ignored))
                    || (ignored && via.starts_with("koa"));
                if !skip && value != Some(true) {
                    found.push(format!("{name}: after `{via}` {reader} reports {value:?}"));
                }
            }
        }
        if accepted {
            let off = in_session(&dir, &format!("set -o {name}; set +o {name}"), &tail)?;
            let got = reads(&off.out, &name)?;
            for (reader, value) in READERS
                .iter()
                .zip(states(&got))
                .filter(|(r, v)| **r != "effect" || v.is_some())
            {
                let skip = *reader == "$-" && (letter.is_none() || ignored);
                if !skip && value != Some(false) {
                    found.push(format!("{name}: after `set +o` {reader} reports {value:?}"));
                }
            }
        }
    }
    assert_drift(&found, OPEN_OPTIONS, &found);
    Ok(())
}

const SHOPT_EFFECTS: &[(&str, &str, &str)] = &[
    ("dotglob", "echo *", ".dh nf"),
    ("nullglob", "echo zz*", ""),
];

fn shopt_rows(out: &str) -> Vec<(String, bool)> {
    section(out, "list")
        .lines()
        .filter_map(|l| {
            let (name, state) = l.split_once('\t')?;
            Some((name.trim().to_string(), state.trim() == "on"))
        })
        .collect()
}

fn shopt_tail(name: &str) -> String {
    let effect = SHOPT_EFFECTS
        .iter()
        .find(|(n, _, _)| *n == name)
        .map_or(String::new(), |(_, probe, _)| {
            format!("echo @effect; {probe}\n")
        });
    format!(
        "echo @list; shopt; echo @one; shopt {name}; echo @q; shopt -q {name}; echo $?; echo @set; set -o | to json\n{effect}"
    )
}

fn shopt_state(out: &str, name: &str) -> Vec<(&'static str, Option<bool>)> {
    let list = shopt_rows(out)
        .into_iter()
        .find(|(n, _)| n == name)
        .map(|(_, on)| on);
    let one = section(out, "one")
        .split_once('\t')
        .map(|(_, s)| s.trim() == "on");
    let q = section(out, "q").trim().parse::<i32>().ok().map(|c| c == 0);
    let twin = name.replace('_', "-");
    let row = serde_json::from_str::<Value>(section(out, "set").trim())
        .ok()
        .and_then(|rows| {
            rows.as_array()?
                .iter()
                .find(|r| r["option"] == twin.as_str())
                .and_then(|r| r["enabled"].as_bool())
        });
    let mut states = vec![("shopt", list), ("shopt NAME", one), ("shopt -q", q)];
    if row.is_some() {
        states.push(("set -o twin", row));
    }
    if let Some((_, _, on)) = SHOPT_EFFECTS.iter().find(|(n, _, _)| *n == name) {
        states.push(("effect", Some(section(out, "effect").trim() == *on)));
    }
    states
}

#[test]
fn every_interface_that_sets_a_shopt_option_agrees_with_every_interface_that_reports_it() -> Test {
    let dir = Scratch::new("drift-shopt")?;
    std::fs::write(dir.join("nf"), "")?;
    std::fs::write(dir.join(".dh"), "")?;
    let first = koa(&dir, "shopt")?;
    let listing = shopt_rows(&format!("@list\n{}", first.stdout));
    assert!(listing.len() > 40, "{}", first.stdout);
    let set_names = names(&dir)?;
    let mut found = Vec::new();
    for (name, default) in listing {
        let initial = koa(&dir, &shopt_tail(&name))?;
        for (reader, state) in shopt_state(&initial.stdout, &name) {
            if state != Some(default) {
                found.push(format!(
                    "{name}: initially `shopt` says {default} but {reader} reports {state:?}"
                ));
            }
        }
        let twin = name.replace('_', "-");
        let mut setters = vec![
            (format!("shopt -s {name}"), true),
            (format!("shopt -u {name}"), false),
        ];
        if set_names.contains(&twin) {
            setters.push((format!("set -o {twin}"), true));
            setters.push((format!("set +o {twin}"), false));
        }
        for (setter, want) in setters {
            let script = format!("{setter}; rc=$?; echo @rc; echo $rc; {}", shopt_tail(&name));
            let run = koa(&dir, &script)?;
            if section(&run.stdout, "rc").trim() != "0" {
                found.push(format!("{name}: `{setter}` refused"));
                continue;
            }
            for (reader, state) in shopt_state(&run.stdout, &name) {
                if state != Some(want) {
                    found.push(format!(
                        "{name}: after `{setter}` {reader} reports {state:?}"
                    ));
                }
            }
        }
    }
    assert_drift(&found, OPEN_SHOPT, &found);
    Ok(())
}

const VALUES: &[&str] = &[
    "plain",
    "",
    "a b",
    "$HOME `id` $(id)",
    "it's",
    "say \"hi\"",
    "back\\slash",
    "line1\nline2",
    "tab\there",
    "trailing newline\n",
    "cr\rhere",
    "*?[a]~#!%=;&|<>(){}",
    "-dash",
    "na\u{ef}ve \u{1f600}",
    "\u{1}ctl\u{7f}",
];

fn ansi_c(value: &str) -> String {
    let mut out = String::from("$'");
    for byte in value.bytes() {
        match byte {
            b'\'' => out.push_str("\\'"),
            b'\\' => out.push_str("\\\\"),
            0x20..=0x7e => out.push(byte as char),
            other => out.push_str(&format!("\\x{other:02x}")),
        }
    }
    out.push('\'');
    out
}

enum Oracle {
    Value,
    Stable,
}

struct Producer {
    name: &'static str,
    assign: &'static str,
    show: &'static str,
    oracle: Oracle,
}

const PRODUCERS: &[Producer] = &[
    Producer {
        name: "declare -p",
        assign: "qv=VALUE",
        show: "declare -p qv",
        oracle: Oracle::Value,
    },
    Producer {
        name: "typeset -p",
        assign: "qv=VALUE",
        show: "typeset -p qv",
        oracle: Oracle::Value,
    },
    Producer {
        name: "declare -x -p",
        assign: "qv=VALUE; export qv",
        show: "declare -x -p qv",
        oracle: Oracle::Value,
    },
    Producer {
        name: "export -p NAME",
        assign: "qv=VALUE; export qv",
        show: "export -p qv",
        oracle: Oracle::Value,
    },
    Producer {
        name: "readonly -p NAME",
        assign: "qv=VALUE; readonly qv",
        show: "readonly -p qv",
        oracle: Oracle::Value,
    },
    Producer {
        name: "printf %q",
        assign: "qv=VALUE",
        show: "printf 'qv=%q\\n' \"$qv\"",
        oracle: Oracle::Value,
    },
    Producer {
        name: "${x@Q}",
        assign: "qv=VALUE",
        show: "echo \"qv=${qv@Q}\"",
        oracle: Oracle::Value,
    },
    Producer {
        name: "set",
        assign: "qv=VALUE",
        show: "set | grep -a '^qv='",
        oracle: Oracle::Value,
    },
    Producer {
        name: "alias",
        assign: "alias qz=VALUE",
        show: "alias qz",
        oracle: Oracle::Stable,
    },
    Producer {
        name: "trap -p",
        assign: "trap VALUE USR1",
        show: "trap -p",
        oracle: Oracle::Stable,
    },
];

const HEX: &str = "printf '%s' \"$qv\" | od -An -tx1";

#[test]
fn every_writer_of_shell_syntax_quotes_values_so_that_reading_them_back_restores_them() -> Test {
    let dir = Scratch::new("drift-quoting")?;
    let mut found: BTreeMap<String, String> = BTreeMap::new();
    for value in VALUES {
        let quoted = ansi_c(value);
        for p in PRODUCERS {
            let assign = p.assign.replace("VALUE", &quoted);
            let first = koa(&dir, &format!("{assign}; {} > code1; {HEX} > hex1", p.show))?;
            let second = koa(
                &dir,
                &format!("source ./code1; {} > code2; {HEX} > hex2", p.show),
            )?;
            let read = |f: &str| {
                String::from_utf8_lossy(&std::fs::read(dir.join(f)).unwrap_or_default())
                    .into_owned()
            };
            let failure = if !first.stderr.is_empty() {
                Some(format!(
                    "cannot write: {}",
                    first.stderr.lines().next().unwrap_or("")
                ))
            } else if !second.stderr.is_empty() {
                Some(format!(
                    "cannot read back: {}",
                    second.stderr.lines().next().unwrap_or("")
                ))
            } else if matches!(p.oracle, Oracle::Value) && read("hex1") != read("hex2") {
                Some("reading it back changes the value".to_string())
            } else if matches!(p.oracle, Oracle::Stable) && read("code1") != read("code2") {
                Some("writing it twice gives different text".to_string())
            } else {
                None
            };
            if let Some(failure) = failure {
                found
                    .entry(format!("{}: {failure}", p.name))
                    .or_insert_with(|| format!("{value:?} wrote {:?}", read("code1")));
            }
        }
    }
    let keys: Vec<String> = found.keys().cloned().collect();
    let examples: Vec<String> = found.iter().map(|(k, v)| format!("{k} ({v})")).collect();
    assert_drift(&keys, OPEN_QUOTING, &examples);
    Ok(())
}

fn assert_drift(found: &[String], known: &[&str], detail: &[String]) {
    let new: Vec<_> = found
        .iter()
        .filter(|f| !known.contains(&f.as_str()))
        .collect();
    let fixed: Vec<_> = known
        .iter()
        .filter(|k| !found.iter().any(|f| f == **k))
        .collect();
    assert!(
        new.is_empty() && fixed.is_empty(),
        "new drift: {new:#?}\nno longer drifting, delete from the open list: {fixed:#?}\nall findings:\n{}",
        detail.join("\n")
    );
}

const OPEN_QUOTING: &[&str] = &[
    "declare -p: cannot read back: koa: E_DECLARE: declare: can only be used in a function",
    "declare -x -p: cannot read back: koa: E_DECLARE: declare: can only be used in a function",
    "export -p NAME: reading it back changes the value",
    "readonly -p NAME: reading it back changes the value",
    "typeset -p: cannot read back: koa: E_DECLARE: declare: can only be used in a function",
];

const OPEN_OPTIONS: &[&str] = &[
    "noclobber: after `set -o` $- reports Some(false)",
    "noclobber: after `set -C` $- reports Some(false)",
    "noclobber: after `koa -C` $- reports Some(false)",
    "noclobber: after `koa -o` $- reports Some(false)",
];

const OPEN_SHOPT: &[&str] = &[
    "interactive_comments: after `shopt -u interactive_comments` set -o twin reports Some(true)",
    "interactive_comments: after `set +o interactive-comments` shopt reports Some(true)",
    "interactive_comments: after `set +o interactive-comments` shopt NAME reports Some(true)",
    "interactive_comments: after `set +o interactive-comments` shopt -q reports Some(true)",
];

const SAMPLES: &[(&str, &str)] = &[
    ("pushd", "pushd /tmp"),
    ("popd", "pushd /tmp; popd"),
    ("dirs", "dirs"),
    ("pwd", "pwd"),
    ("env", "env"),
    ("ls", "ls"),
    ("stat", "stat f"),
    ("cat", "cat f"),
    ("head", "head f"),
    ("tail", "tail f"),
    ("find", "find ."),
    ("grep", "grep a f"),
    ("patch", "patch f 1:TAG b"),
    ("ps", "ps"),
    ("type", "type ls"),
    ("count", "ls | count"),
    ("group-by", "ls | group-by kind"),
    ("schema", "ls | schema"),
    ("stats", "ls | stats size"),
    ("set", "set -o"),
    ("undo", "echo x > u; echo y > u; undo"),
    ("redo", "echo x > u; undo; redo"),
    ("rollback", "echo x > u; rollback tx_001"),
    ("tx-log", "echo x > u; tx-log"),
    ("help", "help"),
    ("history", "history"),
];

const OPEN_HELP: &[&str] =
    &["dirs: help lists [\"index\", \"path\"] but the command produces [\"line\"]"];

#[test]
fn help_lists_the_columns_each_table_builtin_actually_produces() -> Test {
    let dir = Scratch::new("drift-help")?;
    std::fs::write(dir.join("f"), "a\n")?;
    let history = dir.join(".koa_history");
    std::fs::write(
        &history,
        "{\"command\":\"ls\",\"cwd\":\"/\",\"exit_code\":0,\"timestamp\":1}\n",
    )?;
    std::fs::set_permissions(
        &history,
        std::os::unix::fs::PermissionsExt::from_mode(0o600),
    )?;
    let tag = shell_value::hashline_tag("a");
    let help: Vec<Value> = serde_json::from_str(&koa(&dir, "help | to json")?.stdout)?;
    let mut found = Vec::new();
    for row in &help {
        let (Some(name), Some(columns)) = (row["command"].as_str(), row["columns"].as_str()) else {
            continue;
        };
        if columns.is_empty() {
            continue;
        }
        let listed: Vec<&str> = columns.split(", ").collect();
        let Some((_, sample)) = SAMPLES.iter().find(|(n, _)| *n == name) else {
            found.push(format!("{name}: no sample invocation in SAMPLES"));
            continue;
        };
        let sample = sample.replace("TAG", &tag);
        let (setup, last) = sample.rsplit_once("; ").unwrap_or(("true", &sample));
        let script = format!("{{ {setup}; }} > /dev/null; {last} | schema | to json");
        let run = koa(&dir, &script)?;
        let produced: Vec<String> = serde_json::from_str::<Vec<Value>>(&run.stdout)
            .map_err(|e| format!("{name}: `{script}`: {e}: {} {}", run.stdout, run.stderr))?
            .iter()
            .filter_map(|r| r["column"].as_str().map(str::to_string))
            .collect();
        if produced != listed {
            found.push(format!(
                "{name}: help lists {listed:?} but the command produces {produced:?}"
            ));
        }
    }
    assert!(help.len() > 40, "{help:?}");
    assert_drift(&found, OPEN_HELP, &found);
    Ok(())
}

const TAG_LINES: &[&str] = &[
    "",
    "a",
    "beta",
    " leading and trailing ",
    "tab\there",
    "na\u{ef}ve",
    "\u{1f600} emoji",
    "{\"k\": [1, 2]}",
    "back\\slash \"quoted\"",
    "carriage\r",
    "no-eol",
];

#[test]
fn every_implementation_of_the_line_hash_tag_computes_the_same_tag() -> Test {
    let dir = Scratch::new("drift-tags")?;
    let mut content = TAG_LINES[..TAG_LINES.len() - 1].join("\n");
    content.push('\n');
    content.push_str(TAG_LINES[TAG_LINES.len() - 1]);
    std::fs::write(dir.join("f"), &content)?;
    let mut found = Vec::new();

    let table = |command: &str| -> Result<Vec<String>, Box<dyn std::error::Error>> {
        let run = koa(&dir, &format!("{command} | to json"))?;
        let rows: Vec<Value> = serde_json::from_str(&run.stdout)
            .map_err(|e| format!("{command}: {e}: {}", run.stderr))?;
        Ok(rows
            .iter()
            .map(|r| r["hash"].as_str().unwrap_or("").to_string())
            .collect())
    };
    let cat = table("cat f")?;
    let head = table("head -n 100 f")?;
    let tail = table("tail -n 100 f")?;
    let grep = table("grep -n '' f")?;
    assert_eq!(cat.len(), TAG_LINES.len(), "{cat:?}");

    for (i, line) in TAG_LINES.iter().enumerate() {
        let rust = shell_value::hashline_tag(line);
        let patch = koa(
            &dir,
            &format!("patch --what-if f {}:{} {}", i + 1, cat[i], ansi_c(line)),
        )?;
        let tags = [
            ("cat", cat[i].as_str()),
            ("head", head.get(i).map_or("", String::as_str)),
            ("tail", tail.get(i).map_or("", String::as_str)),
            ("grep", grep.get(i).map_or("", String::as_str)),
            ("shell_value::hashline_tag", rust.as_str()),
        ];
        for (who, tag) in tags {
            if tag != cat[i] {
                found.push(format!(
                    "line {line:?}: {who} says {tag:?}, cat says {:?}",
                    cat[i]
                ));
            }
        }
        if patch.code != 0 {
            found.push(format!(
                "line {line:?}: patch refuses the tag cat printed: {}",
                patch.stderr
            ));
        }
    }

    assert_drift(&found, &[], &found);
    Ok(())
}
