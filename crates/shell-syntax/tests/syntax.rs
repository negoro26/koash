use shell_syntax::ast::{
    Arith, AssignValue, Assignment, CaseEnd, Command, Compound, CompoundKind, ListItem, ListOp,
    Param, ParamExpansion, ParamOp, RedirectKind, Redirection, Subscript, TestExpr, Word, WordPart,
};
use shell_syntax::{Program, expand_aliases, line_continues, parse, parse_arith, tokenize};

const BINARY: [&str; 20] = [
    ",", "||", "&&", "|", "^", "&", "==", "!=", "<", "<=", ">", ">=", "<<", ">>", "+", "-", "*",
    "/", "%", "**",
];

fn prog(src: &str) -> Program {
    parse(src).unwrap_or_else(|e| unreachable!("{src:?} failed to parse: {e:?}"))
}

fn err_code(src: &str) -> String {
    let Err(e) = parse(src) else {
        unreachable!("{src:?} should not parse")
    };
    assert!(src.is_char_boundary(e.span.start) && src.is_char_boundary(e.span.end));
    assert!(e.span.start <= e.span.end && e.span.end <= src.len() && !e.message.is_empty());
    e.code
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
    let sh = |w: &Word| shape(&w.parts);
    let lower = |kind: String| kind.to_lowercase();
    let op = match &p.op {
        ParamOp::Get => "get".to_string(),
        ParamOp::Length => "len".to_string(),
        ParamOp::Indirect => "indirect".to_string(),
        ParamOp::Keys => "keys".to_string(),
        ParamOp::Default {
            kind,
            null_too,
            word,
        } => format!("{}:{null_too}:{}", lower(format!("{kind:?}")), sh(word)),
        ParamOp::TrimPrefix { longest, pattern } => format!("trimp:{longest}:{}", sh(pattern)),
        ParamOp::TrimSuffix { longest, pattern } => format!("trims:{longest}:{}", sh(pattern)),
        ParamOp::Replace {
            mode,
            pattern,
            replacement,
        } => format!(
            "replace:{}:{}:{}",
            lower(format!("{mode:?}")),
            sh(pattern),
            sh(replacement)
        ),
        ParamOp::Slice { offset, length } => {
            format!(
                "slice:{}:{}",
                arith(offset),
                length.as_ref().map_or("-".into(), arith)
            )
        }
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
            WordPart::Array { elements, .. } => {
                let each: Vec<_> = elements.iter().map(element).collect();
                format!("[{}]", each.join(" "))
            }
        })
        .collect()
}

fn element(e: &shell_syntax::ast::ArrayElement) -> String {
    match &e.key {
        Some(k) => format!("{}={}", shape(&k.parts), shape(&e.value.parts)),
        None => shape(&e.value.parts),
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
        Arith::Unary(op, e) => format!("({}{})", ["+", "-", "!", "~"][*op as usize], arith(e)),
        Arith::Binary(op, a, b) => format!("({} {} {})", arith(a), BINARY[*op as usize], arith(b)),
        Arith::Assign { op, target, value } => {
            let op = op.map_or("", |o| BINARY[o as usize]);
            format!("({} {op}= {})", arith(target), arith(value))
        }
        Arith::Step {
            increment,
            prefix,
            target,
        } => {
            let sym = if *increment { "++" } else { "--" };
            match prefix {
                true => format!("({sym}{})", arith(target)),
                false => format!("({}{sym})", arith(target)),
            }
        }
        Arith::Ternary(c, a, b) => format!("({} ? {} : {})", arith(c), arith(a), arith(b)),
    }
}

fn test_shape(e: &TestExpr) -> String {
    let (s, t) = (|w: &Word| shape(&w.parts), test_shape);
    match e {
        TestExpr::Unary(op, w) => format!("U{}({})", op.as_str(), s(w)),
        TestExpr::Binary(op, a, b) => format!("B{}({},{})", op.as_str(), s(a), s(b)),
        TestExpr::Match {
            negated,
            subject,
            pattern,
        } => format!(
            "M{}({},{})",
            if *negated { "!" } else { "" },
            s(subject),
            s(pattern)
        ),
        TestExpr::Regex { subject, pattern } => format!("R({},{})", s(subject), s(pattern)),
        TestExpr::NonEmpty(w) => format!("N({})", s(w)),
        TestExpr::Not(e) => format!("!{}", t(e)),
        TestExpr::And(a, b) => format!("({} && {})", t(a), t(b)),
        TestExpr::Or(a, b) => format!("({} || {})", t(a), t(b)),
    }
}

