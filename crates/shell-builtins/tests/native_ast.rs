use std::error::Error;
use std::path::PathBuf;
use std::sync::mpsc::sync_channel;

use shell_builtins::{Chunk, Sink, run_program};
use shell_kernel::Session;
use shell_syntax::Span;
use shell_syntax::ast::{
    Arith, AssignValue, Assignment, BinaryOp, Command, DefaultKind, ListItem, ListOp, Name, Param,
    ParamExpansion, ParamOp, Pipeline, Program, RedirectKind, Redirection, SimpleCommand, Special,
    Subscript, Word, WordPart,
};

type Test = Result<(), Box<dyn Error>>;

fn sp() -> Span {
    Span::empty(0)
}

fn name(text: &str) -> Name {
    Name::parse(text).unwrap_or_else(|| unreachable!("valid identifier {text}"))
}

fn lit(text: &str) -> WordPart {
    WordPart::Literal {
        text: text.to_string(),
        span: sp(),
    }
}

fn quoted(text: &str) -> WordPart {
    WordPart::SingleQuoted {
        text: text.to_string(),
        span: sp(),
    }
}

fn dq(parts: Vec<WordPart>) -> WordPart {
    WordPart::DoubleQuoted { parts, span: sp() }
}

fn word(parts: Vec<WordPart>) -> Word {
    Word { parts, span: sp() }
}

fn w(text: &str) -> Word {
    word(vec![lit(text)])
}

fn param_part(param: Param, op: ParamOp) -> WordPart {
    WordPart::Param(Box::new(ParamExpansion {
        param,
        op,
        span: sp(),
    }))
}

fn var(text: &str) -> WordPart {
    param_part(Param::Named(name(text)), ParamOp::Get)
}

fn subst(body: Vec<ListItem>) -> WordPart {
    WordPart::CommandSubst { body, span: sp() }
}

fn arith(expr: Arith) -> WordPart {
    WordPart::Arith { expr, span: sp() }
}

fn redir(fd: Option<u32>, kind: RedirectKind, target: Word) -> Redirection {
    Redirection {
        fd,
        kind,
        target,
        span: sp(),
    }
}

fn assignment(target: &str, value: Word) -> Assignment {
    Assignment {
        name: name(target),
        index: None,
        value: AssignValue::Scalar(value),
        append: false,
        span: sp(),
    }
}

fn command(
    assignments: Vec<Assignment>,
    words: Vec<Word>,
    redirections: Vec<Redirection>,
) -> ListItem {
    let simple = SimpleCommand {
        assignments,
        words,
        redirections,
        span: sp(),
    };
    ListItem {
        pipeline: Pipeline {
            commands: vec![Command::Simple(simple)],
            negated: false,
            span: sp(),
        },
        op: Some(ListOp::Seq),
        span: sp(),
    }
}

fn run_words(words: &[&str]) -> ListItem {
    command(Vec::new(), words.iter().map(|t| w(t)).collect(), Vec::new())
}

struct Ran {
    stdout: String,
    stderr: String,
    status: i32,
}

fn collect(rx: std::sync::mpsc::Receiver<Chunk>) -> (String, String) {
    let (mut out, mut err) = (String::new(), String::new());
    for chunk in rx.try_iter() {
        match chunk {
            Chunk::Stdout(b) => out.push_str(&String::from_utf8_lossy(&b)),
            Chunk::Stderr(b) => err.push_str(&String::from_utf8_lossy(&b)),
            Chunk::Diag(d) => err.push_str(&format!("{d}\n")),
            Chunk::Batch(_) => {}
        }
    }
    (out, err)
}

fn run(session: &mut Session, items: Vec<ListItem>) -> Ran {
    let (tx, rx) = sync_channel(4096);
    let program = Program {
        items,
        source: String::new(),
        span: sp(),
    };
    let status = run_program(session, &program, &Sink::capture(tx));
    let (stdout, stderr) = collect(rx);
    Ran {
        stdout,
        stderr,
        status,
    }
}

fn session() -> Result<Session, Box<dyn Error>> {
    let mut session = Session::new(false)?;
    session.vars.set_script_name("koa");
    Ok(session)
}

