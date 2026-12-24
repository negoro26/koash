#![expect(
    clippy::disallowed_methods,
    reason = "test fixtures are built in private temp dirs and helper programs are spawned directly"
)]
use std::fs;
use std::io;
use std::path::Path;
use std::process::Output;

use crate::common::{KOA, RpcClient, Scratch, Test as Check, hermetic, koa_cmd};

fn scratch(name: &str) -> Result<Scratch, Box<dyn std::error::Error>> {
    Scratch::new(&format!("fusion-{name}"))
}

fn koa(cwd: &Path, script: &str) -> io::Result<Output> {
    koa_cmd(cwd, script).output()
}

fn numbered(count: usize, newline: &str, width: usize) -> Vec<u8> {
    (0..count)
        .map(|i| format!("line {i} {}{newline}", "x".repeat(i % width)))
        .collect::<String>()
        .into_bytes()
}

fn write_files(dir: &Path, files: &[(&str, Vec<u8>)]) -> io::Result<()> {
    for (name, bytes) in files {
        fs::write(dir.join(name), bytes)?;
    }
    Ok(())
}

fn assert_equiv(
    dir: &Path,
    flags: &[&str],
    fused_script: &str,
    plain_script: &str,
    label: &str,
) -> io::Result<()> {
    let run = |script: &str| {
        if flags.is_empty() {
            koa(dir, script)
        } else {
            hermetic(KOA, dir).args(flags).args(["-c", script]).output()
        }
    };
    let (fused, plain) = (run(fused_script)?, run(plain_script)?);
    let plain_out = String::from_utf8_lossy(&plain.stdout);
    assert!(!plain_out.is_empty(), "{label} printed nothing");
    assert_eq!(
        String::from_utf8_lossy(&fused.stdout),
        plain_out,
        "stdout differs for {label}"
    );
    assert_eq!(
        String::from_utf8_lossy(&fused.stderr).replace("KOA_TWIN=1 ", ""),
        String::from_utf8_lossy(&plain.stderr).replace("KOA_TWIN=1 ", ""),
        "stderr differs for {label}"
    );
    assert_eq!(fused.status.code(), plain.status.code());
    Ok(())
}

fn fixtures(dir: &Path) -> io::Result<()> {
    write_files(
        dir,
        &[
            ("empty", Vec::new()),
            ("nl", b"\n".to_vec()),
            ("nonl", b"a".to_vec()),
            ("one", b"a\n".to_vec()),
            ("blanks", b"a\n\n\n".to_vec()),
            ("crlf", b"a\r\nb\r\n\r\nc".to_vec()),
            ("bad", b"ok\n\xff\xfe\nend\xc3".to_vec()),
            ("big", numbered(3000, "\n", 50)),
            ("bigcrlf", numbered(2500, "\r\n", 60)),
            ("bignonl", {
                let mut bytes = numbered(2000, "\n", 40);
                bytes.pop();
                bytes
            }),
            ("longhead", {
                let mut bytes = vec![b'h'; 70_000];
                bytes.extend_from_slice(b"\nmid\nend\n");
                bytes
            }),
            ("longtail", {
                let mut bytes = b"top\nmid\n".to_vec();
                bytes.extend(std::iter::repeat_n(b't', 150_000));
                bytes
            }),
        ],
    )?;
    fs::create_dir(dir.join("dir"))
}

const FILE_SETS: [&str; 22] = [
    "empty",
    "nl",
    "nonl",
    "one",
    "blanks",
    "crlf",
    "bad",
    "big",
    "bigcrlf",
    "bignonl",
    "longhead",
    "longtail",
    "dir",
    "missing",
    "one crlf big",
    "big empty bad",
    "empty empty empty",
    "missing one nonl",
    "dir big",
    "big dir",
    "bad missing bignonl",
    "nonl nonl nonl",
];

const COUNTS: [&str; 7] = ["0", "1", "2", "3", "7", "1000", "99999999999"];

fn verbs(n: &str) -> Vec<String> {
    vec![
        format!("first {n}"),
        format!("last {n}"),
        format!("skip {n}"),
        format!("head -n {n}"),
        format!("tail -n {n}"),
        format!("tail -n +{n}"),
        format!("head -{n}"),
        format!("tail -{n}"),
        format!("tail -n+{n}"),
    ]
}