fn text(src: &str, w: &Word) -> String {
    w.span.slice(src).to_string()
}

fn redir(src: &str, r: &Redirection) -> String {
    let target = match r.kind {
        RedirectKind::HereDoc => shape(&r.target.parts),
        _ => text(src, &r.target),
    };
    format!(
        "{}{:?}:{target}",
        r.fd.map_or(String::new(), |f| f.to_string()),
        r.kind
    )
}

fn items(src: &str, items: &[ListItem]) -> String {
    let each: Vec<_> = items
        .iter()
        .map(|item| {
            let op = match item.op {
                Some(ListOp::Seq) => ";",
                Some(ListOp::And) => " &&",
                Some(ListOp::Or) => " ||",
                Some(ListOp::Background) => " &",
                None => "",
            };
            let commands: Vec<_> = item
                .pipeline
                .commands
                .iter()
                .map(|c| command(src, c))
                .collect();
            let bang = if item.pipeline.negated { "! " } else { "" };
            format!("{bang}{}{op}", commands.join(" | "))
        })
        .collect();
    each.join(" ")
}

fn command(src: &str, c: &Command) -> String {
    match c {
        Command::Simple(s) => {
            let mut parts: Vec<String> = s
                .assignments
                .iter()
                .map(|a| a.span.slice(src).to_string())
                .collect();
            parts.extend(s.words.iter().map(|w| text(src, w)));
            parts.extend(s.redirections.iter().map(|r| redir(src, r)));
            parts.join(" ")
        }
        Command::Compound(c) => compound(src, c),
        Command::Function(f) => format!("{}() {}", f.name, compound(src, &f.body)),
    }
}

fn compound(src: &str, c: &Compound) -> String {
    let i = |list: &[ListItem]| items(src, list);
    let mut out = match &c.kind {
        CompoundKind::Brace(list) => format!("{{ {} }}", i(list)),
        CompoundKind::Subshell(list) => format!("({})", i(list)),
        CompoundKind::If {
            branches,
            otherwise,
        } => {
            let mut out = String::new();
            for (n, b) in branches.iter().enumerate() {
                let kw = if n == 0 { "if" } else { " elif" };
                out += &format!("{kw} {} then {}", i(&b.cond), i(&b.body));
            }
            if let Some(e) = otherwise {
                out += &format!(" else {}", i(e));
            }
            out + " fi"
        }
        CompoundKind::Loop { until, cond, body } => {
            let kw = if *until { "until" } else { "while" };
            format!("{kw} {} do {} done", i(cond), i(body))
        }
        CompoundKind::For { var, words, body } => {
            let words = words.iter().flatten().map(|w| format!(" {}", text(src, w)));
            let list = if c_has_in(words.clone().count(), &c.kind) {
                " in"
            } else {
                ""
            };
            format!(
                "for {var}{list}{}; do {} done",
                words.collect::<String>(),
                i(body)
            )
        }
        CompoundKind::ArithFor {
            init,
            cond,
            step,
            body,
        } => {
            let o = |a: &Option<Arith>| a.as_ref().map_or(String::new(), arith);
            format!(
                "for (({};{};{})); do {} done",
                o(init),
                o(cond),
                o(step),
                i(body)
            )
        }
        CompoundKind::Case { word, arms } => {
            let arms: Vec<_> = arms
                .iter()
                .map(|a| {
                    let pats: Vec<_> = a.patterns.iter().map(|p| text(src, p)).collect();
                    let end = match a.end {
                        CaseEnd::Break => ";;",
                        CaseEnd::FallThrough => ";&",
                        CaseEnd::TestNext => ";;&",
                    };
                    format!("{}) {}{end}", pats.join("|"), i(&a.body))
                })
                .collect();
            let arms: String = arms.iter().map(|a| format!(" {a}")).collect();
            format!("case {} in{arms} esac", text(src, word))
        }
        CompoundKind::Arith(e) => format!("(( {} ))", arith(e)),
        CompoundKind::Test(t) => format!("[[ {} ]]", test_shape(t)),
    };
    for r in &c.redirections {
        out += &format!(" {}", redir(src, r));
    }
    out
}

