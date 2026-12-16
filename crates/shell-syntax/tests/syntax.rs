use shell_syntax::ast::{
    Arith, AssignValue, BinaryOp, CaseEnd, Command, Compound, CompoundKind, DefaultKind, ListItem,
    ListOp, Param, ParamExpansion, ParamOp, RedirectKind, ReplaceMode, SimpleCommand, Subscript,
    TestExpr, UnaryOp, WordPart,
};
use shell_syntax::{Program, expand_aliases, line_continues, parse, tokenize};

fn prog(src: &str) -> Program {
    parse(src).unwrap_or_else(|e| unreachable!("{src:?} failed to parse: {e:?}"))
}

fn first_command(src: &str) -> Command {
    let mut program = prog(src);
    assert!(!program.items.is_empty(), "{src:?} parsed to nothing");
    program.items.remove(0).pipeline.commands.remove(0)
}

fn simple(src: &str) -> SimpleCommand {
    match first_command(src) {
        Command::Simple(c) => c,
        other => unreachable!("{src:?} is not a simple command: {other:?}"),
    }
}

fn compound(src: &str) -> Compound {
    match first_command(src) {
        Command::Compound(c) => c,
        other => unreachable!("{src:?} is not a compound command: {other:?}"),
    }
}

fn err_code(src: &str) -> String {
    match parse(src) {
        Ok(_) => unreachable!("{src:?} should not parse"),
        Err(e) => {
            assert!(
                e.span.start <= e.span.end && e.span.end <= src.len(),
                "{src:?}: {e:?}"
            );
            e.code
        }
    }
}

fn param_shape(p: &ParamExpansion) -> String {
    let name = match &p.param {
        Param::Named(n) => n.to_string(),
        Param::Element { name, index } => match index {
            Subscript::All => format!("{name}[@]"),
            Subscript::Joined => format!("{name}[*]"),
            Subscript::Key(w) => format!("{name}[{}]", shape(&w.parts)),
        },
        Param::Positional(n) => n.to_string(),
        Param::Special(s) => format!("{s:?}"),
    };
    let op = match &p.op {
        ParamOp::Get => "get".to_string(),
        ParamOp::Length => "len".to_string(),
        ParamOp::Indirect => "indirect".to_string(),
        ParamOp::Keys => "keys".to_string(),
        ParamOp::Default {
            kind,
            null_too,
            word,
        } => {
            let kind = match kind {
                DefaultKind::Use => "use",
                DefaultKind::Assign => "assign",
                DefaultKind::Error => "error",
                DefaultKind::Alternative => "alt",
            };
            format!("{kind}:{null_too}:{}", shape(&word.parts))
        }
        ParamOp::TrimPrefix { longest, pattern } => {
            format!("trimp:{longest}:{}", shape(&pattern.parts))
        }
        ParamOp::TrimSuffix { longest, pattern } => {
            format!("trims:{longest}:{}", shape(&pattern.parts))
        }
        ParamOp::Replace {
            mode,
            pattern,
            replacement,
        } => {
            let mode = match mode {
                ReplaceMode::First => "first",
                ReplaceMode::All => "all",
                ReplaceMode::Prefix => "prefix",
                ReplaceMode::Suffix => "suffix",
            };
            format!(
                "replace:{mode}:{}:{}",
                shape(&pattern.parts),
                shape(&replacement.parts)
            )
        }
        ParamOp::Slice { offset, length } => format!(
            "slice:{}:{}",
            arith(offset),
            length.as_ref().map_or("-".to_string(), arith)
        ),
        ParamOp::Case { upper, all } => format!("case:{upper}:{all}"),
        ParamOp::Quote => "quote".to_string(),
    };
    format!("{name}|{op}")
}

fn shape(parts: &[WordPart]) -> String {
    parts
        .iter()
        .map(|part| match part {
            WordPart::Literal { text, .. } => format!("L({text})"),
            WordPart::Escaped { ch, .. } => format!("E({ch})"),
            WordPart::SingleQuoted { text, .. } => format!("S({text})"),
            WordPart::DoubleQuoted { parts, .. } => format!("D[{}]", shape(parts)),
            WordPart::Param(p) => format!("P({})", param_shape(p)),
            WordPart::Tilde { user, .. } => format!("T({})", user.as_deref().unwrap_or("")),
            WordPart::CommandSubst { body, .. } => format!("C{}", body.len()),
            WordPart::Arith { expr, .. } => format!("A<{}>", arith(expr)),
            WordPart::ProcessSubst { output, body, .. } => {
                format!("{}{}", if *output { ">(" } else { "<(" }, body.len())
            }
            WordPart::Array { elements, .. } => format!(
                "[{}]",
                elements
                    .iter()
                    .map(|e| match &e.key {
                        Some(k) => format!("{}={}", shape(&k.parts), shape(&e.value.parts)),
                        None => shape(&e.value.parts),
                    })
                    .collect::<Vec<_>>()
                    .join(" ")
            ),
        })
        .collect()
}

fn op_symbol(op: BinaryOp) -> &'static str {
    match op {
        BinaryOp::Comma => ",",
        BinaryOp::Or => "||",
        BinaryOp::And => "&&",
        BinaryOp::BitOr => "|",
        BinaryOp::BitXor => "^",
        BinaryOp::BitAnd => "&",
        BinaryOp::Eq => "==",
        BinaryOp::Ne => "!=",
        BinaryOp::Lt => "<",
        BinaryOp::Le => "<=",
        BinaryOp::Gt => ">",
        BinaryOp::Ge => ">=",
        BinaryOp::Shl => "<<",
        BinaryOp::Shr => ">>",
        BinaryOp::Add => "+",
        BinaryOp::Sub => "-",
        BinaryOp::Mul => "*",
        BinaryOp::Div => "/",
        BinaryOp::Rem => "%",
        BinaryOp::Pow => "**",
    }
}

fn arith(expr: &Arith) -> String {
    match expr {
        Arith::Number(n) => n.to_string(),
        Arith::Var(v) => v.to_string(),
        Arith::Element { name, index } => format!("{name}[{}]", arith(index)),
        Arith::Param(p) => format!("${}", param_shape(p)),
        Arith::CommandSubst(items) => format!("$({})", items.len()),
        Arith::Expand(w) => format!("X({})", shape(&w.parts)),
        Arith::Unary(op, e) => {
            let op = match op {
                UnaryOp::Plus => "+",
                UnaryOp::Minus => "-",
                UnaryOp::Not => "!",
                UnaryOp::BitNot => "~",
            };
            format!("({op}{})", arith(e))
        }
        Arith::Binary(op, a, b) => format!("({} {} {})", arith(a), op_symbol(*op), arith(b)),
        Arith::Assign { op, target, value } => format!(
            "({} {}= {})",
            arith(target),
            op.map_or("", op_symbol),
            arith(value)
        ),
        Arith::Step {
            increment,
            prefix,
            target,
        } => {
            let sym = if *increment { "++" } else { "--" };
            if *prefix {
                format!("({sym}{})", arith(target))
            } else {
                format!("({}{sym})", arith(target))
            }
        }
        Arith::Ternary(c, a, b) => format!("({} ? {} : {})", arith(c), arith(a), arith(b)),
    }
}

fn args(src: &str) -> Vec<String> {
    simple(src).words.iter().map(|w| shape(&w.parts)).collect()
}

fn arg(src: &str) -> String {
    let words = args(&format!("echo {src}"));
    assert_eq!(words.len(), 2, "{src:?} should be one word: {words:?}");
    words[1].clone()
}

fn items_len(kind: &CompoundKind) -> usize {
    match kind {
        CompoundKind::Brace(items) | CompoundKind::Subshell(items) => items.len(),
        other => unreachable!("not a group: {other:?}"),
    }
}

fn names(items: &[ListItem]) -> Vec<String> {
    items
        .iter()
        .map(|i| match i.pipeline.commands.first() {
            Some(Command::Simple(c)) => {
                c.words.first().map(|w| shape(&w.parts)).unwrap_or_default()
            }
            _ => "?".to_string(),
        })
        .collect()
}

