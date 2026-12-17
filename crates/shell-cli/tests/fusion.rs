use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

const KOA: &str = env!("CARGO_BIN_EXE_koa");

struct ScratchDir(PathBuf);

impl std::ops::Deref for ScratchDir {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.0
    }
}

impl Drop for ScratchDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

type Check = Result<(), Box<dyn std::error::Error>>;

fn scratch(name: &str) -> io::Result<ScratchDir> {
    let dir = std::env::temp_dir().join(format!("koa-fusion-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir)?;
    Ok(ScratchDir(dir))
}

fn koa(cwd: &Path, script: &str) -> io::Result<Output> {
    Command::new(KOA)
        .args(["-c", script])
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
}

fn numbered(count: usize, newline: &str, width: usize) -> Vec<u8> {
    (0..count)
        .map(|i| format!("line {i} {}{newline}", "x".repeat(i % width)))
        .collect::<String>()
        .into_bytes()
}

fn fixtures(dir: &Path) -> io::Result<()> {
    let files: [(&str, Vec<u8>); 12] = [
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
    ];
    for (name, bytes) in files {
        fs::write(dir.join(name), bytes)?;
    }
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

fn assert_same(dir: &Path, files: &str, verb: &str, tail: &str) -> io::Result<()> {
    let fused = koa(dir, &script(files, verb, tail, false))?;
    let plain = koa(dir, &script(files, verb, tail, true))?;
    assert_eq!(
        String::from_utf8_lossy(&fused.stdout),
        String::from_utf8_lossy(&plain.stdout),
        "stdout differs for `cat {files} | {verb}{tail}`"
    );
    assert_eq!(
        String::from_utf8_lossy(&fused.stderr),
        String::from_utf8_lossy(&plain.stderr),
        "stderr differs for `cat {files} | {verb}{tail}`"
    );
    assert_eq!(fused.status.code(), plain.status.code());
    Ok(())
}

#[test]
fn fused_windows_match_unfused_pipelines() -> Check {
    let dir = scratch("differential")?;
    fixtures(&dir)?;
    for files in FILE_SETS {
        for verb in ["first", "last", "skip", "head", "tail"] {
            assert_same(&dir, files, verb, "")?;
        }
    }
    Ok(())
}

#[test]
fn fused_windows_match_unfused_json_output() -> Check {
    let dir = scratch("json")?;
    fixtures(&dir)?;
    for files in ["one crlf big", "bad missing bignonl", "longtail", "big dir"] {
        for verb in ["first", "last", "skip", "head", "tail"] {
            assert_same(&dir, files, verb, " | to json")?;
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