fn c_has_in(_count: usize, kind: &CompoundKind) -> bool {
    matches!(kind, CompoundKind::For { words: Some(_), .. })
}

fn sx(src: &str) -> String {
    items(src, &prog(src).items)
        .trim_end_matches(';')
        .to_string()
}

fn first_simple(src: &str) -> shell_syntax::ast::SimpleCommand {
    match prog(src).items.remove(0).pipeline.commands.remove(0) {
        Command::Simple(c) => c,
        other => unreachable!("{src:?}: {other:?}"),
    }
}

fn args(src: &str) -> Vec<String> {
    first_simple(src)
        .words
        .iter()
        .map(|w| shape(&w.parts))
        .collect()
}

fn assignment(a: &Assignment) -> String {
    let index = a
        .index
        .as_ref()
        .map_or(String::new(), |w| format!("[{}]", shape(&w.parts)));
    let value = match &a.value {
        AssignValue::Scalar(w) => shape(&w.parts),
        AssignValue::Array(els) => format!(
            "({})",
            els.iter().map(element).collect::<Vec<_>>().join(" ")
        ),
    };
    format!(
        "{}{}{index}={value}",
        a.name,
        if a.append { "+" } else { "" }
    )
}

fn cases(rows: &[(&str, &str)], f: impl Fn(&str) -> String) {
    let bad: Vec<_> = rows
        .iter()
        .filter(|(src, want)| f(src) != *want)
        .map(|(src, want)| format!("{src:?}: want {want:?}, got {:?}", f(src)))
        .collect();
    assert!(bad.is_empty(), "{}", bad.join("\n"));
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
        ("${x:+w}", "P(x|alternative:true:L(w))"),
        ("${x+w}", "P(x|alternative:false:L(w))"),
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
    cases(table, |src| {
        let words = args(&format!("echo {src}"));
        assert_eq!(words.len(), 2, "{src:?} should be one word: {words:?}");
        words[1].clone()
    });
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
    cases(table, |src| {
        match &prog(&format!("(( {src} ))")).items[0].pipeline.commands[0] {
            Command::Compound(Compound {
                kind: CompoundKind::Arith(e),
                ..
            }) => arith(e),
            other => unreachable!("{src:?}: {other:?}"),
        }
    });
    for src in [
        "1 +", "1 2", "a b", "09", "2#", "65#1", "1#0", "0x", "a[", "a[]", "1=2", "++1", "a ? b",
        "@", "1e3", "$'a'",
    ] {
        assert_eq!(err_code(&format!("(( {src} ))")), "E_ARITH", "{src:?}");
    }
    assert_eq!(err_code("echo ${x:1+"), "E_UNCLOSED_ARITH");
    assert_eq!(err_code("echo $(( 1 +"), "E_UNEXPECTED_EOF");
    assert_eq!(
        arith(&parse_arith("v_$x = 1").unwrap()),
        "(X(L(v_)P(x|get)) = 1)"
    );
    assert!(matches!(parse_arith("10#$n"), Ok(Arith::Expand(_))));
    assert!(parse_arith("1 +").is_err() && parse_arith("1 2").is_err());
}