#[test]
fn word_parts_table() {
    let table: &[(&str, &str)] = &[
        ("plain", "L(plain)"),
        ("a$x", "L(a)P(x|get)"),
        ("'a b'", "S(a b)"),
        ("''", "S()"),
        ("\"\"", "D[]"),
        ("\"a $x b\"", "D[L(a )P(x|get)L( b)]"),
        ("a'b'\"c\"d", "L(a)S(b)D[L(c)]L(d)"),
        ("\\$", "E($)"),
        ("a\\ b", "L(a)E( )L(b)"),
        ("\"\\$\\\"\\\\\\`\"", "D[E($)E(\")E(\\)E(`)]"),
        ("\"\\q\"", "D[L(\\q)]"),
        ("\"a\\\nb\"", "D[L(ab)]"),
        ("a\\\nb", "L(ab)"),
        ("$'a\\nb'", "S(a\nb)"),
        ("$'\\t\\\\\\'\\\"'", "S(\t\\'\")"),
        ("$'\\x41\\u00e9\\0101\\101'", "S(Aé\u{8}1A)"),
        ("$'\\e\\a\\b\\f\\r\\v'", "S(\u{1b}\u{7}\u{8}\u{c}\r\u{b})"),
        ("$'\\xe2\\x82\\xac'", "S(€)"),
        ("$x", "P(x|get)"),
        ("${x}", "P(x|get)"),
        ("$1", "P(1|get)"),
        ("${10}", "P(10|get)"),
        ("$0", "P(ShellName|get)"),
        ("$@", "P(All|get)"),
        ("$*", "P(Joined|get)"),
        ("$#", "P(Count|get)"),
        ("$?", "P(Status|get)"),
        ("$-", "P(Flags|get)"),
        ("$$", "P(ShellPid|get)"),
        ("$!", "P(LastBackground|get)"),
        ("$", "L($)"),
        ("a$", "L(a$)"),
        ("${#x}", "P(x|len)"),
        ("${#}", "P(Count|get)"),
        ("${!x}", "P(x|indirect)"),
        ("${!a[@]}", "P(a[@]|keys)"),
        ("${!a[*]}", "P(a[*]|keys)"),
        ("${a[@]}", "P(a[@]|get)"),
        ("${a[*]}", "P(a[*]|get)"),
        ("${a[i]}", "P(a[L(i)]|get)"),
        ("${a[$i]}", "P(a[P(i|get)]|get)"),
        ("${#a[@]}", "P(a[@]|len)"),
        ("${x:-w}", "P(x|use:true:L(w))"),
        ("${x-w}", "P(x|use:false:L(w))"),
        ("${x:=w}", "P(x|assign:true:L(w))"),
        ("${x=w}", "P(x|assign:false:L(w))"),
        ("${x:?w}", "P(x|error:true:L(w))"),
        ("${x?w}", "P(x|error:false:L(w))"),
        ("${x:+w}", "P(x|alt:true:L(w))"),
        ("${x+w}", "P(x|alt:false:L(w))"),
        ("${x:-}", "P(x|use:true:)"),
        ("${x:-a b $y}", "P(x|use:true:L(a b )P(y|get))"),
        ("${x:-${y:-z}}", "P(x|use:true:P(y|use:true:L(z)))"),
        ("\"${x:-'a'}\"", "D[P(x|use:true:L('a'))]"),
        ("${x#p}", "P(x|trimp:false:L(p))"),
        ("${x##*/}", "P(x|trimp:true:L(*/))"),
        ("${x%p}", "P(x|trims:false:L(p))"),
        ("${x%%.*}", "P(x|trims:true:L(.*))"),
        ("${x/p/r}", "P(x|replace:first:L(p):L(r))"),
        ("${x//p/r}", "P(x|replace:all:L(p):L(r))"),
        ("${x/#p/r}", "P(x|replace:prefix:L(p):L(r))"),
        ("${x/%p/r}", "P(x|replace:suffix:L(p):L(r))"),
        ("${x/p}", "P(x|replace:first:L(p):)"),
        ("${x//\\//_}", "P(x|replace:all:E(/):L(_))"),
        ("${x:1}", "P(x|slice:1:-)"),
        ("${x:1:2}", "P(x|slice:1:2)"),
        ("${x: -1}", "P(x|slice:(-1):-)"),
        ("${x:$a+1:b*2}", "P(x|slice:($a|get + 1):(b * 2))"),
        ("${x^}", "P(x|case:true:false)"),
        ("${x^^}", "P(x|case:true:true)"),
        ("${x,}", "P(x|case:false:false)"),
        ("${x,,}", "P(x|case:false:true)"),
        ("${x@Q}", "P(x|quote)"),
        ("~", "T()"),
        ("~/x", "T()L(/x)"),
        ("~root", "T(root)"),
        ("~root/x", "T(root)L(/x)"),
        ("a~", "L(a~)"),
        ("\\~", "E(~)"),
        ("'~'", "S(~)"),
        ("x=~/b:~u/c", "L(x=)T()L(/b:)T(u)L(/c)"),
        ("$(echo a)", "C1"),
        ("`echo a`", "C1"),
        ("\"`echo \\`echo a\\``\"", "D[C1]"),
        ("$(a; b)", "C2"),
        ("$(a | b)", "C1"),
        ("$()", "C0"),
        ("$( (a) )", "C1"),
        ("$((a); b)", "C2"),
        ("$((1+2))", "A<(1 + 2)>"),
        ("$(( 1 + 2 ))", "A<(1 + 2)>"),
        ("$(( ))", "A<0>"),
        ("$((1+$((2*3))))", "A<(1 + (2 * 3))>"),
        ("\"$((1))\"", "D[A<1>]"),
        ("<(ls)", "<(1"),
        (">(cat)", ">(1"),
        ("x<(ls)", "L(x)<(1"),
    ];
    for (src, want) in table {
        assert_eq!(arg(src), *want, "word {src:?}");
    }
}

#[test]
fn arithmetic_table() {
    let table: &[(&str, &str)] = &[
        ("1+2*3", "(1 + (2 * 3))"),
        ("(1+2)*3", "((1 + 2) * 3)"),
        ("1-2-3", "((1 - 2) - 3)"),
        ("2**3**2", "(2 ** (3 ** 2))"),
        ("-2**2", "((-2) ** 2)"),
        ("2**-1", "(2 ** (-1))"),
        ("!a", "(!a)"),
        ("~a", "(~a)"),
        ("- -1", "(-(-1))"),
        ("a<b", "(a < b)"),
        ("a<=b", "(a <= b)"),
        ("a>=b", "(a >= b)"),
        ("a==b", "(a == b)"),
        ("a!=b", "(a != b)"),
        ("a<<2", "(a << 2)"),
        ("a>>2", "(a >> 2)"),
        ("a&b|c^d", "((a & b) | (c ^ d))"),
        ("a&&b||c", "((a && b) || c)"),
        ("a%b/c", "((a % b) / c)"),
        ("a=1", "(a = 1)"),
        ("a+=1", "(a += 1)"),
        ("a-=1", "(a -= 1)"),
        ("a*=1", "(a *= 1)"),
        ("a/=1", "(a /= 1)"),
        ("a%=1", "(a %= 1)"),
        ("a<<=1", "(a <<= 1)"),
        ("a>>=1", "(a >>= 1)"),
        ("a&=1", "(a &= 1)"),
        ("a^=1", "(a ^= 1)"),
        ("a|=1", "(a |= 1)"),
        ("a=b=3", "(a = (b = 3))"),
        ("a++", "(a++)"),
        ("a--", "(a--)"),
        ("++a", "(++a)"),
        ("--a", "(--a)"),
        ("a+++b", "((a++) + b)"),
        ("x[1+1]=2", "(x[(1 + 1)] = 2)"),
        ("x[i]++", "(x[i]++)"),
        ("a?b:c", "(a ? b : c)"),
        ("a?b:c?d:e", "(a ? b : (c ? d : e))"),
        ("a=b?1:2", "(a = (b ? 1 : 2))"),
        ("1,2", "(1 , 2)"),
        ("a=1,b=2", "((a = 1) , (b = 2))"),
        ("0x1F", "31"),
        ("0Xff", "255"),
        ("017", "15"),
        ("2#101", "5"),
        ("64#zZ", "2301"),
        ("16#ff", "255"),
        ("36#Z", "35"),
        ("0", "0"),
        ("9223372036854775807+1", "(9223372036854775807 + 1)"),
        ("$x+${y}", "($x|get + $y|get)"),
        ("$(echo 3)+1", "($(1) + 1)"),
        ("$((1+2))*3", "((1 + 2) * 3)"),
        ("$1+$#", "($1|get + $Count|get)"),
        ("\"${#a[@]}\" == 0", "($a[@]|len == 0)"),
        ("10#$n", "X(L(10#)P(n|get))"),
        ("0x${h}", "X(L(0x)P(h|get))"),
        ("v_$x = 1", "(X(L(v_)P(x|get)) = 1)"),
        ("${a}${b} + 1", "(X(P(a|get)P(b|get)) + 1)"),
    ];
    for (src, want) in table {
        let command = format!("(( {src} ))");
        match compound(&command).kind {
            CompoundKind::Arith(expr) => assert_eq!(arith(&expr), *want, "arith {src:?}"),
            other => panic!("{command:?}: {other:?}"),
        }
    }
    for src in [
        "1 +", "1 2", "a b", "09", "2#", "65#1", "1#0", "0x", "a[", "a[]", "1=2", "++1", "a ? b",
        "@", "1e3", "$'a'",
    ] {
        assert_eq!(err_code(&format!("(( {src} ))")), "E_ARITH", "{src:?}");
    }
    assert_eq!(err_code("echo ${x:1+"), "E_UNCLOSED_ARITH");
    assert_eq!(err_code("echo $(( 1 +"), "E_UNEXPECTED_EOF");
}

