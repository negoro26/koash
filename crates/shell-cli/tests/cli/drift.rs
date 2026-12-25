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

const HELP_LETTER: char = 'h';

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
    shellopts: Option<bool>,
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
    let shellopts = section(out, "shellopts")
        .trim()
        .split(':')
        .any(|listed| listed == name);
    let flag = letter(name).map(|l| section(out, "flags").contains(l));
    Ok(Reads {
        row,
        test: status("test"),
        cond: status("cond"),
        flag,
        shellopts: Some(shellopts),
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
        "echo @set; set -o | to json; echo @flags; echo \"$-\"; echo @test; [ -o {name} ]; echo $?; echo @cond; [[ -o {name} ]]; echo $?; echo @shellopts; echo \"$SHELLOPTS\"\n{effect}"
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

fn batch(
    dir: &Path,
    scripts: &[String],
) -> Result<Vec<(String, String)>, Box<dyn std::error::Error>> {
    let work = Scratch::new(&format!("drift-batch-{}", scripts.len()))?;
    let mut combined = String::new();
    for (i, script) in scripts.iter().enumerate() {
        let out = work.join(format!("o{i}")).display().to_string();
        let err = work.join(format!("e{i}")).display().to_string();
        combined.push_str(&format!("(\n{script}\n) > {out} 2> {err}\n"));
    }
    koa(dir, &combined)?;
    scripts
        .iter()
        .enumerate()
        .map(|(i, _)| {
            let out =
                String::from_utf8_lossy(&std::fs::read(work.join(format!("o{i}")))?).into_owned();
            let err =
                String::from_utf8_lossy(&std::fs::read(work.join(format!("e{i}")))?).into_owned();
            Ok((out, err))
        })
        .collect()
}

fn attempt_of((out, err): (String, String)) -> Attempt {
    Attempt {
        accepted: section(&out, "rc").trim() == "0",
        ignored: err.contains("W_UNSUPPORTED"),
        out,
    }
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

const READERS: [&str; 6] = ["set -o", "[ -o ]", "[[ -o ]]", "$-", "$SHELLOPTS", "effect"];

fn states(got: &Reads) -> [Option<bool>; 6] {
    [
        got.row,
        got.test,
        got.cond,
        got.flag,
        got.shellopts,
        got.effect,
    ]
}

#[test]
fn every_interface_that_sets_a_shell_option_agrees_with_every_interface_that_reports_it() -> Test {
    let dir = Scratch::new("drift-options")?;
    std::fs::write(dir.join("nf"), "")?;
    let option_names = names(&dir)?;
    let mut scripts = Vec::new();
    let mut layout = Vec::new();
    for name in &option_names {
        let tail = read_script(name);
        let l = letter(name);
        let set_o = scripts.len();
        scripts.push(format!("set -o {name}; rc=$?; echo @rc; echo $rc; {tail}"));
        let set_l = l.map(|ch| {
            let idx = scripts.len();
            scripts.push(format!("set -{ch}; rc=$?; echo @rc; echo $rc; {tail}"));
            idx
        });
        let off = scripts.len();
        scripts.push(format!(
            "set -o {name}; set +o {name}; rc=$?; echo @rc; echo $rc; {tail}"
        ));
        layout.push((name, tail, l, set_o, set_l, off));
    }
    let mut results: Vec<Option<(String, String)>> =
        batch(&dir, &scripts)?.into_iter().map(Some).collect();
    let mut take = |i: usize| attempt_of(results[i].take().unwrap_or_default());
    let mut found = Vec::new();
    for (name, tail, letter, set_o, set_l, off) in layout {
        let mut enable = vec![("set -o".to_string(), take(set_o))];
        let probeable = name != "noexec" && name != "onecmd";
        if let (Some(l), Some(idx)) = (letter, set_l) {
            enable.push((format!("set -{l}"), take(idx)));
            if probeable && l != HELP_LETTER {
                enable.push((
                    format!("koa -{l}"),
                    invoked(&dir, &[&format!("-{l}")], &tail)?,
                ));
            }
        }
        if probeable {
            enable.push(("koa -o".to_string(), invoked(&dir, &["-o", name], &tail)?));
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
            let got = reads(&attempt.out, name)?;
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
            let off = take(off);
            let got = reads(&off.out, name)?;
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
    assert_drift(&found, &[], &found);
    Ok(())
}

const SHOPT_EFFECTS: &[(&str, &str, &str)] = &[
    ("dotglob", "echo *", ".dh nf"),
    ("nullglob", "echo zz*", ""),
    ("failglob", "echo zz*", ""),
    ("nocaseglob", "echo NF*", "nf"),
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
        "echo @list; shopt; echo @one; shopt {name}; echo @q; shopt -q {name}; echo $?; echo @set; set -o | to json; echo @bashopts; echo \"$BASHOPTS\"\n{effect}"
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
    let bashopts = section(out, "bashopts")
        .trim()
        .split(':')
        .any(|listed| listed == name);
    let mut states = vec![
        ("shopt", list),
        ("shopt NAME", one),
        ("shopt -q", q),
        ("$BASHOPTS", Some(bashopts)),
    ];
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
    let mut scripts = Vec::new();
    let mut layout = Vec::new();
    for (name, default) in listing {
        let tail = shopt_tail(&name);
        let init_idx = scripts.len();
        scripts.push(tail.clone());
        let twin = name.replace('_', "-");
        let mut setters = vec![
            (format!("shopt -s {name}"), true),
            (format!("shopt -u {name}"), false),
        ];
        if set_names.contains(&twin) {
            setters.push((format!("set -o {twin}"), true));
            setters.push((format!("set +o {twin}"), false));
        }
        let setter_idxs: Vec<_> = setters
            .into_iter()
            .map(|(setter, want)| {
                let idx = scripts.len();
                scripts.push(format!("{setter}; rc=$?; echo @rc; echo $rc; {tail}"));
                (setter, want, idx)
            })
            .collect();
        layout.push((name, default, init_idx, setter_idxs));
    }
    let results = batch(&dir, &scripts)?;
    let mut found = Vec::new();
    for (name, default, init_idx, setter_idxs) in layout {
        for (reader, state) in shopt_state(&results[init_idx].0, &name) {
            if state != Some(default) {
                found.push(format!(
                    "{name}: initially `shopt` says {default} but {reader} reports {state:?}"
                ));
            }
        }
        for (setter, want, idx) in setter_idxs {
            let (out, err) = &results[idx];
            let accepted = section(out, "rc").trim() == "0";
            if !accepted && want == default {
                found.push(format!("{name}: `{setter}` refused its default state"));
            }
            if !accepted && err.is_empty() {
                found.push(format!("{name}: `{setter}` refused silently"));
            }
            let expected = if accepted { want } else { default };
            for (reader, state) in shopt_state(out, &name) {
                if state != Some(expected) {
                    found.push(format!(
                        "{name}: after `{setter}` {reader} reports {state:?}"
                    ));
                }
            }
        }
    }
    assert_drift(&found, &[], &found);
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
        name: "export -p",
        assign: "qv=VALUE; export qv",
        show: "export -p | grep -a '^declare -x qv='",
        oracle: Oracle::Value,
    },
    Producer {
        name: "readonly -p",
        assign: "qv=VALUE; readonly qv",
        show: "readonly -p | grep -a '^declare -r qv='",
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
        assign: "trap -- VALUE USR1",
        show: "trap -p",
        oracle: Oracle::Stable,
    },
];

const HEX: &str = "printf '%s' \"$qv\" | od -An -tx1";

#[test]
fn every_writer_of_shell_syntax_quotes_values_so_that_reading_them_back_restores_them() -> Test {
    let dir = Scratch::new("drift-quoting")?;
    let work = Scratch::new("drift-quoting-files")?;
    let mut first_scripts = Vec::new();
    let mut second_scripts = Vec::new();
    let mut cases = Vec::new();
    for value in VALUES {
        let quoted = ansi_c(value);
        for p in PRODUCERS {
            let i = cases.len();
            let c1 = work.join(format!("c1_{i}")).display().to_string();
            let h1 = work.join(format!("h1_{i}")).display().to_string();
            let c2 = work.join(format!("c2_{i}")).display().to_string();
            let h2 = work.join(format!("h2_{i}")).display().to_string();
            let assign = p.assign.replace("VALUE", &quoted);
            first_scripts.push(format!("{assign}; {} > {c1}; {HEX} > {h1}", p.show));
            second_scripts.push(format!("source {c1}; {} > {c2}; {HEX} > {h2}", p.show));
            cases.push((value, p, c1, h1, c2, h2));
        }
    }
    let firsts = batch(&dir, &first_scripts)?;
    let seconds = batch(&dir, &second_scripts)?;
    let read =
        |path: &str| String::from_utf8_lossy(&std::fs::read(path).unwrap_or_default()).into_owned();
    let mut found: BTreeMap<String, String> = BTreeMap::new();
    for (i, (value, p, c1, h1, c2, h2)) in cases.into_iter().enumerate() {
        let first_err = &firsts[i].1;
        let second_err = &seconds[i].1;
        let failure = if !first_err.is_empty() {
            Some(format!(
                "cannot write: {}",
                first_err.lines().next().unwrap_or("")
            ))
        } else if !second_err.is_empty() {
            Some(format!(
                "cannot read back: {}",
                second_err.lines().next().unwrap_or("")
            ))
        } else if matches!(p.oracle, Oracle::Value) && read(&h1) != read(&h2) {
            Some("reading it back changes the value".to_string())
        } else if matches!(p.oracle, Oracle::Stable) && read(&c1) != read(&c2) {
            Some("writing it twice gives different text".to_string())
        } else {
            None
        };
        if let Some(failure) = failure {
            found
                .entry(format!("{}: {failure}", p.name))
                .or_insert_with(|| format!("{value:?} wrote {:?}", read(&c1)));
        }
    }
    let keys: Vec<String> = found.keys().cloned().collect();
    let examples: Vec<String> = found.iter().map(|(k, v)| format!("{k} ({v})")).collect();
    assert_drift(&keys, &[], &examples);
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
    let tag = shell_core::value::hashline_tag("a");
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
    assert_drift(&found, &[], &found);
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
        let rust = shell_core::value::hashline_tag(line);
        let patch = koa(
            &dir,
            &format!("patch --what-if f {}:{} {}", i + 1, cat[i], ansi_c(line)),
        )?;
        let tags = [
            ("cat", cat[i].as_str()),
            ("head", head.get(i).map_or("", String::as_str)),
            ("tail", tail.get(i).map_or("", String::as_str)),
            ("grep", grep.get(i).map_or("", String::as_str)),
            ("shell_core::value::hashline_tag", rust.as_str()),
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