fn script(files: &str, verb: &str, tail: &str, twin: bool) -> String {
    let middle = if twin { "| cat " } else { "" };
    COUNTS
        .iter()
        .flat_map(|n| verbs(n))
        .filter(|v| v.starts_with(verb))
        .map(|v| format!("cat {files} {middle}| {v}{tail}; echo \"status=$?\"\n"))
        .collect()
}

#[test]
fn fused_windows_match_unfused_pipelines() -> Check {
    let dir = scratch("differential")?;
    fixtures(&dir)?;
    let shapes = FILE_SETS
        .iter()
        .flat_map(|files| ["first", "last", "skip"].map(|verb| (*files, verb)));
    let spellings = ["head", "tail"].map(|verb| ("one crlf big", verb));
    for (files, verb) in shapes.chain(spellings) {
        assert_equiv(
            &dir,
            &[],
            &script(files, verb, "", false),
            &script(files, verb, "", true),
            &format!("`cat {files} | {verb}`"),
        )?;
    }
    Ok(())
}

#[test]
fn fused_windows_match_unfused_json_output() -> Check {
    let dir = scratch("json")?;
    fixtures(&dir)?;
    for files in FILE_SETS {
        let whole = |middle: &str| format!("cat {files} {middle}| to json; echo \"status=$?\"");
        let label = format!("`cat {files} | to json`");
        assert_equiv(&dir, &[], &whole(""), &whole("| cat "), &label)?;
    }
    for files in ["one crlf big", "bad missing bignonl", "longtail", "big dir"] {
        for verb in ["first", "last", "skip"] {
            assert_equiv(
                &dir,
                &[],
                &script(files, verb, " | to json", false),
                &script(files, verb, " | to json", true),
                &format!("`cat {files} | {verb} | to json`"),
            )?;
        }
    }
    Ok(())
}

#[test]
fn fused_windows_keep_line_numbers_across_files() -> Check {
    let dir = scratch("numbers")?;
    fs::write(dir.join("a"), "a1\na2\na3\n")?;
    fs::write(dir.join("b"), "b1\nb2\nb3\nb4")?;
    let rows = |script: &str| -> Result<Vec<(String, u64)>, Box<dyn std::error::Error>> {
        let out = koa(&dir, script)?;
        let json: Vec<serde_json::Value> = serde_json::from_slice(&out.stdout)?;
        Ok(json
            .iter()
            .filter_map(|row| Some((row["file"].as_str()?.to_string(), row["line"].as_u64()?)))
            .collect())
    };
    let pair = |file: &str, line| (file.to_string(), line);
    assert_eq!(
        rows("cat a b | last 5 | to json")?,
        [
            pair("a", 3),
            pair("b", 1),
            pair("b", 2),
            pair("b", 3),
            pair("b", 4)
        ]
    );
    assert_eq!(
        rows("cat a b | skip 5 | to json")?,
        [pair("b", 3), pair("b", 4)]
    );
    assert_eq!(
        rows("cat a b | first 4 | to json")?,
        [pair("a", 1), pair("a", 2), pair("a", 3), pair("b", 1)]
    );
    Ok(())
}

fn ls_fixtures(dir: &Path) -> io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::symlink;
    let files: [(&str, usize); 24] = [
        ("a.txt", 3),
        ("b.txt", 40),
        ("c.rs", 0),
        ("Makefile", 7),
        ("README.md", 100),
        (".hidden", 1),
        (".dot.rs", 2),
        ("2", 5),
        ("9", 6),
        ("10", 8),
        ("x.tar.gz", 9),
        ("noext", 11),
        ("trailing.", 12),
        ("sp ace.txt", 13),
        ("\u{e9}t\u{e9}.txt", 14),
        ("UPPER.TXT", 15),
        ("1e3", 16),
        ("0x10", 17),
        ("a.b.c.d", 18),
        ("same1.log", 19),
        ("same2.log", 19),
        ("same3.log", 19),
        ("same4.log", 19),
        ("..dots", 20),
    ];
    for (name, len) in files {
        fs::write(dir.join(name), "x".repeat(len))?;
    }
    fs::write(dir.join(std::ffi::OsStr::from_bytes(b"\xff\xfe.bin")), "b")?;
    for sub in ["dir1", "dir2.d", "emptydir", "sub"] {
        fs::create_dir(dir.join(sub))?;
    }
    symlink("a.txt", dir.join("link-file"))?;
    symlink("dir1", dir.join("link-dir"))?;
    symlink("nowhere", dir.join("link-dangling"))?;
    for (name, len) in [("n1.txt", 1), ("n2.rs", 2), (".h", 3), ("z", 4)] {
        fs::write(dir.join("sub").join(name), "y".repeat(len))?;
    }
    let _ = hermetic("mkfifo", dir).arg(dir.join("fifo")).status();
    Ok(())
}