#[test]
fn compound_commands_and_lists() {
    let same = [
        "if a; then b; elif c; then d; e; else f; fi",
        "while a; do b; done",
        "until a; do b; done",
        "for x in a \"b c\" $d; do echo; done",
        "for x; do :; done",
        "for x in; do :; done",
        "case $x in a|b) echo 1;; c) echo 2;& *.txt|\"q\") echo 3;;& d) echo 4;; esac",
        "case x in a) ;; esac",
        "case x in esac",
        "{ a; b; }",
        "(a; b)",
        "((a); (b))",
        "(( (x = (1 + 2)) ))",
        "(( 0 ))",
        "for ((;;)); do :; done",
        "a && b || c; d & e",
        "! a | b",
    ];
    for src in same {
        assert_eq!(sx(src), src);
    }
    cases(
        &[
            ("if a\nthen\n b\nfi", "if a; then b; fi"),
            ("for x in a b\ndo :\ndone", "for x in a b; do :; done"),
            (
                "for ((i=0; i<3; i++)); do echo $i; done",
                "for (((i = 0);(i < 3);(i++))); do echo $i; done",
            ),
            (
                "case $x in\n (a|b) echo 1;;\n d) echo 4\nesac",
                "case $x in a|b) echo 1;; d) echo 4;;; esac",
            ),
            ("{ a\n b\n}", "{ a; b; }"),
            ("( (a) )", "((a))"),
            ("((a) )", "((a))"),
            ("(( x = 1 + 2 ))", "(( (x = (1 + 2)) ))"),
            ("((1))", "(( 1 ))"),
            ("(( ))", "(( 0 ))"),
            ("(((1+2)*3))", "(( ((1 + 2) * 3) ))"),
            ("a |& b", "a 2DupWrite:|& | b"),
            (
                "a && b || c; d & e\nf |& g | h",
                "a && b || c; d & e; f 2DupWrite:|& | g | h",
            ),
            ("a &&\n\n b", "a && b"),
            ("a |\n b", "a | b"),
            ("# only a comment\n\n  \n", ""),
            ("a # trailing\nb", "a; b"),
            ("{ a & b; }", "{ a & b; }"),
            ("f() { echo; }", "f() { echo; }"),
            ("f ()\n{ echo; }", "f() { echo; }"),
            ("function f { echo; }", "f() { echo; }"),
            ("function f ( ) { echo; }", "f() { echo; }"),
            ("f() ( echo )", "f() (echo)"),
            ("f() if a; then b; fi", "f() if a; then b; fi"),
            ("f() [[ a ]]", "f() [[ N(L(a)) ]]"),
            ("f() ((1))", "f() (( 1 ))"),
            (
                "f() { echo; } >out 2>&1",
                "f() { echo; } Write:out 2DupWrite:1",
            ),
            ("f() { :; }; f", "f() { :; }; f"),
            (
                "while a; do b; done <in >out 2>&1",
                "while a; do b; done Read:in Write:out 2DupWrite:1",
            ),
            ("{ a; } > f", "{ a; } Write:f"),
            ("( a ) 2>f", "(a) 2Write:f"),
            ("if a; then b; fi >f", "if a; then b; fi Write:f"),
            ("case x in a) :;; esac >f", "case x in a) :;; esac Write:f"),
            (
                "for x in a; do :; done >f",
                "for x in a; do :; done Write:f",
            ),
            ("((1)) >f", "(( 1 )) Write:f"),
            ("[[ a ]] 2>/dev/null", "[[ N(L(a)) ]] 2Write:/dev/null"),
        ],
        sx,
    );
}

