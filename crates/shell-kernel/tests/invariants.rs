use std::collections::BTreeMap;
use std::os::unix::fs::symlink;
use std::path::{Component, PathBuf};

use shell_kernel::arith::eval_arith;
use shell_kernel::{SandboxPolicy, Session, SessionEnv, normalize_path, normalize_path_checked};

struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed)
    }

    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e3779b97f4a7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d049bb133111eb);
        z ^ (z >> 31)
    }

    fn range(&mut self, upper: usize) -> usize {
        (self.next_u64() as usize) % upper
    }

    fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.range(items.len())]
    }
}

fn temp_dir(tag: &str) -> PathBuf {
    let pid = std::process::id();
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let dir = std::env::temp_dir().join(format!("koa-inv-{tag}-{pid}-{nanos}"));
    let _ = std::fs::create_dir_all(&dir);
    dir
}

#[test]
fn prop_parser_totality_and_span_bounds() {
    let tokens = [
        "echo",
        "foo",
        "bar",
        "if",
        "then",
        "elif",
        "else",
        "fi",
        "for",
        "in",
        "while",
        "until",
        "do",
        "done",
        "{",
        "}",
        "(",
        ")",
        "[[",
        "]]",
        "[",
        "]",
        "((",
        "))",
        "$(",
        "$((",
        "$x",
        "${x:-1}",
        "|",
        "|&",
        "&&",
        "||",
        ";",
        "&",
        "\n",
        ">",
        ">>",
        "&>",
        "2>&1",
        "<",
        "!",
        "'lit'",
        "\"dq\"",
        "\\",
        "a=1",
        "f()",
        "héllo",
        "日本語",
        "🦀",
        " ",
        "",
    ];
    let mut rng = Rng::new(0x50a1_707a_117e);
    for _ in 0..2_000 {
        let len = rng.range(18);
        let mut src = String::new();
        for _ in 0..len {
            src.push_str(rng.pick(&tokens));
            if rng.range(3) != 0 {
                src.push(' ');
            }
        }
        if let Err(diag) = shell_syntax::parse(&src) {
            let span = diag.span;
            assert!(
                span.start <= span.end && span.end <= src.len(),
                "out-of-bounds span {span:?} for len {} in {src:?}",
                src.len()
            );
            assert!(
                src.is_char_boundary(span.start) && src.is_char_boundary(span.end),
                "non-char-boundary span {span:?} in {src:?}"
            );
        }
    }
}