#[test]
fn if_while_until_for() {
    let c = compound("if a; then b; elif c; then d; e; else f; fi");
    let CompoundKind::If {
        branches,
        otherwise,
    } = c.kind
    else {
        panic!("not an if")
    };
    assert_eq!(branches.len(), 2);
    assert_eq!(names(&branches[0].cond), ["L(a)"]);
    assert_eq!(names(&branches[1].body), ["L(d)", "L(e)"]);
    assert_eq!(names(&otherwise.expect("else")), ["L(f)"]);

    let CompoundKind::If {
        otherwise,
        branches,
    } = compound("if a\nthen\n b\nfi").kind
    else {
        panic!()
    };
    assert!(otherwise.is_none());
    assert_eq!(branches.len(), 1);

    let CompoundKind::Loop { until, cond, body } = compound("while a; do b; done").kind else {
        panic!()
    };
    assert!(!until);
    assert_eq!(
        (names(&cond), names(&body)),
        (vec!["L(a)".to_string()], vec!["L(b)".to_string()])
    );
    let CompoundKind::Loop { until, .. } = compound("until a; do b; done").kind else {
        panic!()
    };
    assert!(until);

    let CompoundKind::For { var, words, body } =
        compound("for x in a \"b c\" $d; do echo; done").kind
    else {
        panic!()
    };
    assert_eq!(var.as_str(), "x");
    let shapes: Vec<_> = words
        .expect("in list")
        .iter()
        .map(|w| shape(&w.parts))
        .collect();
    assert_eq!(shapes, ["L(a)", "D[L(b c)]", "P(d|get)"]);
    assert_eq!(body.len(), 1);

    let CompoundKind::For { words, .. } = compound("for x; do :; done").kind else {
        panic!()
    };
    assert!(words.is_none());
    let CompoundKind::For { words, .. } = compound("for x\ndo :\ndone").kind else {
        panic!()
    };
    assert!(words.is_none());
    let CompoundKind::For { words, .. } = compound("for x in; do :; done").kind else {
        panic!()
    };
    assert_eq!(words.map(|w| w.len()), Some(0));
    let CompoundKind::For { words, .. } = compound("for x in a b\ndo :\ndone").kind else {
        panic!()
    };
    assert_eq!(words.map(|w| w.len()), Some(2));

    let CompoundKind::ArithFor {
        init,
        cond,
        step,
        body,
    } = compound("for ((i=0; i<3; i++)); do echo $i; done").kind
    else {
        panic!()
    };
    assert_eq!(init.as_ref().map(arith).as_deref(), Some("(i = 0)"));
    assert_eq!(cond.as_ref().map(arith).as_deref(), Some("(i < 3)"));
    assert_eq!(step.as_ref().map(arith).as_deref(), Some("(i++)"));
    assert_eq!(body.len(), 1);
    let CompoundKind::ArithFor {
        init, cond, step, ..
    } = compound("for ((;;)) do :; done").kind
    else {
        panic!()
    };
    assert!(init.is_none() && cond.is_none() && step.is_none());
}

#[test]
fn case_terminators_and_patterns() {
    let CompoundKind::Case { word, arms } = compound(
        "case $x in\n a|b) echo 1;;\n (c) echo 2;&\n *.txt|\"q\") echo 3;;&\n d) echo 4\nesac",
    )
    .kind
    else {
        panic!()
    };
    assert_eq!(shape(&word.parts), "P(x|get)");
    assert_eq!(arms.len(), 4);
    let pats: Vec<Vec<String>> = arms
        .iter()
        .map(|a| a.patterns.iter().map(|p| shape(&p.parts)).collect())
        .collect();
    assert_eq!(pats[0], ["L(a)", "L(b)"]);
    assert_eq!(pats[1], ["L(c)"]);
    assert_eq!(pats[2], ["L(*.txt)", "D[L(q)]"]);
    let ends: Vec<CaseEnd> = arms.iter().map(|a| a.end).collect();
    assert_eq!(
        ends,
        [
            CaseEnd::Break,
            CaseEnd::FallThrough,
            CaseEnd::TestNext,
            CaseEnd::Break
        ]
    );
    let CompoundKind::Case { arms, .. } = compound("case x in a) ;; esac").kind else {
        panic!()
    };
    assert!(arms[0].body.is_empty());
    let CompoundKind::Case { arms, .. } = compound("case x in esac").kind else {
        panic!()
    };
    assert!(arms.is_empty());
}

#[test]
fn groups_and_arith_commands() {
    assert_eq!(items_len(&compound("{ a; b; }").kind), 2);
    assert_eq!(items_len(&compound("{ a\n b\n}").kind), 2);
    assert_eq!(items_len(&compound("(a; b)").kind), 2);
    assert_eq!(items_len(&compound("( (a) )").kind), 1);
    let CompoundKind::Subshell(items) = compound("((a); (b))").kind else {
        panic!("((a); (b)) is nested subshells")
    };
    assert_eq!(items.len(), 2);
    let CompoundKind::Subshell(items) = compound("((a) )").kind else {
        panic!()
    };
    assert_eq!(items.len(), 1);
    match compound("(( x = 1 + 2 ))").kind {
        CompoundKind::Arith(e) => assert_eq!(arith(&e), "(x = (1 + 2))"),
        other => panic!("{other:?}"),
    }
    match compound("((1))").kind {
        CompoundKind::Arith(e) => assert_eq!(arith(&e), "1"),
        other => panic!("{other:?}"),
    }
    match compound("(( ))").kind {
        CompoundKind::Arith(e) => assert_eq!(arith(&e), "0"),
        other => panic!("{other:?}"),
    }
    match compound("(((1+2)*3))").kind {
        CompoundKind::Arith(e) => assert_eq!(arith(&e), "((1 + 2) * 3)"),
        other => panic!("{other:?}"),
    }
}

fn test_expr(src: &str) -> TestExpr {
    match compound(src).kind {
        CompoundKind::Test(e) => e,
        other => unreachable!("{src:?}: {other:?}"),
    }
}

