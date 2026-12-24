use crate::common::{RpcClient, Scratch, Test, koa, stream};

fn blocks(open: &str, close: &str, levels: usize, inner: &str) -> String {
    format!("{}{inner}{}", open.repeat(levels), close.repeat(levels))
}

fn endless() -> Vec<(&'static str, String)> {
    let again = |body: &str| format!("x='{body}'; eval \"$x\"");
    let mut all: Vec<(&str, String)> = [
        ("eval", r#"eval "$x""#),
        ("command eval", r#"command eval "$x""#),
        ("eval with a redirection", r#"V=1 eval "$x" 3> /dev/null"#),
        ("command substitution", r#"echo $(eval "$x")"#),
        ("backticks", r#"echo `eval "$x"`"#),
        ("assignment", r#"y=$(eval "$x")"#),
        ("element", r#"z[$(eval "$x")]=1"#),
        ("declaration", r#"declare y=$(eval "$x")"#),
        ("array", r#"y=($(eval "$x"))"#),
        ("here-document", "cat <<E\n$(eval \"$x\")\nE\n"),
        ("redirection", r#": 3> $(eval "$x")"#),
        ("test", r#"[[ ! ( -n $(eval "$x") ) ]]"#),
        ("case", r#"case x in $(eval "$x")) ;; esac"#),
        ("slice", r#": ${x:$(eval "$x"):1}"#),
        ("for", r#"for i in $(eval "$x"); do :; done"#),
    ]
    .map(|(name, body)| (name, again(body)))
    .into();
    let eval = r#"eval "$x""#;
    for (name, body) in [
        ("braces", blocks("{ ", "; }", 50, eval)),
        ("if", blocks("if :; then ", "; fi", 50, eval)),
        ("for bodies", blocks("for i in 1; do ", "; done", 50, eval)),
        ("subshells", blocks("( ", " )", 50, eval)),
        ("substitutions", blocks("$(", ")", 20, eval)),
        (
            "defaults",
            blocks(
                ": ${a:-",
                "}",
                1,
                &blocks("${a:-", "}", 30, "$(eval \"$x\")"),
            ),
        ),
        (
            "test negations",
            format!("[[ {} $(eval \"$x\") ]]", "! ".repeat(50)),
        ),
    ] {
        all.push((name, again(&body)));
    }
    let signs = "- ".repeat(25);
    all.extend([
        ("source", "echo '. ./self' > self; . ./self".to_string()),
        (
            "source from a function",
            "echo '. ./called' > called; f() { . ./called; }; f".to_string(),
        ),
        ("alias", "alias e='eval e'\neval e".to_string()),
        (
            "signal trap",
            "trap 'kill -USR1 $$; :' USR1; kill -USR1 $$".to_string(),
        ),
        (
            "exit trap",
            r#"t='(trap "$t" EXIT)'; eval "$t""#.to_string(),
        ),
        (
            "arithmetic",
            "a='b[$(echo $((a)))]'; echo $((a))".to_string(),
        ),
        (
            "arithmetic signs",
            format!("q='{signs}z[$(eval \"$x\")]'; x='echo $((q))'; eval \"$x\""),
        ),
        (
            "let",
            r#"b='a[$(eval "$x")]'; x='let a=b'; eval "$x""#.to_string(),
        ),
        ("prompt", "x='${x@P}'; echo \"${x@P}\"".to_string()),
        (
            "prompt substitution",
            "x='$(echo \"${x@P}\")'; echo \"${x@P}\"".to_string(),
        ),
        (
            "function blocks",
            format!("f() {{ {}; }}; f", blocks("if :; then ", "; fi", 50, "f")),
        ),
        (
            "function subshells",
            format!("f() {{ {}; }}; f", blocks("( ", " )", 50, "f")),
        ),
        (
            "function and eval",
            "f() { eval g; }; g() { [[ -n $(f) ]]; }; f".to_string(),
        ),
        (
            "eval near the function limit",
            "n=0; f() { if ((++n < 1990)); then f; else x='eval \"$x\"'; eval \"$x\"; fi; }; f"
                .to_string(),
        ),
    ]);
    all
}

#[test]
fn endless_recursion_ends_with_a_nesting_error() -> Test {
    let dir = Scratch::new("nesting")?;
    let runs = std::thread::scope(|scope| {
        let runs: Vec<_> = endless()
            .into_iter()
            .map(|(name, script)| {
                let dir = &dir;
                (
                    name,
                    scope.spawn(move || koa(dir, &script).map_err(|e| e.to_string())),
                )
            })
            .collect();
        runs.into_iter()
            .map(|(name, run)| (name, run.join()))
            .collect::<Vec<_>>()
    });
    for (name, run) in runs {
        let run = run.map_err(|_| "a run panicked")??;
        assert!(
            matches!(run.code, 0 | 1) && run.stderr.contains("E_NESTING"),
            "{name}: {} {}",
            run.code,
            run.stderr
        );
    }
    let aliases = "for i in {1..5000}; do alias a$i=a$((i+1)); done\neval a1; echo $?";
    let run = koa(&dir, aliases)?;
    assert!(run.stderr.contains("E_NESTING"), "{}", run.stderr);
    assert_eq!(run.stdout, "2\n");
    Ok(())
}

#[test]
fn endless_recursion_leaves_the_rpc_session_alive() -> Test {
    let dir = Scratch::new("nesting-rpc")?;
    let (mut rpc, sid) = RpcClient::session_with_env(&dir, &[])?;
    rpc.exec(&sid, "kept=yes", None)?;
    for script in [
        "x='eval \"$x\"'; eval \"$x\"",
        "x='echo $(eval \"$x\")'; eval \"$x\"",
        "trap 'kill -USR1 $$; :' USR1; kill -USR1 $$; trap - USR1",
    ] {
        let reply = rpc.exec(&sid, script, None)?;
        assert!(stream(&reply, "stderr").contains("E_NESTING"), "{reply:?}");
        let alive = rpc.exec(&sid, "echo $kept", None)?;
        assert_eq!(stream(&alive, "stdout"), "yes\n", "{alive:?}");
    }
    Ok(())
}