#[test]
fn keywords_only_in_command_position() {
    assert_eq!(
        args("echo if then fi done { in ]]"),
        [
            "L(echo)", "L(if)", "L(then)", "L(fi)", "L(done)", "L({)", "L(in)", "L(]])"
        ]
    );
    assert_eq!(args("\"if\" x"), ["D[L(if)]", "L(x)"]);
    assert_eq!(args("\\if x"), ["E(i)L(f)", "L(x)"]);
    assert_eq!(args("{a,b} echo#x"), ["L({a,b})", "L(echo#x)"]);
    for src in [
        "fi",
        "done",
        "}",
        "echo a; then",
        "if a; then b; done",
        ")",
        "a ;; b",
        "; a",
        "(a) b",
    ] {
        assert_eq!(err_code(src), "E_UNEXPECTED_TOKEN", "{src:?}");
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
    cases(table, |src| {
        match &prog(src).items[0].pipeline.commands[0] {
            Command::Compound(Compound {
                kind: CompoundKind::Test(e),
                ..
            }) => test_shape(e),
            other => unreachable!("{src:?}: {other:?}"),
        }
    });
    assert_eq!(prog("[[ a == b ]] && c").items.len(), 2);
}

#[test]
fn functions_and_their_errors() {
    for (src, code) in [
        ("foo-bar() { :; }", "E_FUNC_NAME"),
        ("function 1x { :; }", "E_FUNC_NAME"),
        ("f() echo", "E_FUNC_BODY"),
        ("f()", "E_FUNC_BODY"),
        ("f(x) { :; }", "E_UNEXPECTED_TOKEN"),
    ] {
        assert_eq!(err_code(src), code, "{src:?}");
    }
}

#[test]
fn assignments() {
    let c = first_simple("a=1 b+=2 c[3]=x d= e=$x$(y)\"z\" cmd arg");
    let got: Vec<_> = c.assignments.iter().map(assignment).collect();
    assert_eq!(
        got,
        [
            "a=L(1)",
            "b+=L(2)",
            "c[L(3)]=L(x)",
            "d=",
            "e=P(x|get)C1D[L(z)]"
        ]
    );
    assert_eq!(c.words.len(), 2);
    let c =
        first_simple("a=(x \"y z\" $w) b+=(1) c=() d=([k]=v [$i]=2 plain) e=(\n  x # c\n  y\n)");
    let got: Vec<_> = c.assignments.iter().map(assignment).collect();
    assert_eq!(
        got,
        [
            "a=(L(x) D[L(y z)] P(w|get))",
            "b+=(L(1))",
            "c=()",
            "d=(L(k)=L(v) P(i|get)=L(2) L(plain))",
            "e=(L(x) L(y))"
        ]
    );
    assert!(c.words.is_empty());
    let c = first_simple("a[i + 1]=x b[$i]+=y a=~/x:~u b[1]=~ >f");
    let got: Vec<_> = c.assignments.iter().map(assignment).collect();
    assert_eq!(
        got,
        [
            "a[L(i + 1)]=L(x)",
            "b+[P(i|get)]=L(y)",
            "a=T()L(/x:)T(u)",
            "b[L(1)]=T()"
        ]
    );
    assert_eq!(c.redirections.len(), 1);
    for (src, want) in [
        ("echo a=1", vec!["L(echo)", "L(a=1)"]),
        ("cmd a=1", vec!["L(cmd)", "L(a=1)"]),
        ("cmd a[1]=2", vec!["L(cmd)", "L(a[1]=2)"]),
        (
            "echo a[1] b[$i]",
            vec!["L(echo)", "L(a[1])", "L(b[)P(i|get)L(])"],
        ),
        ("echo a[ b", vec!["L(echo)", "L(a[)", "L(b)"]),
        ("echo a#b", vec!["L(echo)", "L(a#b)"]),
    ] {
        assert_eq!(args(src), want, "{src:?}");
    }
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
    for util in ["declare", "typeset", "local", "export", "readonly"] {
        let want = [
            format!("L({util})"),
            "L(-a)".into(),
            "L(x=)[L(1) L(k)=L(b)]".into(),
            "L(y+=)[L(2)]".into(),
            "L(z=3)".into(),
        ];
        assert_eq!(
            args(&format!("{util} -a x=(1 [k]=b) y+=(2) z=3")),
            want,
            "{util}"
        );
    }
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
        let c = first_simple(src);
        assert_eq!((c.words.len(), c.redirections.len()), (1, 1), "{src:?}");
        let r = &c.redirections[0];
        assert_eq!(
            (r.fd, r.kind, shape(&r.target.parts).as_str()),
            (*fd, *kind, *target),
            "{src:?}"
        );
    }
    cases(
        &[
            (
                "2>err cmd a >out <in b",
                "cmd a b 2Write:err Write:out Read:in",
            ),
            ("echo a2>f", "echo a2 Write:f"),
            ("echo 2 >f", "echo 2 Write:f"),
            ("echo where > f", "echo where Write:f"),
        ],
        sx,
    );
    for (src, code) in [
        ("cmd >", "E_EXPECTED_REDIR_TARGET"),
        ("cmd > ;", "E_EXPECTED_REDIR_TARGET"),
        ("cmd <", "E_EXPECTED_REDIR_TARGET"),
        ("cmd 99999999999>f", "E_BAD_FD"),
    ] {
        assert_eq!(err_code(src), code, "{src:?}");
    }
}