fn test_shape(e: &TestExpr) -> String {
    match e {
        TestExpr::Unary(op, w) => format!("U{}({})", op.as_str(), shape(&w.parts)),
        TestExpr::Binary(op, a, b) => {
            format!("B{}({},{})", op.as_str(), shape(&a.parts), shape(&b.parts))
        }
        TestExpr::Match {
            negated,
            subject,
            pattern,
        } => {
            format!(
                "M{}({},{})",
                if *negated { "!" } else { "" },
                shape(&subject.parts),
                shape(&pattern.parts)
            )
        }
        TestExpr::Regex { subject, pattern } => {
            format!("R({},{})", shape(&subject.parts), shape(&pattern.parts))
        }
        TestExpr::NonEmpty(w) => format!("N({})", shape(&w.parts)),
        TestExpr::Not(e) => format!("!{}", test_shape(e)),
        TestExpr::And(a, b) => format!("({} && {})", test_shape(a), test_shape(b)),
        TestExpr::Or(a, b) => format!("({} || {})", test_shape(a), test_shape(b)),
    }
}

#[test]
fn test_command_table() {
    let table: &[(&str, &str)] = &[
        ("[[ x ]]", "N(L(x))"),
        ("[[ -f x ]]", "U-f(L(x))"),
        ("[[ -z \"$a\" ]]", "U-z(D[P(a|get)])"),
        ("[[ -f ]]", "N(L(-f))"),
        ("[[ $a == b* ]]", "M(P(a|get),L(b*))"),
        ("[[ $a = b ]]", "M(P(a|get),L(b))"),
        ("[[ $a != \"b*\" ]]", "M!(P(a|get),D[L(b*)])"),
        ("[[ $a =~ ^(a|b)+[0-9]$ ]]", "R(P(a|get),L(^(a|b)+[0-9]$))"),
        ("[[ $a =~ a\\.b ]]", "R(P(a|get),L(a)E(.)L(b))"),
        ("[[ $a =~ (a b) ]]", "R(P(a|get),L((a b)))"),
        ("[[ a < b ]]", "B<(L(a),L(b))"),
        ("[[ a > b ]]", "B>(L(a),L(b))"),
        ("[[ 1 -eq 2 ]]", "B-eq(L(1),L(2))"),
        ("[[ 1 -ne 2 ]]", "B-ne(L(1),L(2))"),
        ("[[ 1 -lt 2 ]]", "B-lt(L(1),L(2))"),
        ("[[ 1 -le 2 ]]", "B-le(L(1),L(2))"),
        ("[[ 1 -gt 2 ]]", "B-gt(L(1),L(2))"),
        ("[[ 1 -ge 2 ]]", "B-ge(L(1),L(2))"),
        ("[[ a -nt b ]]", "B-nt(L(a),L(b))"),
        ("[[ a -ot b ]]", "B-ot(L(a),L(b))"),
        ("[[ a -ef b ]]", "B-ef(L(a),L(b))"),
        ("[[ ! -d x ]]", "!U-d(L(x))"),
        ("[[ ! ! x ]]", "!!N(L(x))"),
        (
            "[[ -n a && -z b || c ]]",
            "((U-n(L(a)) && U-z(L(b))) || N(L(c)))",
        ),
        ("[[ a || b && c ]]", "(N(L(a)) || (N(L(b)) && N(L(c))))"),
        ("[[ ( a || b ) && c ]]", "((N(L(a)) || N(L(b))) && N(L(c)))"),
        ("[[ a == b &&\n c == d ]]", "(M(L(a),L(b)) && M(L(c),L(d)))"),
        ("[[ $(echo a) == b ]]", "M(C1,L(b))"),
        ("[[ a == b ]] && c", "M(L(a),L(b))"),
    ];
    for (src, want) in table {
        assert_eq!(test_shape(&test_expr(src)), *want, "{src:?}");
    }
    assert_eq!(prog("[[ a == b ]] && c").items.len(), 2);
    let c = compound("[[ a ]] 2>/dev/null");
    assert_eq!(c.redirections.len(), 1);
}

#[test]
fn functions() {
    for src in [
        "f() { echo; }",
        "f ()\n{ echo; }",
        "function f { echo; }",
        "function f() { echo; }",
        "function f ( ) { echo; }",
        "f() ( echo )",
        "f() if a; then b; fi",
        "f() [[ a ]]",
        "f() ((1))",
    ] {
        match first_command(src) {
            Command::Function(f) => assert_eq!(f.name.as_str(), "f", "{src:?}"),
            other => panic!("{src:?}: {other:?}"),
        }
    }
    let Command::Function(f) = first_command("f() { echo; } >out 2>&1") else {
        panic!()
    };
    assert_eq!(f.body.redirections.len(), 2);
    assert!(matches!(f.body.kind, CompoundKind::Brace(_)));
    assert_eq!(err_code("foo-bar() { :; }"), "E_FUNC_NAME");
    assert_eq!(err_code("function 1x { :; }"), "E_FUNC_NAME");
    assert_eq!(err_code("f() echo"), "E_FUNC_BODY");
    assert_eq!(err_code("f()"), "E_FUNC_BODY");
    assert_eq!(err_code("f(x) { :; }"), "E_UNEXPECTED_TOKEN");
    assert_eq!(prog("f() { :; }; f").items.len(), 2);
}

#[test]
fn list_operators_and_pipelines() {
    let p = prog("a && b || c; d & e\nf |& g | h");
    let ops: Vec<_> = p.items.iter().map(|i| i.op).collect();
    assert_eq!(
        ops,
        [
            Some(ListOp::And),
            Some(ListOp::Or),
            Some(ListOp::Seq),
            Some(ListOp::Background),
            Some(ListOp::Seq),
            None
        ]
    );
    assert_eq!(p.items[5].pipeline.commands.len(), 3);
    let Command::Simple(f) = &p.items[5].pipeline.commands[0] else {
        panic!()
    };
    assert_eq!(f.redirections.len(), 1);
    assert_eq!(f.redirections[0].fd, Some(2));
    assert_eq!(f.redirections[0].kind, RedirectKind::DupWrite);
    let neg = prog("! a | b");
    assert!(neg.items[0].pipeline.negated);
    assert_eq!(neg.items[0].pipeline.commands.len(), 2);
    assert!(!prog("a").items[0].pipeline.negated);
    assert_eq!(prog("a &&\n\n b").items.len(), 2);
    assert_eq!(prog("a |\n b").items[0].pipeline.commands.len(), 2);
    assert_eq!(prog("# only a comment\n\n  \n").items.len(), 0);
    assert_eq!(prog("").items.len(), 0);
    assert_eq!(prog("a # trailing\nb").items.len(), 2);
    assert_eq!(args("echo a#b"), ["L(echo)", "L(a#b)"]);
    let CompoundKind::Brace(items) = compound("{ a & b; }").kind else {
        panic!()
    };
    assert_eq!(items.len(), 2);
}

#[test]
fn keywords_only_in_command_position() {
    assert_eq!(
        args("echo if then fi done {"),
        ["L(echo)", "L(if)", "L(then)", "L(fi)", "L(done)", "L({)"]
    );
    assert_eq!(args("echo in ]]"), ["L(echo)", "L(in)", "L(]])"]);
    assert_eq!(args("\"if\" x"), ["D[L(if)]", "L(x)"]);
    assert_eq!(args("\\if x"), ["E(i)L(f)", "L(x)"]);
    assert_eq!(args("{a,b}"), ["L({a,b})"]);
    assert_eq!(args("source f"), ["L(source)", "L(f)"]);
    assert_eq!(args(". f"), ["L(.)", "L(f)"]);
    assert_eq!(args("eval \"echo $x\""), ["L(eval)", "D[L(echo )P(x|get)]"]);
    assert_eq!(args("time ls"), ["L(time)", "L(ls)"]);
    assert_eq!(err_code("fi"), "E_UNEXPECTED_TOKEN");
    assert_eq!(err_code("done"), "E_UNEXPECTED_TOKEN");
    assert_eq!(err_code("}"), "E_UNEXPECTED_TOKEN");
    assert_eq!(err_code("echo a; then"), "E_UNEXPECTED_TOKEN");
    assert_eq!(err_code("if a; then b; done"), "E_UNEXPECTED_TOKEN");
    assert_eq!(err_code(")"), "E_UNEXPECTED_TOKEN");
    assert_eq!(err_code("a ;; b"), "E_UNEXPECTED_TOKEN");
    assert_eq!(err_code("; a"), "E_UNEXPECTED_TOKEN");
    assert_eq!(err_code("(a) b"), "E_UNEXPECTED_TOKEN");
}