#[test]
fn prop_arith_totality_overflow_cycles_and_int_fast_path() {
    let mut env = SessionEnv::from_map(BTreeMap::new());
    env.insert_str("a", "b");
    env.insert_str("b", "a");
    assert!(eval_arith("a", &mut env).is_err());

    let mut cyc = SessionEnv::from_map(BTreeMap::new());
    for i in 0..10 {
        cyc.insert_str(&format!("v{i}"), &format!("v{}", (i + 1) % 10));
    }
    assert!(eval_arith("v0", &mut cyc).is_err());

    let deep_parens = format!("{}1{}", "(".repeat(256), ")".repeat(256));
    assert!(eval_arith(&deep_parens, &mut cyc).is_err());

    let mut base = SessionEnv::from_map(BTreeMap::new());
    assert_eq!(eval_arith("64#@", &mut base).ok(), Some(62));
    assert_eq!(eval_arith("64#_", &mut base).ok(), Some(63));
    assert_eq!(eval_arith("010", &mut base).ok(), Some(8));
    assert_eq!(eval_arith("-010", &mut base).ok(), Some(-8));
    assert_eq!(eval_arith("+010", &mut base).ok(), Some(8));
    assert_eq!(eval_arith("0x10", &mut base).ok(), Some(16));
    assert_eq!(eval_arith("2**3**2", &mut base).ok(), Some(512));
    assert!(eval_arith("1/0", &mut base).is_err());
    assert!(eval_arith("1%0", &mut base).is_err());
    assert!(eval_arith("2**-1", &mut base).is_err());
    assert_eq!(
        eval_arith("-9223372036854775808 / -1", &mut base).ok(),
        Some(i64::MIN)
    );
    assert_eq!(
        eval_arith("-9223372036854775808 % -1", &mut base).ok(),
        Some(0)
    );

    base.insert_str("oct_neg", "-010");
    base.insert_str("oct_pos", "+010");
    base.insert_str("oct_plain", "010");
    base.insert_str("hex_val", "0x2a");
    assert_eq!(eval_arith("oct_neg", &mut base).ok(), Some(-8));
    assert_eq!(eval_arith("oct_pos", &mut base).ok(), Some(8));
    assert_eq!(eval_arith("oct_plain", &mut base).ok(), Some(8));
    assert_eq!(eval_arith("hex_val", &mut base).ok(), Some(42));
    assert_eq!(eval_arith("oct_neg + 1", &mut base).ok(), Some(-7));

    base.insert_str("side", "0");
    assert_eq!(eval_arith("0 && (side = 77)", &mut base).ok(), Some(0));
    assert_eq!(base.get("side").as_deref(), Some("0"));
    assert_eq!(eval_arith("1 || (side = 88)", &mut base).ok(), Some(1));
    assert_eq!(base.get("side").as_deref(), Some("0"));
    assert_eq!(eval_arith("1 ? 5 : (side = 99)", &mut base).ok(), Some(5));
    assert_eq!(base.get("side").as_deref(), Some("0"));

    let mut rng = Rng::new(0x0a11_7400_5eed);
    for _ in 0..200 {
        let a = (rng.next_u64() as i64) % 10_000;
        let b = (rng.next_u64() as i64) % 10_000;
        let mut int_env = SessionEnv::from_map(BTreeMap::new());
        int_env.set_i64("a", a);
        int_env.set_i64("b", b);
        let mut str_env = SessionEnv::from_map(BTreeMap::new());
        str_env.insert_str("a", &a.to_string());
        str_env.insert_str("b", &b.to_string());
        for expr in ["a", "a + b", "a - b", "++a", "a++", "a += b", "a -= 3"] {
            let r1 = eval_arith(expr, &mut int_env).ok();
            let r2 = eval_arith(expr, &mut str_env).ok();
            assert_eq!(r1, r2, "mismatch on {expr} for ({a}, {b})");
            assert_eq!(int_env.get("a"), str_env.get("a"));
        }
    }

    let atoms = [
        "0", "1", "-1", "7", "010", "-010", "0xff", "64#@", "64#_", "x", "y", "(", ")", "?", ":",
        ",", "+", "-", "*", "/", "%", "**", "<<", ">>", "&", "^", "|", "&&", "||", "==", "!=", "<",
        "<=", ">", ">=", "~", "!", "++x", "x++", "--y", "x+=1", "x=2",
    ];
    for _ in 0..500 {
        let mut e = SessionEnv::from_map(BTreeMap::new());
        e.set_i64("x", (rng.next_u64() as i64) % 17);
        e.insert_str("y", "010");
        let len = 1 + rng.range(12);
        let mut expr = String::new();
        for _ in 0..len {
            expr.push_str(rng.pick(&atoms));
            expr.push(' ');
        }
        let _ = eval_arith(&expr, &mut e);
    }
}