const LS_WHERE: [&str; 13] = [
    "where kind == file",
    "where kind != dir",
    "where kind == symlink",
    "where ext == txt",
    "where ext != txt",
    "where name > c",
    "where name <= 9",
    "where name contains a",
    "where name == 10",
    "where name =~ .",
    "where ext == nope",
    "where size > 5",
    "where nope == 1",
];

const LS_SORT: [&str; 7] = [
    "sort-by name",
    "sort-by --desc name",
    "sort_by ext",
    "sort-by -r kind",
    "sort-by size",
    "sort-by nope",
    "sort-by",
];

const LS_WINDOW: [&str; 10] = [
    "first",
    "first 1",
    "first 3",
    "first 0",
    "first x",
    "last",
    "last 2",
    "skip 2",
    "skip 1000",
    "last 99999999999999999999",
];

fn ls_chains() -> Vec<String> {
    let filters: Vec<&str> = [""].into_iter().chain(LS_WHERE).collect();
    let sorts: Vec<&str> = [""].into_iter().chain(LS_SORT).collect();
    let windows: Vec<&str> = [""].into_iter().chain(LS_WINDOW).collect();
    let mut chains = Vec::new();
    for (i, filter) in filters.iter().enumerate() {
        for (j, sort) in sorts.iter().enumerate() {
            let window = windows[(i + j) % windows.len()];
            let chain: String = [*filter, *sort, window]
                .iter()
                .filter(|stage| !stage.is_empty())
                .map(|stage| format!(" | {stage}"))
                .collect();
            if !chain.is_empty() {
                chains.push(chain);
            }
        }
    }
    for (a, b, c) in [
        ("where kind == file", "where ext == txt", "first 1"),
        ("where kind == file", "first 5", "where name > c"),
        ("first 6", "sort-by name", "last 2"),
        ("skip 3", "first 4", "skip 1"),
        ("where kind == file", "sort-by name", "where size > 5"),
        ("sort-by --desc name", "where kind == file", "first 2"),
        (
            "where kind == file and ext == txt",
            "sort-by --desc name",
            "first 3",
        ),
        ("where kind == dir or ext == txt", "sort-by ext", "last 2"),
        ("where kind == dir or ext == txt", "first 3", "last 1"),
        (
            "where name > c and name <= 9 or kind == symlink",
            "first 5",
            "skip 1",
        ),
        ("where kind == file and size > 5", "sort-by name", "first 3"),
        ("where kind == dir or size > 5", "sort-by size", "last 2"),
        ("where nope == 1 or kind == file", "first 4", "skip 1"),
    ] {
        chains.push(format!(" | {a} | {b} | {c}"));
    }
    chains
}

const LS_VARIANTS: [&str; 23] = [
    "ls",
    "ls -a",
    "ls -A",
    "ls -r",
    "ls -ar",
    "ls -l",
    "ls -1h",
    "ls sub",
    "ls -a sub",
    "ls emptydir",
    "ls missing",
    "ls a.txt",
    "ls . sub",
    "ls link-dir",
    "ls --force",
    "ls --file",
    "ls --dir",
    "ls --filter '*.txt'",
    "ls -R sub",
    "ls --depth 1",
    "ls --name",
    "dir -a",
    "gci sub",
];

fn ls_script(ls: &str, chains: &[String], tail: &str, twin: bool) -> String {
    let marker = if twin { "KOA_TWIN=1 " } else { "" };
    chains
        .iter()
        .map(|chain| format!("{marker}{ls}{chain}{tail}; echo \"status=$?\"\n"))
        .collect()
}

fn assert_ls_same(dir: &Path, flags: &[&str], ls: &str, chains: &[String], tail: &str) -> Check {
    assert_equiv(
        dir,
        flags,
        &ls_script(ls, chains, tail, false),
        &ls_script(ls, chains, tail, true),
        &format!("`{ls}{tail}` {flags:?}"),
    )?;
    Ok(())
}

#[test]
fn late_materialized_ls_matches_unfused_text() -> Check {
    let dir = scratch("ls-text")?;
    ls_fixtures(&dir)?;
    let chains = ls_chains();
    for ls in LS_VARIANTS {
        assert_ls_same(&dir, &[], ls, &chains, "")?;
    }
    Ok(())
}