#[test]
fn assignments() {
    let c = simple("a=1 b+=2 c[3]=x d= e=$x$(y)\"z\" cmd arg");
    assert_eq!(c.assignments.len(), 5);
    assert_eq!(c.words.len(), 2);
    let a = &c.assignments[0];
    assert_eq!(
        (a.name.as_str(), a.append, a.index.is_none()),
        ("a", false, true)
    );
    assert!(matches!(&a.value, AssignValue::Scalar(w) if shape(&w.parts) == "L(1)"));
    let b = &c.assignments[1];
    assert_eq!((b.name.as_str(), b.append), ("b", true));
    let ci = &c.assignments[2];
    assert_eq!(ci.name.as_str(), "c");
    assert_eq!(
        ci.index.as_ref().map(|w| shape(&w.parts)).as_deref(),
        Some("L(3)")
    );
    assert!(matches!(&ci.value, AssignValue::Scalar(w) if shape(&w.parts) == "L(x)"));
    assert!(matches!(&c.assignments[3].value, AssignValue::Scalar(w) if w.parts.is_empty()));
    assert!(
        matches!(&c.assignments[4].value, AssignValue::Scalar(w) if shape(&w.parts) == "P(x|get)C1D[L(z)]")
    );

    let c = simple("a=(x \"y z\" $w) b+=(1) c=() d=([k]=v [$i]=2 plain)");
    assert!(c.words.is_empty());
    let value = |i: usize| match &c.assignments[i].value {
        AssignValue::Array(els) => els
            .iter()
            .map(|e| {
                format!(
                    "{}={}",
                    e.key.as_ref().map_or(String::new(), |k| shape(&k.parts)),
                    shape(&e.value.parts)
                )
            })
            .collect::<Vec<_>>(),
        other => panic!("{other:?}"),
    };
    assert_eq!(value(0), ["=L(x)", "=D[L(y z)]", "=P(w|get)"]);
    assert!(c.assignments[1].append);
    assert_eq!(value(1), ["=L(1)"]);
    assert!(value(2).is_empty());
    assert_eq!(value(3), ["L(k)=L(v)", "P(i|get)=L(2)", "=L(plain)"]);
    let multi = simple("a=(\n  x # c\n  y\n)");
    assert!(matches!(&multi.assignments[0].value, AssignValue::Array(e) if e.len() == 2));

    let plain = simple("a=1");
    assert_eq!(plain.assignments.len(), 1);
    assert!(plain.words.is_empty());
    assert_eq!(args("echo a=1"), ["L(echo)", "L(a=1)"]);
    let after = simple("cmd a=1");
    assert!(after.assignments.is_empty());
    assert_eq!(args("cmd a[1]=2"), ["L(cmd)", "L(a[1]=2)"]);
    assert_eq!(
        args("echo a[1] b[$i]"),
        ["L(echo)", "L(a[1])", "L(b[)P(i|get)L(])"]
    );
    assert_eq!(args("echo a[ b"), ["L(echo)", "L(a[)", "L(b)"]);
    let redir_first = simple(">f a=1 cmd");
    assert_eq!(redir_first.assignments.len(), 1);
    assert_eq!(redir_first.redirections.len(), 1);
    let tilde = simple("a=~/x:~u b[1]=~");
    assert!(
        matches!(&tilde.assignments[0].value, AssignValue::Scalar(w) if shape(&w.parts) == "T()L(/x:)T(u)")
    );
    assert!(
        matches!(&tilde.assignments[1].value, AssignValue::Scalar(w) if shape(&w.parts) == "T()")
    );

    for src in [
        "echo a=(1)",
        "cmd x=(1)",
        "echo > a=(1)",
        "for x in a=(1); do :; done",
    ] {
        assert_eq!(err_code(src), "E_UNEXPECTED_TOKEN", "{src:?}");
    }
    assert_eq!(err_code("a=(1 2"), "E_UNEXPECTED_EOF");
    assert_eq!(err_code("a=([k]v)"), "E_BAD_ASSIGN");
}

#[test]
fn indexed_assignment_subscripts() {
    let c = simple("a[i + 1]=x b[$i]+=y");
    assert_eq!(c.assignments.len(), 2);
    assert!(c.words.is_empty());
    let a = &c.assignments[0];
    assert_eq!(a.name.as_str(), "a");
    assert!(!a.append);
    assert_eq!(
        a.index.as_ref().map(|w| shape(&w.parts)).as_deref(),
        Some("L(i + 1)")
    );
    assert!(matches!(&a.value, AssignValue::Scalar(w) if shape(&w.parts) == "L(x)"));
    let b = &c.assignments[1];
    assert_eq!(b.name.as_str(), "b");
    assert!(b.append);
    assert_eq!(
        b.index.as_ref().map(|w| shape(&w.parts)).as_deref(),
        Some("P(i|get)")
    );
    assert!(matches!(&b.value, AssignValue::Scalar(w) if shape(&w.parts) == "L(y)"));
}

#[test]
fn parse_arith_parses_runtime_text() {
    assert!(matches!(
        shell_syntax::parse_arith("1 + 2").unwrap(),
        Arith::Binary(BinaryOp::Add, _, _)
    ));
    match shell_syntax::parse_arith("10#$n").unwrap() {
        Arith::Expand(w) => assert_eq!(shape(&w.parts), "L(10#)P(n|get)"),
        other => panic!("{other:?}"),
    }
    assert_eq!(
        arith(&shell_syntax::parse_arith("v_$x = 1").unwrap()),
        "(X(L(v_)P(x|get)) = 1)"
    );
    assert!(shell_syntax::parse_arith("1 +").is_err());
    assert!(shell_syntax::parse_arith("1 2").is_err());
}

#[test]
fn declaration_utilities_keep_arrays_in_words() {
    for util in ["declare", "typeset", "local", "export", "readonly"] {
        let words = args(&format!("{util} -a x=(1 [k]=b) y+=(2) z=3 w"));
        assert_eq!(
            words,
            [
                format!("L({util})"),
                "L(-a)".into(),
                "L(x=)[L(1) L(k)=L(b)]".into(),
                "L(y+=)[L(2)]".into(),
                "L(z=3)".into(),
                "L(w)".into()
            ],
            "{util}"
        );
    }
    let c = simple("declare -A m=([a]=1)");
    assert!(
        matches!(c.words[2].parts.as_slice(), [WordPart::Literal { text, .. }, WordPart::Array { .. }] if text == "m=")
    );
    assert!(c.assignments.is_empty());
}