fn scratch(label: &str) -> Result<PathBuf, Box<dyn Error>> {
    let dir = std::env::temp_dir().join(format!("koa-ast-{}-{label}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

fn echo_of(parts: Vec<WordPart>) -> ListItem {
    command(Vec::new(), vec![w("echo"), word(parts)], Vec::new())
}

#[test]
fn exec_with_only_redirections_keeps_descriptors_for_later_commands() -> Test {
    let dir = scratch("exec-fd")?;
    let file = dir.join("three");
    let mut s = session()?;
    let ran = run(
        &mut s,
        vec![
            command(
                Vec::new(),
                vec![w("exec")],
                vec![redir(
                    Some(3),
                    RedirectKind::Write,
                    w(&file.to_string_lossy()),
                )],
            ),
            command(
                Vec::new(),
                vec![w("echo"), w("through-three")],
                vec![redir(None, RedirectKind::DupWrite, w("3"))],
            ),
            command(
                Vec::new(),
                vec![w("exec")],
                vec![redir(Some(3), RedirectKind::DupWrite, w("-"))],
            ),
            command(
                Vec::new(),
                vec![w("echo"), w("after-close")],
                vec![redir(None, RedirectKind::DupWrite, w("3"))],
            ),
        ],
    );
    assert_eq!(std::fs::read_to_string(&file)?, "through-three\n");
    assert_eq!(ran.stdout, "");
    assert_ne!(ran.status, 0);
    assert!(ran.stderr.contains("Bad file descriptor"));
    let _ = std::fs::remove_dir_all(dir);
    Ok(())
}

#[test]
fn a_descriptor_opened_by_exec_survives_into_the_next_run_and_reaches_externals() -> Test {
    let dir = scratch("exec-persist")?;
    let file = dir.join("kept");
    let mut s = session()?;
    run(
        &mut s,
        vec![command(
            Vec::new(),
            vec![w("exec")],
            vec![redir(
                Some(5),
                RedirectKind::Write,
                w(&file.to_string_lossy()),
            )],
        )],
    );
    let ran = run(
        &mut s,
        vec![command(
            Vec::new(),
            vec![w("/bin/sh"), w("-c"), w("echo from-child >&5")],
            Vec::new(),
        )],
    );
    assert_eq!(ran.status, 0, "{}", ran.stderr);
    assert_eq!(std::fs::read_to_string(&file)?, "from-child\n");
    let _ = std::fs::remove_dir_all(dir);
    Ok(())
}

#[test]
fn heredoc_bodies_expand_unless_the_delimiter_was_quoted() -> Test {
    let mut s = session()?;
    let expanding = redir(
        None,
        RedirectKind::HereDoc,
        word(vec![
            lit("hello "),
            var("who"),
            lit("\n"),
            arith(Arith::Number(6)),
            lit("\n"),
        ]),
    );
    let literal = redir(
        None,
        RedirectKind::HereDoc,
        word(vec![quoted("hello $who\n")]),
    );
    let ran = run(
        &mut s,
        vec![
            command(vec![assignment("who", w("world"))], Vec::new(), Vec::new()),
            command(Vec::new(), vec![w("/bin/cat")], vec![expanding]),
            command(Vec::new(), vec![w("/bin/cat")], vec![literal]),
        ],
    );
    assert_eq!(ran.stdout, "hello world\n6\nhello $who\n");
    Ok(())
}

#[test]
fn a_here_string_gets_a_trailing_newline() -> Test {
    let mut s = session()?;
    let ran = run(
        &mut s,
        vec![
            command(vec![assignment("x", w("payload"))], Vec::new(), Vec::new()),
            command(
                Vec::new(),
                vec![w("/bin/cat")],
                vec![redir(
                    None,
                    RedirectKind::HereString,
                    word(vec![dq(vec![var("x")])]),
                )],
            ),
        ],
    );
    assert_eq!(ran.stdout, "payload\n");
    Ok(())
}

#[test]
fn command_substitution_strips_trailing_newlines_and_sets_the_status() -> Test {
    let mut s = session()?;
    let printf = |text: &str| run_words(&["/usr/bin/printf", text]);
    let ran = run(
        &mut s,
        vec![
            command(
                vec![assignment(
                    "x",
                    word(vec![subst(vec![printf("a\\n b\\n\\n\\n")])]),
                )],
                Vec::new(),
                Vec::new(),
            ),
            echo_of(vec![dq(vec![lit("["), var("x"), lit("]")])]),
            command(
                vec![assignment(
                    "y",
                    word(vec![subst(vec![run_words(&["exit", "3"])])]),
                )],
                Vec::new(),
                Vec::new(),
            ),
            echo_of(vec![param_part(
                Param::Special(Special::Status),
                ParamOp::Get,
            )]),
            echo_of(vec![subst(vec![
                run_words(&["echo", "one"]),
                run_words(&["echo", "two"]),
            ])]),
        ],
    );
    assert_eq!(ran.stdout, "[a\n b]\n3\none two\n");
    assert!(
        s.should_exit.is_none(),
        "exit inside $( ) must not end the shell"
    );
    Ok(())
}

#[test]
fn command_substitution_cannot_leak_state_into_the_shell() -> Test {
    let mut s = session()?;
    let ran = run(
        &mut s,
        vec![
            command(vec![assignment("v", w("outer"))], Vec::new(), Vec::new()),
            echo_of(vec![subst(vec![command(
                vec![assignment("v", w("inner"))],
                Vec::new(),
                Vec::new(),
            )])]),
            echo_of(vec![var("v")]),
        ],
    );
    assert_eq!(ran.stdout, "\nouter\n");
    Ok(())
}

fn num(n: i64) -> Arith {
    Arith::Number(n)
}

fn bin(op: BinaryOp, a: Arith, b: Arith) -> Arith {
    Arith::Binary(op, Box::new(a), Box::new(b))
}

fn eval(s: &mut Session, expr: Arith) -> String {
    run(s, vec![echo_of(vec![arith(expr)])])
        .stdout
        .trim_end()
        .to_string()
}

#[test]
fn arithmetic_wraps_at_64_bits_and_rejects_division_by_zero() -> Test {
    let mut s = session()?;
    assert_eq!(
        eval(&mut s, bin(BinaryOp::Add, num(i64::MAX), num(1))),
        i64::MIN.to_string()
    );
    assert_eq!(eval(&mut s, bin(BinaryOp::Mul, num(1 << 62), num(4))), "0");
    let ran = run(
        &mut s,
        vec![echo_of(vec![arith(bin(BinaryOp::Div, num(1), num(0)))])],
    );
    assert_eq!(ran.status, 1);
    assert!(ran.stderr.contains("division by 0"), "{}", ran.stderr);
    Ok(())
}

#[test]
fn arithmetic_variables_hold_whole_expressions_with_bash_precedence() -> Test {
    let mut s = session()?;
    let mut value_of = |expr: &str| -> String {
        let ran = run(
            &mut s,
            vec![
                command(vec![assignment("e", w(expr))], Vec::new(), Vec::new()),
                echo_of(vec![arith(Arith::Var(name("e")))]),
            ],
        );
        ran.stdout.trim_end().to_string()
    };
    assert_eq!(value_of("2+3*4"), "14");
    assert_eq!(value_of("(2+3)*4"), "20");
    assert_eq!(value_of("2**3**2"), "512");
    assert_eq!(value_of("-2**2"), "4");
    assert_eq!(value_of("7%4+10/3"), "6");
    assert_eq!(value_of("1<<3|1"), "9");
    assert_eq!(value_of("5>3&&2>3||1"), "1");
    assert_eq!(value_of("1?2:3"), "2");
    assert_eq!(value_of("0x1F+017+2#101"), "51");
    assert_eq!(value_of("n=3, n*2"), "6");
    assert_eq!(value_of("i=1, i++ + ++i"), "4");
    assert_eq!(value_of("9223372036854775807+1"), i64::MIN.to_string());
    Ok(())
}

#[test]
fn self_referencing_arithmetic_variables_stop_at_the_recursion_limit() -> Test {
    let mut s = session()?;
    let ran = run(
        &mut s,
        vec![
            command(vec![assignment("a", w("b"))], Vec::new(), Vec::new()),
            command(vec![assignment("b", w("a"))], Vec::new(), Vec::new()),
            echo_of(vec![arith(Arith::Var(name("a")))]),
        ],
    );
    assert_eq!(ran.status, 1);
    assert!(ran.stderr.contains("recursion"), "{}", ran.stderr);
    Ok(())
}

fn expand_with(s: &mut Session, setup: Vec<ListItem>, word_parts: Vec<WordPart>) -> String {
    let mut items = setup;
    items.push(command(
        Vec::new(),
        vec![w("/usr/bin/printf"), w("[%s]"), word(word_parts)],
        Vec::new(),
    ));
    run(s, items).stdout
}

fn op(text: &str, op: ParamOp) -> WordPart {
    param_part(Param::Named(name(text)), op)
}

#[test]
fn parameter_operators_follow_the_contract() -> Test {
    let mut s = session()?;
    let set =
        |text: &str, value: &str| command(vec![assignment(text, w(value))], Vec::new(), Vec::new());
    let use_default = |null_too| ParamOp::Default {
        kind: DefaultKind::Use,
        null_too,
        word: w("fallback"),
    };
    assert_eq!(
        expand_with(&mut s, vec![set("e", "")], vec![op("e", use_default(true))]),
        "[fallback]"
    );
    assert_eq!(
        expand_with(&mut s, Vec::new(), vec![op("e", use_default(false))]),
        "[]"
    );
    let alt = ParamOp::Default {
        kind: DefaultKind::Alternative,
        null_too: true,
        word: w("alt"),
    };
    assert_eq!(
        expand_with(&mut s, vec![set("t", "hello")], vec![op("t", alt)]),
        "[alt]"
    );
    assert_eq!(
        expand_with(&mut s, Vec::new(), vec![op("t", ParamOp::Length)]),
        "[5]"
    );
    let slice = |off: i64, len: Option<i64>| ParamOp::Slice {
        offset: num(off),
        length: len.map(num),
    };
    assert_eq!(
        expand_with(&mut s, Vec::new(), vec![op("t", slice(1, Some(3)))]),
        "[ell]"
    );
    assert_eq!(
        expand_with(&mut s, Vec::new(), vec![op("t", slice(-2, None))]),
        "[lo]"
    );
    assert_eq!(
        expand_with(
            &mut s,
            Vec::new(),
            vec![op(
                "t",
                ParamOp::Case {
                    upper: true,
                    all: false
                }
            )]
        ),
        "[Hello]"
    );
    assert_eq!(
        expand_with(
            &mut s,
            vec![set("m", "it's")],
            vec![op("m", ParamOp::Quote)]
        ),
        "['it'\\''s']"
    );
    let assign = ParamOp::Default {
        kind: DefaultKind::Assign,
        null_too: true,
        word: w("made"),
    };
    assert_eq!(
        expand_with(&mut s, Vec::new(), vec![op("fresh", assign)]),
        "[made]"
    );
    assert_eq!(s.vars.get_scalar("fresh"), Some("made"));
    Ok(())
}

#[test]
fn pattern_operators_report_unsupported_until_the_matcher_lands() -> Test {
    let mut s = session()?;
    let ran = run(
        &mut s,
        vec![
            command(vec![assignment("x", w("abc"))], Vec::new(), Vec::new()),
            echo_of(vec![op(
                "x",
                ParamOp::TrimPrefix {
                    longest: false,
                    pattern: w("a*"),
                },
            )]),
        ],
    );
    assert_eq!(ran.status, 1);
    assert!(ran.stderr.contains("E_UNSUPPORTED"), "{}", ran.stderr);
    Ok(())
}

#[test]
fn arrays_are_real_arrays() -> Test {
    let mut s = session()?;
    let items = vec![
        command(
            vec![Assignment {
                name: name("arr"),
                index: None,
                value: AssignValue::Array(vec![
                    shell_syntax::ast::ArrayElement {
                        key: None,
                        value: w("x"),
                    },
                    shell_syntax::ast::ArrayElement {
                        key: None,
                        value: w("y z"),
                    },
                    shell_syntax::ast::ArrayElement {
                        key: Some(w("5")),
                        value: w("five"),
                    },
                ]),
                append: false,
                span: sp(),
            }],
            Vec::new(),
            Vec::new(),
        ),
        command(
            Vec::new(),
            vec![
                w("/usr/bin/printf"),
                w("[%s]"),
                word(vec![dq(vec![param_part(
                    Param::Element {
                        name: name("arr"),
                        index: Subscript::All,
                    },
                    ParamOp::Get,
                )])]),
                word(vec![param_part(
                    Param::Element {
                        name: name("arr"),
                        index: Subscript::All,
                    },
                    ParamOp::Keys,
                )]),
                word(vec![param_part(
                    Param::Element {
                        name: name("arr"),
                        index: Subscript::Key(w("-1")),
                    },
                    ParamOp::Get,
                )]),
            ],
            Vec::new(),
        ),
    ];
    let ran = run(&mut s, items);
    assert_eq!(ran.stdout, "[x][y z][five][0][1][5][five]");
    Ok(())
}

#[test]
fn pipestatus_is_an_array_of_every_stage() -> Test {
    let mut s = session()?;
    let stage = |script: &str| {
        Command::Simple(SimpleCommand {
            assignments: Vec::new(),
            words: vec![w("/bin/sh"), w("-c"), w(script)],
            redirections: Vec::new(),
            span: sp(),
        })
    };
    run(
        &mut s,
        vec![ListItem {
            pipeline: Pipeline {
                commands: vec![stage("exit 3"), stage("exit 2"), stage("exit 0")],
                negated: false,
                span: sp(),
            },
            op: None,
            span: sp(),
        }],
    );
    let ran = run(
        &mut s,
        vec![echo_of(vec![dq(vec![param_part(
            Param::Element {
                name: name("PIPESTATUS"),
                index: Subscript::All,
            },
            ParamOp::Get,
        )])])],
    );
    assert_eq!(ran.stdout, "3 2 0\n");
    Ok(())
}

#[test]
fn a_scope_restores_everything_it_changed_and_hands_back_the_status() -> Test {
    let dir = scratch("scope")?;
    let other = scratch("scope-other")?;
    let mut s = session()?;
    s.cwd = dir.clone();
    s.vars.set_positional(vec!["p1".into(), "p2".into()]);
    run(
        &mut s,
        vec![command(
            vec![assignment("kept", w("before"))],
            Vec::new(),
            Vec::new(),
        )],
    );
    let status = s.scoped(|inner| {
        inner.cwd = other.clone();
        inner.noglob = true;
        inner.vars.set_positional(Vec::new());
        inner.aliases.insert("ll".into(), "ls -l".into());
        run(
            inner,
            vec![
                command(
                    vec![assignment("kept", w("changed"))],
                    Vec::new(),
                    Vec::new(),
                ),
                command(vec![assignment("fresh", w("new"))], Vec::new(), Vec::new()),
                command(
                    Vec::new(),
                    vec![w("exec")],
                    vec![redir(Some(7), RedirectKind::Write, w("/dev/null"))],
                ),
            ],
        );
        3
    });
    assert_eq!(status, 3);
    assert_eq!(s.last_status, 3);
    assert_eq!(s.cwd, dir);
    assert!(!s.noglob);
    assert!(s.aliases.is_empty());
    assert_eq!(s.vars.positional(), ["p1", "p2"]);
    assert_eq!(s.vars.get_scalar("kept"), Some("before"));
    assert_eq!(s.vars.get_scalar("fresh"), None);
    assert!(
        !s.fds.is_open(7),
        "a descriptor opened inside must be closed"
    );
    let _ = std::fs::remove_dir_all(dir);
    let _ = std::fs::remove_dir_all(other);
    Ok(())
}

#[test]
fn exit_inside_a_scope_stops_at_its_boundary() -> Test {
    let mut s = session()?;
    let status = s.scoped(|inner| run(inner, vec![run_words(&["exit", "3"])]).status);
    assert_eq!(status, 3);
    assert_eq!(s.should_exit, None);
    let after = run(
        &mut s,
        vec![echo_of(vec![param_part(
            Param::Special(Special::Status),
            ParamOp::Get,
        )])],
    );
    assert_eq!(after.stdout, "3\n");
    Ok(())
}

#[test]
fn the_kill_switch_interrupts_a_long_command_list() -> Test {
    let mut s = session()?;
    let kill = s.kill.clone();
    let list: Vec<ListItem> = (0..400)
        .map(|_| run_words(&["/bin/sleep", "0.05"]))
        .collect();
    let killer = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(300));
        kill.kill();
    });
    let started = std::time::Instant::now();
    let ran = run(&mut s, list);
    killer.join().map_err(|_| "killer thread panicked")?;
    assert_eq!(ran.status, shell_builtins::KILLED_STATUS);
    assert!(
        started.elapsed() < std::time::Duration::from_secs(10),
        "ran for {:?}",
        started.elapsed()
    );
    Ok(())
}