#[test]
fn late_materialized_ls_matches_unfused_tables_and_json() -> Check {
    let dir = scratch("ls-render")?;
    ls_fixtures(&dir)?;
    let chains = ls_chains();
    for ls in ["ls", "ls -ar", "ls sub", "ls emptydir", "ls missing"] {
        assert_ls_same(&dir, &["--tsp"], ls, &chains, "")?;
        assert_ls_same(&dir, &[], ls, &chains, " | to json")?;
        assert_ls_same(&dir, &[], ls, &chains, " | to compact")?;
    }
    Ok(())
}

#[test]
fn late_materialized_ls_matches_unfused_rpc() -> Check {
    let dir = scratch("ls-rpc")?;
    ls_fixtures(&dir)?;
    let chains: Vec<String> = ls_chains().into_iter().step_by(3).collect();
    let run = |twin: bool| -> Result<Vec<serde_json::Value>, Box<dyn std::error::Error>> {
        let (mut rpc, sid) = RpcClient::session(&dir)?;
        let marker = if twin { "KOA_TWIN=1 " } else { "" };
        let mut all = Vec::new();
        for ls in ["ls", "ls -a sub", "ls missing"] {
            for chain in &chains {
                for mut event in rpc.exec(&sid, &format!("{marker}{ls}{chain}"), None)? {
                    if event["event"] == "process_spawned" {
                        continue;
                    }
                    event["duration_ms"] = serde_json::Value::Null;
                    event["id"] = serde_json::Value::Null;
                    all.push(event);
                }
            }
        }
        Ok(all)
    };
    let (fused, plain) = (run(false)?, run(true)?);
    assert!(fused.len() > chains.len());
    assert_eq!(fused, plain);
    Ok(())
}

#[test]
fn late_materialized_ls_reports_stat_failures_like_the_unfused_path() -> Check {
    use std::os::unix::fs::PermissionsExt;
    let dir = scratch("ls-unstatable")?;
    ls_fixtures(&dir)?;
    let locked = dir.join("locked");
    fs::create_dir(&locked)?;
    for name in ["p", "q.txt", "r.rs"] {
        fs::write(locked.join(name), "z")?;
    }
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o444))?;
    let chains = ls_chains();
    let outcome = assert_ls_same(&dir, &[], "ls locked", &chains, "");
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o755))?;
    outcome
}

fn grep_fixtures(dir: &Path) -> io::Result<()> {
    let mut big = numbered(4000, "\n", 30);
    big.extend_from_slice(b"needle 99999\nZ\n");
    write_files(
        dir,
        &[
            ("empty", Vec::new()),
            (
                "plain",
                b"foo bar\nFoo\n\nbar foo\nfoobar\nxa\na\nb\nfoo|bar\nfooo\n(foo)\nfo+\n".to_vec(),
            ),
            ("nonl", b"foo\nbar a".to_vec()),
            ("crlf", b"a\r\nfoo\r\n\r\nb a\r\nlast".to_vec()),
            ("lone", b"a\rb\nfoo\rbar\nend\r".to_vec()),
            ("bad", b"foo \xff\xfe\nok foo\nend\xc3".to_vec()),
            ("bom", b"\xef\xbb\xbffoo\nfoo\n".to_vec()),
            ("nul", b"fo\0o\nfoo\0\nfoo\n".to_vec()),
            ("blank", b"\n\n\n".to_vec()),
            ("big", big),
        ],
    )?;
    fs::create_dir(dir.join("dir"))
}

const GREP_FILE_SETS: [&str; 10] = [
    "plain",
    "nonl plain",
    "crlf",
    "lone plain",
    "nul bad bom",
    "empty blank empty",
    "big plain",
    "missing plain dir",
    "plain plain",
    "dir",
];

const GREP_PATTERNS: [&str; 12] = [
    "foo",
    "^foo",
    "foo$",
    "a$",
    "^$",
    "",
    "[^a]",
    "\\s",
    "\\bfoo",
    "(?-m)foo$",
    "99999",
    "(",
];

const GREP_FLAGS: [&str; 5] = ["", "-iv", "-w", "-c", "-vc"];

const GREP_DIALECT_PATTERNS: [&str; 9] = [
    "foo",
    "foo|bar",
    "foo\\|bar",
    "fo+",
    "fo\\+",
    "(foo)",
    "\\(foo\\)",
    "o\\{3\\}",
    "o{3}",
];