#[test]
fn redirections() {
    let table: &[(&str, Option<u32>, RedirectKind, &str)] = &[
        ("cmd <f", None, RedirectKind::Read, "L(f)"),
        ("cmd >f", None, RedirectKind::Write, "L(f)"),
        ("cmd >>f", None, RedirectKind::Append, "L(f)"),
        ("cmd >|f", None, RedirectKind::Clobber, "L(f)"),
        ("cmd <>f", None, RedirectKind::ReadWrite, "L(f)"),
        ("cmd &>f", None, RedirectKind::WriteBoth, "L(f)"),
        ("cmd &>>f", None, RedirectKind::AppendBoth, "L(f)"),
        ("cmd >&f", None, RedirectKind::WriteBoth, "L(f)"),
        ("cmd >&2", None, RedirectKind::DupWrite, "L(2)"),
        ("cmd >&-", None, RedirectKind::DupWrite, "L(-)"),
        ("cmd >&$fd", None, RedirectKind::DupWrite, "P(fd|get)"),
        ("cmd <&3", None, RedirectKind::DupRead, "L(3)"),
        ("cmd <&-", None, RedirectKind::DupRead, "L(-)"),
        ("cmd 2>f", Some(2), RedirectKind::Write, "L(f)"),
        ("cmd 2>>f", Some(2), RedirectKind::Append, "L(f)"),
        ("cmd 2>&1", Some(2), RedirectKind::DupWrite, "L(1)"),
        ("cmd 1>&2", Some(1), RedirectKind::DupWrite, "L(2)"),
        ("cmd 10>f", Some(10), RedirectKind::Write, "L(f)"),
        ("cmd 3<f", Some(3), RedirectKind::Read, "L(f)"),
        ("cmd 3<&0", Some(3), RedirectKind::DupRead, "L(0)"),
        ("cmd 3<>f", Some(3), RedirectKind::ReadWrite, "L(f)"),
        ("cmd 2>|f", Some(2), RedirectKind::Clobber, "L(f)"),
        ("cmd <<<word", None, RedirectKind::HereString, "L(word)"),
        (
            "cmd <<< \"a $b\"",
            None,
            RedirectKind::HereString,
            "D[L(a )P(b|get)]",
        ),
        ("cmd 3<<<x", Some(3), RedirectKind::HereString, "L(x)"),
        ("cmd > \"a b\"", None, RedirectKind::Write, "D[L(a b)]"),
        ("cmd >$out", None, RedirectKind::Write, "P(out|get)"),
    ];
    for (src, fd, kind, target) in table {
        let c = simple(src);
        assert_eq!(c.words.len(), 1, "{src:?}");
        assert_eq!(c.redirections.len(), 1, "{src:?}");
        let r = &c.redirections[0];
        assert_eq!(
            (r.fd, r.kind, shape(&r.target.parts).as_str()),
            (*fd, *kind, *target),
            "{src:?}"
        );
    }
    let c = simple("2>err cmd a >out <in b");
    assert_eq!(c.words.len(), 3);
    assert_eq!(c.redirections.len(), 3);
    let c = simple("echo a2>f");
    assert_eq!(args("echo a2>f"), ["L(echo)", "L(a2)"]);
    assert_eq!(c.redirections[0].fd, None);
    assert_eq!(args("echo 2 >f"), ["L(echo)", "L(2)"]);
    let c = compound("while a; do b; done <in >out 2>&1");
    assert_eq!(c.redirections.len(), 3);
    assert_eq!(compound("{ a; } > f").redirections.len(), 1);
    assert_eq!(compound("( a ) 2>f").redirections.len(), 1);
    assert_eq!(compound("if a; then b; fi >f").redirections.len(), 1);
    assert_eq!(compound("case x in a) :;; esac >f").redirections.len(), 1);
    assert_eq!(compound("for x in a; do :; done >f").redirections.len(), 1);
    assert_eq!(compound("((1)) >f").redirections.len(), 1);
    assert_eq!(err_code("cmd >"), "E_EXPECTED_REDIR_TARGET");
    assert_eq!(err_code("cmd > ;"), "E_EXPECTED_REDIR_TARGET");
    assert_eq!(err_code("cmd <"), "E_EXPECTED_REDIR_TARGET");
    assert_eq!(err_code("cmd 99999999999>f"), "E_BAD_FD");
}

fn heredoc_bodies(src: &str) -> Vec<(RedirectKind, String)> {
    let mut out = Vec::new();
    for item in prog(src).items {
        for cmd in item.pipeline.commands {
            if let Command::Simple(c) = cmd {
                for r in c.redirections {
                    out.push((r.kind, shape(&r.target.parts)));
                }
            }
        }
    }
    out
}

#[test]
fn here_documents() {
    assert_eq!(
        heredoc_bodies("cat <<EOF\nline $x\nsecond \\$y\nEOF\necho after"),
        [(
            RedirectKind::HereDoc,
            "L(line )P(x|get)L(\nsecond )E($)L(y\n)".to_string()
        )]
    );
    let p = prog("cat <<EOF\nbody\nEOF\necho after");
    assert_eq!(p.items.len(), 2);
    assert_eq!(names(&p.items), ["L(cat)", "L(echo)"]);
    assert_eq!(
        heredoc_bodies("cat <<'EOF'\n$x `y` \\z\nEOF"),
        [(RedirectKind::HereDoc, "S($x `y` \\z\n)".to_string())]
    );
    assert_eq!(
        heredoc_bodies("cat <<\"EOF\"\n$x\nEOF"),
        [(RedirectKind::HereDoc, "S($x\n)".to_string())]
    );
    assert_eq!(
        heredoc_bodies("cat <<\\EOF\n$x\nEOF"),
        [(RedirectKind::HereDoc, "S($x\n)".to_string())]
    );
    assert_eq!(
        heredoc_bodies("cat <<E\"O\"F\n$x\nEOF"),
        [(RedirectKind::HereDoc, "S($x\n)".to_string())]
    );
    assert_eq!(
        heredoc_bodies("cat <<-EOF\n\t\tindented $x\n\tmore\n\t\tEOF\n"),
        [(
            RedirectKind::HereDoc,
            "L(indented )P(x|get)L(\nmore\n)".to_string()
        )]
    );
    assert_eq!(
        heredoc_bodies("cat <<-'EOF'\n\ta\n\t\tb\n\tEOF"),
        [(RedirectKind::HereDoc, "S(a\nb\n)".to_string())]
    );
    assert_eq!(
        heredoc_bodies("cat <<A <<B\none\nA\ntwo\nB\n"),
        [
            (RedirectKind::HereDoc, "L(one\n)".to_string()),
            (RedirectKind::HereDoc, "L(two\n)".to_string())
        ]
    );
    assert_eq!(
        heredoc_bodies("cat <<A; cat <<B\none\nA\ntwo\nB\n"),
        [
            (RedirectKind::HereDoc, "L(one\n)".to_string()),
            (RedirectKind::HereDoc, "L(two\n)".to_string())
        ]
    );
    assert_eq!(
        heredoc_bodies("cat <<EOF\nEOF\n"),
        [(RedirectKind::HereDoc, String::new())]
    );
    assert_eq!(
        heredoc_bodies("cat <<EOF\n\\\njoined\nEOF"),
        [(RedirectKind::HereDoc, "L(joined\n)".to_string())]
    );
    assert_eq!(
        heredoc_bodies("cat <<EOF\n$(echo a) `b` ${c:-d} $((1+1))\nEOF"),
        [(
            RedirectKind::HereDoc,
            "C1L( )C1L( )P(c|use:true:L(d))L( )A<(1 + 1)>L(\n)".to_string()
        )]
    );
    assert_eq!(
        heredoc_bodies("cat <<EOF\n\"q\" 'r'\nEOF"),
        [(RedirectKind::HereDoc, "L(\"q\" 'r'\n)".to_string())]
    );
    assert_eq!(
        heredoc_bodies("cat <<EOF; echo \"a\nb\"\nBODY\nEOF\n"),
        [(RedirectKind::HereDoc, "L(BODY\n)".to_string())]
    );
    assert_eq!(
        heredoc_bodies("cat <<EOF\nEOF"),
        [(RedirectKind::HereDoc, String::new())]
    );
    let nested = prog("if x; then cat <<EOF\nbody\nEOF\nfi\necho after");
    assert_eq!(nested.items.len(), 2);
    let pipeline = prog("cat <<EOF | tr a b\nbody\nEOF\n");
    assert_eq!(pipeline.items[0].pipeline.commands.len(), 2);
    let in_subst = prog("x=$(cat <<EOF\nbody\nEOF\n)\necho y");
    assert_eq!(in_subst.items.len(), 2);
    let fd = simple("cat 3<<EOF\nx\nEOF\n");
    assert_eq!(fd.redirections[0].fd, Some(3));
    assert_eq!(err_code("cat <<EOF\nbody\n"), "E_UNTERMINATED_HEREDOC");
    assert_eq!(err_code("cat <<EOF"), "E_UNTERMINATED_HEREDOC");
    assert_eq!(
        err_code("cat <<EOF\nbody\nEOFX\n"),
        "E_UNTERMINATED_HEREDOC"
    );
    assert_eq!(err_code("cat <<-EOF\nx\n  EOF\n"), "E_UNTERMINATED_HEREDOC");
    assert_eq!(err_code("cat <<"), "E_EXPECTED_REDIR_TARGET");
}