#[test]
fn here_documents() {
    cases(
        &[
            (
                "cat <<EOF\nline $x\nsecond \\$y\nEOF\necho after",
                "cat HereDoc:L(line )P(x|get)L(\nsecond )E($)L(y\n); echo after",
            ),
            (
                "cat <<'EOF'\n$x `y` \\z\nEOF",
                "cat HereDoc:S($x `y` \\z\n)",
            ),
            ("cat <<\"EOF\"\n$x\nEOF", "cat HereDoc:S($x\n)"),
            ("cat <<\\EOF\n$x\nEOF", "cat HereDoc:S($x\n)"),
            ("cat <<E\"O\"F\n$x\nEOF", "cat HereDoc:S($x\n)"),
            (
                "cat <<-EOF\n\t\tindented $x\n\tmore\n\t\tEOF\n",
                "cat HereDoc:L(indented )P(x|get)L(\nmore\n)",
            ),
            ("cat <<-'EOF'\n\ta\n\t\tb\n\tEOF", "cat HereDoc:S(a\nb\n)"),
            (
                "cat <<A <<B\none\nA\ntwo\nB\n",
                "cat HereDoc:L(one\n) HereDoc:L(two\n)",
            ),
            (
                "cat <<A; cat <<B\none\nA\ntwo\nB\n",
                "cat HereDoc:L(one\n); cat HereDoc:L(two\n)",
            ),
            ("cat <<EOF\nEOF\n", "cat HereDoc:"),
            ("cat <<EOF\nEOF", "cat HereDoc:"),
            ("cat <<EOF\n\\\njoined\nEOF", "cat HereDoc:L(joined\n)"),
            (
                "cat <<EOF\n$(echo a) `b` ${c:-d} $((1+1))\nEOF",
                "cat HereDoc:C1L( )C1L( )P(c|use:true:L(d))L( )A<(1 + 1)>L(\n)",
            ),
            ("cat <<EOF\n\"q\" 'r'\nEOF", "cat HereDoc:L(\"q\" 'r'\n)"),
            (
                "cat <<EOF; echo \"a\nb\"\nBODY\nEOF\n",
                "cat HereDoc:L(BODY\n); echo \"a\nb\"",
            ),
            (
                "if x; then cat <<EOF\nbody\nEOF\nfi\necho after",
                "if x; then cat HereDoc:L(body\n); fi; echo after",
            ),
            (
                "cat <<EOF | tr a b\nbody\nEOF\n",
                "cat HereDoc:L(body\n) | tr a b",
            ),
            (
                "x=$(cat <<EOF\nbody\nEOF\n)\necho y",
                "x=$(cat <<EOF\nbody\nEOF\n); echo y",
            ),
            ("cat 3<<EOF\nx\nEOF\n", "cat 3HereDoc:L(x\n)"),
        ],
        sx,
    );
    for (src, code) in [
        ("cat <<EOF\nbody\n", "E_UNTERMINATED_HEREDOC"),
        ("cat <<EOF", "E_UNTERMINATED_HEREDOC"),
        ("cat <<EOF\nbody\nEOFX\n", "E_UNTERMINATED_HEREDOC"),
        ("cat <<-EOF\nx\n  EOF\n", "E_UNTERMINATED_HEREDOC"),
        ("cat <<", "E_EXPECTED_REDIR_TARGET"),
    ] {
        assert_eq!(err_code(src), code, "{src:?}");
    }
}

#[test]
fn spans_stay_inside_the_source() {
    let src = "echo `echo \\$x é` end";
    let Command::Simple(c) = &prog(src).items[0].pipeline.commands[0] else {
        panic!()
    };
    assert_eq!(c.words[0].span.slice(src), "echo");
    let WordPart::CommandSubst { span, .. } = &c.words[1].parts[0] else {
        panic!()
    };
    assert_eq!(span.slice(src), "`echo \\$x é`");
}