const GREP_DIALECT_FLAGS: [&str; 27] = [
    "--",
    "-iv --",
    "-E",
    "-G",
    "-P",
    "-F",
    "-EG",
    "-GE",
    "-E -G",
    "-G -E",
    "-n",
    "-H",
    "-nH",
    "-Ei",
    "-Fw",
    "-Ec",
    "-Gv",
    "--extended-regexp",
    "--basic-regexp",
    "--perl-regexp",
    "--fixed-strings",
    "--ignore-case",
    "--word-regexp",
    "--invert-match",
    "--count",
    "--line-number",
    "--with-filename",
];

const GREP_TAILS: [&str; 4] = ["", "| first 2", "| last 2 | to json", "| skip 1"];

type Combos = Vec<(&'static str, &'static str)>;

fn grep_combos(patterns: &[&'static str], flags: &[&'static str]) -> Combos {
    patterns
        .iter()
        .flat_map(|&pattern| flags.iter().map(move |&flags| (pattern, flags)))
        .collect()
}

fn every(combos: &Combos, step: usize, from: usize) -> Combos {
    combos
        .iter()
        .skip(from % step)
        .step_by(step)
        .copied()
        .collect()
}

fn grep_script(combos: &Combos, files: &str, tail: &str, twin: bool) -> String {
    let middle = if twin { "| cat " } else { "" };
    combos
        .iter()
        .map(|(pattern, flags)| {
            format!(
                "cat {files} {middle}| grep {flags} '{pattern}' {tail}; echo \"status=$? ${{PIPESTATUS[0]}} ${{PIPESTATUS[-1]}}\"\n"
            )
        })
        .collect()
}

#[test]
fn fused_grep_matches_unfused_pipelines() -> Check {
    let dir = scratch("grep")?;
    grep_fixtures(&dir)?;
    let combos = grep_combos(&GREP_PATTERNS, &GREP_FLAGS);
    for (i, files) in GREP_FILE_SETS.iter().enumerate() {
        for (j, tail) in GREP_TAILS.iter().enumerate() {
            let combos = every(&combos, GREP_TAILS.len(), i + j);
            assert_equiv(
                &dir,
                &[],
                &grep_script(&combos, files, tail, false),
                &grep_script(&combos, files, tail, true),
                &format!("`cat {files} | grep ... {tail}`"),
            )?;
        }
    }
    Ok(())
}

#[test]
fn fused_grep_flag_dialects_match_unfused_pipelines() -> Check {
    let dir = scratch("grep-dialects")?;
    grep_fixtures(&dir)?;
    let combos = grep_combos(&GREP_DIALECT_PATTERNS, &GREP_DIALECT_FLAGS);
    let runs = ["plain", "crlf", "nul bad bom", "missing plain dir"]
        .iter()
        .flat_map(|files| ["", "| first 2", "| last 2 | to json"].map(|tail| (*files, tail)));
    for (i, (files, tail)) in runs.enumerate() {
        let combos = every(&combos, 5, i);
        assert_equiv(
            &dir,
            &[],
            &grep_script(&combos, files, tail, false),
            &grep_script(&combos, files, tail, true),
            &format!("`cat {files} | grep ... {tail}`"),
        )?;
    }
    Ok(())
}

#[test]
fn fused_grep_keeps_hashes_and_line_numbers() -> Check {
    let dir = scratch("grep-rows")?;
    fs::write(dir.join("a"), "x1\nhit a\nx2\n")?;
    fs::write(dir.join("b"), "hit b\r\nx3\r\nhit c")?;
    let rows = |script: &str| -> Result<Vec<serde_json::Value>, Box<dyn std::error::Error>> {
        Ok(serde_json::from_slice(&koa(&dir, script)?.stdout)?)
    };
    let fused = rows("cat a b | grep hit | to json")?;
    let plain = rows("cat a b | cat | grep hit | to json")?;
    assert_eq!(fused, plain);
    let lines: Vec<(&str, u64, &str)> = fused
        .iter()
        .filter_map(|row| {
            Some((
                row["file"].as_str()?,
                row["line"].as_u64()?,
                row["text"].as_str()?,
            ))
        })
        .collect();
    assert_eq!(
        lines,
        [("a", 2, "hit a"), ("b", 1, "hit b"), ("b", 3, "hit c")]
    );
    assert_eq!(
        rows("cat a b | grep hit | last 1 | to json")?,
        rows("cat a b | cat | grep hit | last 1 | to json")?
    );
    Ok(())
}