#[test]
fn contract_spans_stay_inside_the_source() {
    let src = "x=\"é\" echo $'é' ${é:-é}";
    let p = parse(src);
    match p {
        Ok(p) => assert!(p.span.end <= src.len()),
        Err(e) => assert!(
            e.span.end <= src.len()
                && src.is_char_boundary(e.span.start)
                && src.is_char_boundary(e.span.end)
        ),
    }
    let src = "echo `echo \\$x é` end";
    let p = prog(src);
    let Command::Simple(c) = &p.items[0].pipeline.commands[0] else {
        panic!()
    };
    for w in &c.words {
        assert!(src.is_char_boundary(w.span.start) && src.is_char_boundary(w.span.end));
    }
    let slice = c.words[0].span.slice(src);
    assert_eq!(slice, "echo");
    let WordPart::CommandSubst { span, .. } = &c.words[1].parts[0] else {
        panic!()
    };
    assert_eq!(span.slice(src), "`echo \\$x é`");
}

#[test]
fn koash_syntax_is_unchanged() {
    let c = simple("@sql SELECT 5 AS n WHERE n > 1 | to json");
    assert_eq!(c.words.len(), 2);
    assert!(c.redirections.is_empty());
    assert_eq!(shape(&c.words[1].parts), "S(SELECT 5 AS n WHERE n > 1)");
    assert_eq!(
        prog("@sql SELECT 5 AS n WHERE n > 1 | to json").items[0]
            .pipeline
            .commands
            .len(),
        2
    );

    for (src, source) in [
        (
            "@sql SELECT 'a' || 'b' AS v | to json",
            "S(SELECT 'a' || 'b' AS v)",
        ),
        ("@sql SELECT 'a' ||'b' AS v", "S(SELECT 'a' ||'b' AS v)"),
        ("@js throw 0 || new Error", "S(throw 0 || new Error)"),
        ("@py print(1, (2))", "S(print(1, (2)))"),
        ("@py x = 2*(3+4)", "S(x = 2*(3+4))"),
        ("@js let s = `a ${1}`", "S(let s = `a ${1}`)"),
    ] {
        let c = simple(src);
        assert_eq!(c.words.len(), 2, "{src:?}");
        assert_eq!(shape(&c.words[1].parts), source, "{src:?}");
    }
    assert_eq!(args("@py 'print(1)'"), ["L(@py)", "S(print(1))"]);
    assert_eq!(args("@sql \"select 1\""), ["L(@sql)", "D[L(select 1)]"]);
    assert_eq!(args("@sql"), ["L(@sql)"]);
    assert_eq!(args("@py script.py"), ["L(@py)", "L(script.py)"]);
    let p = prog("@py import no_such_module_zz || echo recovered");
    assert_eq!(p.items[0].op, Some(ListOp::Or));
    assert_eq!(names(&p.items), ["L(@py)", "L(echo)"]);
    let p = prog("cd a; @py 'import os; print(os.getcwd())'; cd ../b");
    assert_eq!(p.items.len(), 3);
    let p = prog("x=$(@sql select 1)");
    assert_eq!(p.items.len(), 1);
    let p = prog("@py x > y");
    let Command::Simple(c) = &p.items[0].pipeline.commands[0] else {
        panic!()
    };
    assert_eq!(c.redirections.len(), 1);

    assert_eq!(
        args("where size >= 100"),
        ["L(where)", "L(size)", "L(>=)", "L(100)"]
    );
    assert_eq!(
        args("where size <= 100"),
        ["L(where)", "L(size)", "L(<=)", "L(100)"]
    );
    assert_eq!(
        args("where size > 100"),
        ["L(where)", "L(size)", "L(>)", "L(100)"]
    );
    assert_eq!(
        args("where size < 100"),
        ["L(where)", "L(size)", "L(<)", "L(100)"]
    );
    assert_eq!(
        args("where name == foo"),
        ["L(where)", "L(name)", "L(==)", "L(foo)"]
    );
    assert_eq!(
        args("where name != foo"),
        ["L(where)", "L(name)", "L(!=)", "L(foo)"]
    );
    let c = simple("where n > 2");
    assert!(c.redirections.is_empty());
    let p = prog("@sql \"select 3 as n\" | where n > 2");
    let Command::Simple(c) = &p.items[0].pipeline.commands[1] else {
        panic!()
    };
    assert_eq!(c.words.len(), 4);
    assert!(c.redirections.is_empty());
    let c = simple("echo where > f");
    assert_eq!(c.redirections.len(), 1);
    let c = simple("where >f");
    assert_eq!(c.redirections.len(), 1);
}

#[test]
fn unsupported_constructs() {
    for src in [
        "coproc cat",
        "echo @(a|b)",
        "echo !(a)",
        "echo +(a)",
        "echo *(a)",
        "echo ?(a)",
        "case x in @(a|b)) :;; esac",
        "[[ $x == +(a|b) ]]",
        "echo ${x/@(a)/b}",
        "echo {fd}>file",
        "echo {fd}<file",
        "echo ${!pre*}",
        "echo ${!pre@}",
        "echo ${x@U}",
        "echo ${x^^[a-z]}",
        "echo ${!x:-d}",
        "echo ${!1-}",
    ] {
        assert_eq!(err_code(src), "E_UNSUPPORTED", "{src:?}");
        let e = parse(src).expect_err("unsupported");
        assert!(e.hint.is_some(), "{src:?} lacks a hint");
    }
    assert_eq!(
        args("echo \"@(a)\" '*(b)' \\@\\(a\\) a@b"),
        [
            "L(echo)",
            "D[L(@(a))]",
            "S(*(b))",
            "E(@)E(()L(a)E())",
            "L(a@b)"
        ]
    );
    assert_eq!(args("echo $x*"), ["L(echo)", "P(x|get)L(*)"]);
    assert_eq!(args("echo *.c?"), ["L(echo)", "L(*.c?)"]);
    match test_expr("[[ $x =~ a+(b) ]]") {
        TestExpr::Regex { .. } => {}
        other => panic!("{other:?}"),
    }
    assert!(parse("echo $((2*(3+4)))").is_ok());
    assert!(parse("(( 2*(3+4) ))").is_ok());
    assert!(parse("case $x in *) :;; esac").is_ok());
}