#[test]
fn where_glue_and_unsupported_constructs() {
    for op in [">=", "<=", ">", "<", "==", "!="] {
        let want = [
            "L(where)".to_string(),
            "L(size)".into(),
            format!("L({op})"),
            "L(100)".into(),
        ];
        assert_eq!(args(&format!("where size {op} 100")), want);
    }
    assert!(first_simple("where n > 2").redirections.is_empty());
    assert!(first_simple("where >f").redirections.len() == 1);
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
        assert!(
            parse(src).unwrap_err().hint.is_some(),
            "{src:?} lacks a hint"
        );
    }
    assert_eq!(
        args("echo \"@(a)\" '*(b)' \\@\\(a\\) a@b $x* *.c?"),
        [
            "L(echo)",
            "D[L(@(a))]",
            "S(*(b))",
            "E(@)E(()L(a)E())",
            "L(a@b)",
            "P(x|get)L(*)",
            "L(*.c?)"
        ]
    );
    for src in [
        "[[ $x =~ a+(b) ]]",
        "echo $((2*(3+4)))",
        "(( 2*(3+4) ))",
        "case $x in *) :;; esac",
    ] {
        assert!(parse(src).is_ok(), "{src:?}");
    }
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
    let src = "echo hi\nif a; then b";
    let e = parse(src).unwrap_err();
    assert_eq!(&src[e.span.start..e.span.end], "if");
    assert!(e.hint.as_deref().is_some_and(|h| h.contains("fi")));
    let deep =
        |prefix: &str, unit: &str, tail: &str| format!("{prefix}{}{tail}", unit.repeat(20_000));
    for src in [
        format!("echo {}a{}", "$(".repeat(5000), ")".repeat(5000)),
        deep("", "(", ""),
        deep("", "{ ", ""),
        deep("echo ", "${a:-", ""),
        deep("(( ", "(", "1 ))"),
        deep("(( ", "-", "1 ))"),
        deep("(( ", "2**", "1 ))"),
        deep("(( ", "a=", " ))"),
    ] {
        assert_eq!(err_code(&src), "E_NESTING");
    }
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
    assert_eq!(tokenize("a | b && c || d ; e & f\n").unwrap().len(), 13);
    let tokens = tokenize("cat <<EOF\nbody $x\nEOF\necho").unwrap();
    assert_eq!(
        tokens
            .iter()
            .filter(|t| matches!(t.kind, shell_syntax::TokenKind::Word(_)))
            .count(),
        3
    );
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
    for (src, want) in [
        ("ll", "ls -l"),
        ("echo ll", "echo ll"),
        ("a | ll", "a | ls -l"),
        ("a && ll; ll", "a && ls -l; ls -l"),
        ("g ll", "git  ls -l"),
        ("loop", "loop"),
        ("both", "a; b"),
        ("v=1 ll", "v=1 ls -l"),
        (">f ll", ">f ls -l"),
        ("if ll; then ll; fi", "if ls -l; then ls -l; fi"),
        ("while ll; do ll; done", "while ls -l; do ls -l; done"),
        ("! ll", "! ls -l"),
        ("{ ll; }", "{ ls -l; }"),
        ("(ll)", "(ls -l)"),
        ("for ll in ll; do ll; done", "for ll in ll; do ls -l; done"),
        (
            "case ll in ll) ll;; esac; ll",
            "case ll in ll) ls -l;; esac; ls -l",
        ),
        (
            "case a in a|ll) :;; ll) :;; esac",
            "case a in a|ll) :;; ll) :;; esac",
        ),
        ("cat <<EOF\nll\nEOF\nll", "cat <<EOF\nll\nEOF\nls -l"),
        ("echo 'unterminated ll", "echo 'unterminated ll"),
        ("'ll'", "'ll'"),
        ("time ll", "time ll"),
    ] {
        assert_eq!(expand(src), want, "{src:?}");
    }
    assert!(matches!(
        expand_aliases("echo a", aliases),
        std::borrow::Cow::Borrowed(_)
    ));
}