#[test]
fn prop_sandbox_symlink_escape_counterexamples_and_fuzz() {
    let root = temp_dir("sandbox");
    let box_dir = root.join("box");
    let sub_dir = box_dir.join("sub");
    let outside = root.join("outside");
    assert!(std::fs::create_dir_all(&sub_dir).is_ok());
    assert!(std::fs::create_dir_all(&outside).is_ok());
    let link_out = box_dir.join("link_out");
    let dangling = box_dir.join("dangling");
    let rel_dangling = sub_dir.join("rel_dangling");
    let link_in = box_dir.join("link_in");
    let loop_a = box_dir.join("loop_a");
    let loop_b = box_dir.join("loop_b");
    assert!(symlink(&outside, &link_out).is_ok());
    assert!(symlink(outside.join("newfile"), &dangling).is_ok());
    assert!(symlink("../../outside/rel_new", &rel_dangling).is_ok());
    assert!(symlink(&sub_dir, &link_in).is_ok());
    assert!(symlink(&loop_b, &loop_a).is_ok());
    assert!(symlink(&loop_a, &loop_b).is_ok());

    let policy = SandboxPolicy {
        enabled: true,
        writable_paths: vec![box_dir.clone()],
        allow_network: false,
        dry_run: false,
    };
    let norm_box = normalize_path(&box_dir);
    let norm_out = normalize_path(&outside);

    let ghost_escape = link_out.join("ghost").join("..").join("pwned");
    assert_eq!(normalize_path(&ghost_escape), norm_out.join("pwned"));
    assert!(policy.check_write(&ghost_escape).is_err());

    assert_eq!(normalize_path(&dangling), norm_out.join("newfile"));
    assert!(policy.check_write(&dangling).is_err());

    assert_eq!(normalize_path(&rel_dangling), norm_out.join("rel_new"));
    assert!(policy.check_write(&rel_dangling).is_err());

    let ghost_dangling = box_dir.join("ghost").join("..").join("dangling");
    assert_eq!(normalize_path(&ghost_dangling), norm_out.join("newfile"));
    assert!(policy.check_write(&ghost_dangling).is_err());

    assert!(normalize_path_checked(&loop_a).is_none());
    assert!(policy.check_write(&loop_a).is_err());

    let valid_inside = link_in.join("ghost").join("..").join("ok.txt");
    assert_eq!(normalize_path(&valid_inside), norm_box.join("sub/ok.txt"));
    assert!(policy.check_write(&valid_inside).is_ok());

    let dry_policy = SandboxPolicy {
        enabled: true,
        writable_paths: vec![box_dir.clone()],
        allow_network: false,
        dry_run: true,
    };
    assert!(dry_policy.check_write(&valid_inside).is_err());

    let parts = [
        "sub",
        "link_out",
        "link_in",
        "dangling",
        "rel_dangling",
        "ghost",
        "..",
        ".",
        "file.txt",
        "a",
    ];
    let mut rng = Rng::new(0x5a0d_b0c5_cafe);
    for _ in 0..500 {
        let mut p = box_dir.clone();
        let depth = 1 + rng.range(7);
        for _ in 0..depth {
            p.push(rng.pick(&parts));
        }
        if let Some(norm) = normalize_path_checked(&p) {
            assert_eq!(
                normalize_path(&norm),
                norm,
                "normalize_path not idempotent on {}",
                p.display()
            );
            for comp in norm.components() {
                assert!(
                    !matches!(comp, Component::CurDir | Component::ParentDir),
                    "unresolved component {comp:?} in {}",
                    norm.display()
                );
            }
            if policy.check_write(&p).is_ok() {
                assert!(
                    norm.starts_with(&norm_box) && !norm.starts_with(&norm_out),
                    "check_write allowed escape: {} -> {}",
                    p.display(),
                    norm.display()
                );
            }
        } else {
            assert!(policy.check_write(&p).is_err());
        }
        assert!(dry_policy.check_write(&p).is_err());
    }

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn prop_session_env_local_scope_restoration() {
    let vars = ["v0", "v1", "v2", "v3", "v4", "v5"];
    let mut rng = Rng::new(0x10ca_15c0_9e01);
    for _ in 0..200 {
        let mut env = SessionEnv::from_map(BTreeMap::new());
        let mut expected = BTreeMap::<String, Option<String>>::new();
        for &v in &vars {
            match rng.range(3) {
                0 => {
                    let n = (rng.next_u64() as i64) % 500;
                    env.set_i64(v, n);
                    expected.insert(v.to_string(), Some(n.to_string()));
                }
                1 => {
                    let s = format!("s{}", rng.range(50));
                    env.insert_str(v, &s);
                    expected.insert(v.to_string(), Some(s));
                }
                _ => {
                    expected.insert(v.to_string(), None);
                }
            }
        }
        let depth = 1 + rng.range(5);
        let mut frames: Vec<Vec<(String, Option<String>)>> = Vec::new();
        for _ in 0..depth {
            let mut saved: Vec<(String, Option<String>)> = Vec::new();
            let mods = 1 + rng.range(4);
            for _ in 0..mods {
                let name = (*rng.pick(&vars)).to_string();
                if !saved.iter().any(|(k, _)| k == &name) {
                    saved.push((name.clone(), env.get(&name)));
                }
                match rng.range(3) {
                    0 => env.set_i64(&name, (rng.next_u64() as i64) % 999),
                    1 => env.insert_str(&name, &format!("inner{}", rng.range(99))),
                    _ => env.remove(&name),
                }
            }
            frames.push(saved);
        }
        while let Some(saved) = frames.pop() {
            for (name, prev) in saved {
                match prev {
                    Some(v) => env.insert_str(&name, &v),
                    None => env.remove(&name),
                }
            }
        }
        for (k, want) in &expected {
            assert_eq!(env.get(k), *want, "restoration mismatch for {k}");
            assert_eq!(
                env.get_ref(k).as_deref(),
                want.as_deref(),
                "get_ref mismatch for {k}"
            );
        }
    }
}

#[test]
fn prop_undo_fingerprint_and_sandbox_enforcement() {
    let root = temp_dir("undo-fp");
    let box_dir = root.join("box");
    assert!(std::fs::create_dir_all(&box_dir).is_ok());
    let f1 = box_dir.join("a.txt");
    let f2 = box_dir.join("b.txt");
    assert!(std::fs::write(&f1, "v0\n").is_ok());
    assert!(std::fs::write(&f2, "b0\n").is_ok());

    let mut session = Session::new(false).ok();
    assert!(session.is_some());
    if let Some(ref mut s) = session {
        s.cwd = box_dir.clone();
        s.begin_tx("edit-both");
        assert!(s.record_preimage(&f1));
        assert!(s.record_preimage(&f2));
        assert!(std::fs::write(&f1, "v1\n").is_ok());
        assert!(std::fs::write(&f2, "b1\n").is_ok());
        s.finish_tx();

        s.mark_opaque("pytest".to_string());
        assert!(std::fs::write(&f2, "ext_b\n").is_ok());
        let err = s.undo_last();
        assert!(err.is_err());
        assert_eq!(std::fs::read_to_string(&f1).ok().as_deref(), Some("v1\n"));
        assert_eq!(
            std::fs::read_to_string(&f2).ok().as_deref(),
            Some("ext_b\n")
        );

        s.sandbox = SandboxPolicy {
            enabled: true,
            writable_paths: vec![box_dir.clone()],
            allow_network: false,
            dry_run: true,
        };
        assert!(s.undo_last_force(true).is_err());
        assert_eq!(std::fs::read_to_string(&f1).ok().as_deref(), Some("v1\n"));

        s.sandbox.dry_run = false;
        assert!(s.undo_last_force(true).is_ok());
        assert_eq!(std::fs::read_to_string(&f1).ok().as_deref(), Some("v0\n"));
        assert_eq!(std::fs::read_to_string(&f2).ok().as_deref(), Some("b0\n"));

        s.sandbox.dry_run = true;
        assert!(s.redo_last().is_err());
        s.sandbox.dry_run = false;
        assert!(s.redo_last().is_ok());
        assert_eq!(std::fs::read_to_string(&f1).ok().as_deref(), Some("v1\n"));
    }
    let _ = std::fs::remove_dir_all(&root);
}