#[test]
fn syntax_error_codes_and_spans() {
    let table: &[(&str, &str)] = &[
        ("echo 'abc", "E_UNCLOSED_SINGLE_QUOTE"),
        ("echo \"abc", "E_UNCLOSED_DOUBLE_QUOTE"),
        ("echo \"abc $(x", "E_UNCLOSED_SUBST"),
        ("echo $(x", "E_UNCLOSED_SUBST"),
        ("echo <(x", "E_UNCLOSED_SUBST"),
        ("echo >(x", "E_UNCLOSED_SUBST"),
        ("echo ${x", "E_UNCLOSED_BRACE"),
        ("echo ${x:-", "E_UNCLOSED_BRACE"),
        ("echo ${x:-a", "E_UNCLOSED_BRACE"),
        ("echo ${a[1}", "E_UNCLOSED_BRACE"),
        ("echo ${}", "E_BAD_SUBST"),
        ("echo ${1x}", "E_BAD_SUBST"),
        ("echo ${x!}", "E_BAD_SUBST"),
        ("echo ${a[]}", "E_BAD_SUBST"),
        ("echo `abc", "E_UNCLOSED_BACKTICK"),
        ("echo $'abc", "E_UNCLOSED_SINGLE_QUOTE"),
        ("echo $((1+2", "E_UNEXPECTED_EOF"),
        ("(( 1+2", "E_UNEXPECTED_EOF"),
        ("if a; then b", "E_UNEXPECTED_EOF"),
        ("if a; then b; fi fi", "E_UNEXPECTED_TOKEN"),
        ("if a", "E_UNEXPECTED_EOF"),
        ("if", "E_UNEXPECTED_EOF"),
        ("if a; then fi", "E_EXPECTED_COMMAND"),
        ("if a; fi", "E_UNEXPECTED_TOKEN"),
        ("while a; do b", "E_UNEXPECTED_EOF"),
        ("until a", "E_UNEXPECTED_EOF"),
        ("for x in a; do b", "E_UNEXPECTED_EOF"),
        ("for x in a", "E_UNEXPECTED_EOF"),
        ("for 1x in a; do :; done", "E_BAD_FOR_VAR"),
        ("for ((i=0;i<3;i++", "E_UNCLOSED_ARITH"),
        ("case x in a) b", "E_UNEXPECTED_EOF"),
        ("case x in a) b;;", "E_UNEXPECTED_EOF"),
        ("case x a) b;; esac", "E_UNEXPECTED_TOKEN"),
        ("case x in a b) :;; esac", "E_UNEXPECTED_TOKEN"),
        ("{ a", "E_UNEXPECTED_EOF"),
        ("{ a }", "E_UNEXPECTED_EOF"),
        ("{ }", "E_EXPECTED_COMMAND"),
        ("( a", "E_UNEXPECTED_EOF"),
        ("()", "E_EXPECTED_COMMAND"),
        ("a | ", "E_EXPECTED_PIPE_CMD"),
        ("a |\n", "E_EXPECTED_PIPE_CMD"),
        ("a | ; b", "E_EXPECTED_PIPE_CMD"),
        ("a && ", "E_EXPECTED_COMMAND"),
        ("a || ", "E_EXPECTED_COMMAND"),
        ("a && ; b", "E_UNEXPECTED_TOKEN"),
        ("!", "E_EXPECTED_COMMAND"),
        ("[[ a == b", "E_UNEXPECTED_EOF"),
        ("[[ ]]", "E_TEST_SYNTAX"),
        ("[[ a b ]]", "E_UNEXPECTED_TOKEN"),
        ("[[ a == ]]", "E_TEST_SYNTAX"),
        ("[[ a ; ]]", "E_UNEXPECTED_TOKEN"),
        ("[[ ( a ]]", "E_UNEXPECTED_TOKEN"),
        ("function", "E_UNEXPECTED_EOF"),
        ("echo a;;", "E_UNEXPECTED_TOKEN"),
    ];
    for (src, code) in table {
        assert_eq!(err_code(src), *code, "{src:?}");
    }
    let e = parse("echo hi\nif a; then b").expect_err("incomplete");
    assert_eq!(&"echo hi\nif a; then b"[e.span.start..e.span.end], "if");
    assert!(e.hint.as_deref().is_some_and(|h| h.contains("fi")));
    for (src, _) in table {
        let e = parse(src).expect_err("error");
        assert!(!e.message.is_empty(), "{src:?}");
        assert!(
            src.is_char_boundary(e.span.start) && src.is_char_boundary(e.span.end),
            "{src:?}"
        );
    }
    let deep = format!("{}a{}", "$(".repeat(5000), ")".repeat(5000));
    assert_eq!(err_code(&format!("echo {deep}")), "E_NESTING");
    assert_eq!(err_code(&"(".repeat(20_000)), "E_NESTING");
    assert_eq!(err_code(&"{ ".repeat(20_000)), "E_NESTING");
    assert_eq!(
        err_code(&format!("echo {}", "${a:-".repeat(20_000))),
        "E_NESTING"
    );
    assert_eq!(
        err_code(&format!("(( {}1 ))", "(".repeat(20_000))),
        "E_NESTING"
    );
    assert_eq!(
        err_code(&format!("(( {}1 ))", "-".repeat(20_000))),
        "E_NESTING"
    );
    assert_eq!(
        err_code(&format!("(( {}1 ))", "2**".repeat(20_000))),
        "E_NESTING"
    );
    assert_eq!(
        err_code(&format!("(( {} ))", "a=".repeat(20_000))),
        "E_NESTING"
    );
    assert!(parse(&format!("echo {}x{}", "$(".repeat(25), ")".repeat(25))).is_ok());
}

#[test]
fn line_continuation_detection() {
    for src in [
        "echo a \\",
        "echo 'abc",
        "echo \"abc",
        "if true; then",
        "while true; do",
        "for x in a b; do",
        "case x in",
        "{ echo",
        "( echo",
        "echo a |",
        "echo a &&",
        "echo a ||",
        "cat <<EOF",
        "cat <<EOF\nbody",
        "echo $(",
        "echo `",
        "echo ${x",
        "f() {",
        "[[ a ==",
        "a=(1 2",
        "if a; then b; elif",
        "echo $((1 +",
        "echo \"a $(echo",
    ] {
        assert!(line_continues(src), "{src:?} should continue");
    }
    for src in [
        "echo a",
        "",
        "echo a # comment \\",
        "echo 'a' \"b\"",
        "if true; then echo; fi",
        "echo a \\\\",
        "cat <<EOF\nbody\nEOF",
        "fi",
        "echo )",
        "echo a;",
        "echo a &",
    ] {
        assert!(!line_continues(src), "{src:?} should not continue");
    }
}

#[test]
fn tokenizer_view() {
    let tokens = tokenize("a | b && c || d ; e & f\n").expect("tokens");
    assert_eq!(tokens.len(), 13);
    let tokens = tokenize("cat <<EOF\nbody $x\nEOF\necho").expect("tokens");
    let words = tokens
        .iter()
        .filter(|t| matches!(t.kind, shell_syntax::TokenKind::Word(_)))
        .count();
    assert_eq!(words, 3);
    for t in tokenize("echo $(a b) > f 2>&1 (x)").expect("tokens") {
        assert!(t.span.start <= t.span.end);
    }
    assert!(tokenize("echo 'x").is_err());
}

#[test]
fn alias_expansion() {
    let aliases = |name: &str| match name {
        "ll" => Some("ls -l".to_string()),
        "g" => Some("git ".to_string()),
        "loop" => Some("loop".to_string()),
        "both" => Some("a; b".to_string()),
        "x" => Some("if".to_string()),
        _ => None,
    };
    let expand = |src: &str| expand_aliases(src, aliases).into_owned();
    assert_eq!(expand("ll"), "ls -l");
    assert_eq!(expand("echo ll"), "echo ll");
    assert_eq!(expand("a | ll"), "a | ls -l");
    assert_eq!(expand("a && ll; ll"), "a && ls -l; ls -l");
    assert_eq!(expand("g ll"), "git  ls -l");
    assert_eq!(expand("loop"), "loop");
    assert_eq!(expand("both"), "a; b");
    assert_eq!(expand("v=1 ll"), "v=1 ls -l");
    assert_eq!(expand(">f ll"), ">f ls -l");
    assert_eq!(expand("if ll; then ll; fi"), "if ls -l; then ls -l; fi");
    assert_eq!(
        expand("while ll; do ll; done"),
        "while ls -l; do ls -l; done"
    );
    assert_eq!(expand("! ll"), "! ls -l");
    assert_eq!(expand("{ ll; }"), "{ ls -l; }");
    assert_eq!(expand("(ll)"), "(ls -l)");
    assert_eq!(
        expand("for ll in ll; do ll; done"),
        "for ll in ll; do ls -l; done"
    );
    assert_eq!(
        expand("case ll in ll) ll;; esac; ll"),
        "case ll in ll) ls -l;; esac; ls -l"
    );
    assert_eq!(
        expand("case a in a|ll) :;; ll) :;; esac"),
        "case a in a|ll) :;; ll) :;; esac"
    );
    assert_eq!(
        expand("cat <<EOF\nll\nEOF\nll"),
        "cat <<EOF\nll\nEOF\nls -l"
    );
    assert_eq!(expand("echo 'unterminated ll"), "echo 'unterminated ll");
    assert_eq!(expand("'ll'"), "'ll'");
    assert_eq!(expand("time ll"), "time ll");
    assert!(matches!(
        expand_aliases("echo a", aliases),
        std::borrow::Cow::Borrowed(_)
    ));
}
