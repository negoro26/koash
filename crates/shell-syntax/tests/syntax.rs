use shell_syntax::ast::{
    Arith, ArithPiece, ArrayElement, AssignValue, Assignment, Command, Compound, CompoundKind,
    ListItem, ListOp, Param, ParamExpansion, ParamOp, RedirectKind, Redirection, SimpleCommand,
    Subscript, TestExpr, Word, WordPart,
};
use shell_syntax::{
    Program, expand_aliases, needs_more_input, parse, parse_expanded_arith, tokenize,
};

const BINARY: [&str; 20] = [
    ",", "||", "&&", "|", "^", "&", "==", "!=", "<", "<=", ">", ">=", "<<", ">>", "+", "-", "*",
    "/", "%", "**",
];

fn prog(src: &str) -> Program {
    parse(src).unwrap_or_else(|e| unreachable!("{src:?} failed to parse: {e:?}"))
}

fn source_arith(expr: &str) -> Option<Arith> {
    let program = prog(&format!("for (( {expr}; ; )); do :; done"));
    match program.items.first()?.pipeline.commands.first()? {
        Command::Compound(Compound {
            kind: CompoundKind::ArithFor { init, .. },
            ..
        }) => init.clone(),
        _ => None,
    }
}

fn err_code(src: &str) -> String {
    let Err(e) = parse(src) else {
        unreachable!("{src:?} should not parse")
    };
    assert!(src.is_char_boundary(e.span.start) && src.is_char_boundary(e.span.end));
    assert!(e.span.start <= e.span.end && e.span.end <= src.len() && !e.message.is_empty());
    e.code.to_string()
}

fn param_name(param: &Param) -> String {
    match param {
        Param::Named(n) => n.to_string(),
        Param::Element { name, index } => match index {
            Subscript::All => format!("{name}[@]"),
            Subscript::Joined => format!("{name}[*]"),
            Subscript::Key(w) => format!("{name}[{}]", shape(&w.parts)),
        },
        Param::Positional(n) => n.to_string(),
        Param::Special(s) => format!("{s:?}"),
        Param::Indirect(inner) => format!("!{}", param_name(inner)),
    }
}

fn param_shape(p: &ParamExpansion) -> String {
    let name = param_name(&p.param);
    let sh = |w: &Word| shape(&w.parts);
    let op = match &p.op {
        ParamOp::Get => "get".to_string(),
        ParamOp::Length => "len".to_string(),
        ParamOp::Keys => "keys".to_string(),
        ParamOp::Prefixed { joined } => format!("prefixed:{joined}"),
        ParamOp::Default {
            kind,
            null_too,
            word,
        } => format!("{kind:?}:{null_too}:{}", sh(word)),
        ParamOp::TrimPrefix { longest, pattern } => format!("trimp:{longest}:{}", sh(pattern)),
        ParamOp::TrimSuffix { longest, pattern } => format!("trims:{longest}:{}", sh(pattern)),
        ParamOp::Replace {
            mode,
            pattern,
            replacement,
        } => format!("replace:{mode:?}:{}:{}", sh(pattern), sh(replacement)),
        ParamOp::Slice { offset, length } => {
            format!(
                "slice:{}:{}",
                arith(offset),
                length.as_ref().map_or("-".into(), arith)
            )
        }
        ParamOp::Case {
            upper,
            all,
            pattern,
        } => format!(
            "case:{upper}:{all}:{}",
            pattern.as_ref().map_or(String::new(), sh)
        ),
        ParamOp::Transform(how) => format!("{how:?}").to_lowercase(),
        ParamOp::Invalid => "invalid".to_string(),
        ParamOp::BadTransform => "bad transform".to_string(),
    };
    format!("{name}|{op}")
}

fn shape(parts: &[WordPart]) -> String {
    let each = |p: &WordPart| match p {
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
            format!(
                "[{}]",
                elements.iter().map(element).collect::<Vec<_>>().join(" ")
            )
        }
    };
    parts.iter().map(each).collect()
}

fn element(e: &ArrayElement) -> String {
    let key = e
        .key
        .as_ref()
        .map_or(String::new(), |k| format!("{}=", shape(&k.parts)));
    format!("{key}{}", shape(&e.value.parts))
}

fn arith(expr: &Arith) -> String {
    match expr {
        Arith::Number(n) => n.to_string(),
        Arith::Var(v) => v.to_string(),
        Arith::Element { name, index } => match &index.number {
            Some(number) => format!("{name}[{}]", arith(number)),
            None => format!("{name}[{}]", shape(&index.key.parts)),
        },
        Arith::Source(pieces) => {
            let each = pieces.iter().map(|piece| match piece {
                ArithPiece::Text(w) => shape(&w.parts),
                ArithPiece::Subscript(w) => format!("[{}]", shape(&w.parts)),
            });
            format!("X({})", each.collect::<String>())
        }
        Arith::Param(p) => format!("${}", param_shape(p)),
        Arith::CommandSubst(items) => format!("$({})", items.len()),
        Arith::Expand(w) => format!("X({})", shape(&w.parts)),
        Arith::Unary(op, e) => format!("({}{})", ["+", "-", "!", "~"][*op as usize], arith(e)),
        Arith::Binary(first, rest) => rest.iter().fold(arith(first), |done, (op, operand)| {
            format!("({done} {} {})", BINARY[*op as usize], arith(operand))
        }),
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
        Arith::Ternary(arms, other) => arms.iter().rev().fold(arith(other), |no, (cond, yes)| {
            format!("({} ? {} : {no})", arith(cond), arith(yes))
        }),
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
        TestExpr::And(terms) => {
            format!("({})", terms.iter().map(t).collect::<Vec<_>>().join(" && "))
        }
        TestExpr::Or(terms) => {
            format!("({})", terms.iter().map(t).collect::<Vec<_>>().join(" || "))
        }
    }
}

fn redir(src: &str, r: &Redirection) -> String {
    let target = match r.kind {
        RedirectKind::HereDoc => shape(&r.target.parts),
        _ => r.target.span.slice(src).to_string(),
    };
    format!(
        "{}{:?}:{target}",
        r.fd.map_or(String::new(), |f| f.to_string()),
        r.kind
    )
}

fn items(src: &str, list: &[ListItem]) -> String {
    let each = |item: &ListItem| {
        let op = match item.op {
            Some(ListOp::Seq) => ";",
            Some(ListOp::And) => " &&",
            Some(ListOp::Or) => " ||",
            Some(ListOp::Background) => " &",
            None => "",
        };
        let cmds: Vec<_> = item
            .pipeline
            .commands
            .iter()
            .map(|c| command(src, c))
            .collect();
        format!(
            "{}{}{op}",
            if item.pipeline.negated { "! " } else { "" },
            cmds.join(" | ")
        )
    };
    list.iter().map(each).collect::<Vec<_>>().join(" ")
}

fn command(src: &str, c: &Command) -> String {
    match c {
        Command::Simple(s) => {
            let slice = |w: &Word| w.span.slice(src).to_string();
            let mut parts: Vec<_> = s
                .assignments
                .iter()
                .map(|a| a.span.slice(src).to_string())
                .collect();
            parts.extend(s.words.iter().map(slice));
            parts.extend(s.redirections.iter().map(|r| redir(src, r)));
            parts.join(" ")
        }
        Command::Compound(c) => compound(src, c),
        Command::Function(f) => format!("{}() {}", f.name, compound(src, &f.body)),
    }
}

fn compound(src: &str, c: &Compound) -> String {
    let i = |list: &[ListItem]| items(src, list);
    let slice = |w: &Word| w.span.slice(src).to_string();
    let opt = |a: &Option<Arith>| a.as_ref().map_or(String::new(), arith);
    let mut out = match &c.kind {
        CompoundKind::Brace(list) => format!("{{ {} }}", i(list)),
        CompoundKind::Subshell(list) => format!("({})", i(list)),
        CompoundKind::If {
            branches,
            otherwise,
        } => {
            let each = |(n, b): (usize, &shell_syntax::ast::CondBranch)| {
                format!(
                    "{} {} then {}",
                    if n == 0 { "if" } else { " elif" },
                    i(&b.cond),
                    i(&b.body)
                )
            };
            let chain: String = branches.iter().enumerate().map(each).collect();
            format!(
                "{chain}{} fi",
                otherwise
                    .as_ref()
                    .map_or(String::new(), |e| format!(" else {}", i(e)))
            )
        }
        CompoundKind::Loop { until, cond, body } => {
            let kw = if *until { "until" } else { "while" };
            format!("{kw} {} do {} done", i(cond), i(body))
        }
        CompoundKind::For { var, words, body } => {
            let list: String = words
                .iter()
                .flatten()
                .map(|w| format!(" {}", slice(w)))
                .collect();
            let kw = if words.is_some() { " in" } else { "" };
            format!("for {var}{kw}{list}; do {} done", i(body))
        }
        CompoundKind::Select { .. } | CompoundKind::Coproc { .. } => c.span.slice(src).to_string(),
        CompoundKind::ArithFor {
            init,
            cond,
            step,
            body,
            ..
        } => format!(
            "for (({};{};{})); do {} done",
            opt(init),
            opt(cond),
            opt(step),
            i(body)
        ),
        CompoundKind::Case { word, arms } => {
            let arm = |a: &shell_syntax::ast::CaseArm| {
                let pats: Vec<_> = a.patterns.iter().map(slice).collect();
                let end = [";;", ";&", ";;&"][a.end as usize];
                format!(" {}) {}{end}", pats.join("|"), i(&a.body))
            };
            format!(
                "case {} in{} esac",
                slice(word),
                arms.iter().map(arm).collect::<String>()
            )
        }
        CompoundKind::Arith(e) => format!("(( {} ))", arith(e)),
        CompoundKind::Test(t) => format!("[[ {} ]]", test_shape(t)),
    };
    for r in &c.redirections {
        out += &format!(" {}", redir(src, r));
    }
    out
}

fn sx(src: &str) -> String {
    items(src, &prog(src).items)
        .trim_end_matches(';')
        .to_string()
}

fn first_simple(src: &str) -> SimpleCommand {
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

fn cases(rows: &[&str], f: impl Fn(&str) -> String) {
    let bad: Vec<_> = rows
        .iter()
        .filter_map(|row| row.split_once(" => "))
        .filter(|(src, want)| f(src) != *want)
        .map(|(src, want)| format!("{src:?}: want {want:?}, got {:?}", f(src)))
        .collect();
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

fn codes(rows: &[&str]) {
    cases(rows, err_code);
}

#[test]
fn word_parts_table() {
    cases(
        &[
            "plain a$x $ => L(plain) L(a)P(x|get) L($)",
            "'a b' '' \"\" \"a $x b\" => S(a b) S() D[] D[L(a )P(x|get)L( b)]",
            "a'b'\"c\"d a\\ b \\$ a\\\nb => L(a)S(b)D[L(c)]L(d) L(a)E( )L(b) E($) L(ab)",
            "\"\\$\\\"\\\\\\`\" \"\\q\" \"a\\\nb\" => D[E($)E(\")E(\\)E(`)] D[L(\\q)] D[L(ab)]",
            "$'a\\nb' $'\\t\\\\\\'\\\"' => S(a\nb) S(\t\\'\")",
            "$'\\x41\\u00e9\\0101\\101' $'\\xe2\\x82\\xac' => S(Aé\u{8}1A) S(€)",
            "$'\\e\\a\\b\\f\\r\\v' => S(\u{1b}\u{7}\u{8}\u{c}\r\u{b})",
            "$x ${x} $1 ${10} $0 => P(x|get) P(x|get) P(1|get) P(10|get) P(ShellName|get)",
            "$@ $* $# $? $- $$ $! => P(All|get) P(Joined|get) P(Count|get) P(Status|get) P(Flags|get) P(ShellPid|get) P(LastBackground|get)",
            "${#x} ${#} ${!x} ${!a[@]} ${!a[*]} => P(x|len) P(Count|get) P(!x|get) P(a[@]|keys) P(a[*]|keys)",
            "${a[@]} ${a[*]} ${a[i]} ${a[$i]} ${#a[@]} => P(a[@]|get) P(a[*]|get) P(a[L(i)]|get) P(a[P(i|get)]|get) P(a[@]|len)",
            "${x:-w} ${x-w} ${x:=w} ${x=w} => P(x|Use:true:L(w)) P(x|Use:false:L(w)) P(x|Assign:true:L(w)) P(x|Assign:false:L(w))",
            "${x:?w} ${x?w} ${x:+w} ${x+w} => P(x|Error:true:L(w)) P(x|Error:false:L(w)) P(x|Alternative:true:L(w)) P(x|Alternative:false:L(w))",
            "${x:-} ${x:-a b $y} ${x:-${y:-z}} \"${x:-'a'}\" => P(x|Use:true:) P(x|Use:true:L(a b )P(y|get)) P(x|Use:true:P(y|Use:true:L(z))) D[P(x|Use:true:L('a'))]",
            "${x#p} ${x##*/} ${x%p} ${x%%.*} => P(x|trimp:false:L(p)) P(x|trimp:true:L(*/)) P(x|trims:false:L(p)) P(x|trims:true:L(.*))",
            "${x/p/r} ${x//p/r} ${x/#p/r} ${x/%p/r} ${x/p} ${x//\\//_} => P(x|replace:First:L(p):L(r)) P(x|replace:All:L(p):L(r)) P(x|replace:Prefix:L(p):L(r)) P(x|replace:Suffix:L(p):L(r)) P(x|replace:First:L(p):) P(x|replace:All:E(/):L(_))",
            "${x:1} ${x:1:2} ${x: -1} ${x:$a+1:b*2} => P(x|slice:1:-) P(x|slice:1:2) P(x|slice:(-1):-) P(x|slice:X(P(a|get)L(+1)):(b * 2))",
            "${x^} ${x^^} ${x,} ${x,,} ${x@Q} => P(x|case:true:false:) P(x|case:true:true:) P(x|case:false:false:) P(x|case:false:true:) P(x|quote)",
            "${!pre*} ${!pre@} => P(pre|prefixed:true) P(pre|prefixed:false)",
            "${!x:-d} ${!1-} ${!x#p} ${!a[i]:+w} ${!x:1} => P(!x|Use:true:L(d)) P(!1|Use:false:) P(!x|trimp:false:L(p)) P(!a[L(i)]|Alternative:true:L(w)) P(!x|slice:1:-)",
            "${x^[a-z]} ${x,,$p} => P(x|case:true:false:L([a-z])) P(x|case:false:true:P(p|get))",
            "~ ~/x ~root ~root/x a~ \\~ '~' x=~/b:~u/c => T() T()L(/x) T(root) T(root)L(/x) L(a~) E(~) S(~) L(x=)T()L(/b:)T(u)L(/c)",
            "$(echo a) `echo a` \"`echo \\`echo a\\``\" $(a; b) $(a | b) $() $( (a) ) $((a); b) => C1 C1 D[C1] C2 C1 C0 C1 C2",
            "$((1+2)) $(( 1 + 2 )) $(( )) $((1+$((2*3)))) \"$((1))\" => A<(1 + 2)> A<(1 + 2)> A<0> A<X(L(1+)A<(2 * 3)>)> D[A<1>]",
            "$((1000 + `cat x`)) $(( `wc -w` + 0 )) => A<X(L(1000 + )C1)> A<X(L( )C1L( + 0 ))>",
            "<(ls) >(cat) x<(ls) => <(1 >(1 L(x)<(1",
        ],
        |src| args(&format!("echo {src}"))[1..].join(" "),
    );
}

#[test]
fn arithmetic_table() {
    cases(
        &[
            "1+2*3; (1+2)*3; 1-2-3; a%b/c => (1 + (2 * 3)) ((1 + 2) * 3) ((1 - 2) - 3) ((a % b) / c)",
            "2**3**2; -2**2; 2**-1; !a; ~a; - -1; ++1; --2 => (2 ** (3 ** 2)) ((-2) ** 2) (2 ** (-1)) (!a) (~a) (-(-1)) (+(+1)) (-(-2))",
            "a<b; a<=b; a>=b; a==b; a!=b; a<<2; a>>2 => (a < b) (a <= b) (a >= b) (a == b) (a != b) (a << 2) (a >> 2)",
            "a&b|c^d; a&&b||c; 1,2; a=1,b=2 => ((a & b) | (c ^ d)) ((a && b) || c) (1 , 2) ((a = 1) , (b = 2))",
            "a=1; a+=1; a-=1; a*=1; a/=1; a%=1 => (a = 1) (a += 1) (a -= 1) (a *= 1) (a /= 1) (a %= 1)",
            "a<<=1; a>>=1; a&=1; a^=1; a|=1; a=b=3 => (a <<= 1) (a >>= 1) (a &= 1) (a ^= 1) (a |= 1) (a = (b = 3))",
            "a++; a--; ++a; --a; a+++b; x[1+1]=2; x[i]++ => (a++) (a--) (++a) (--a) ((a++) + b) (x[(1 + 1)] = 2) (x[i]++)",
            "a?b:c; a?b:c?d:e; a=b?1:2 => (a ? b : c) (a ? b : (c ? d : e)) (a = (b ? 1 : 2))",
            "0x1F; 0Xff; 017; 2#101; 64#zZ; 16#ff; 36#Z; 0; 0x; 0X => 31 255 15 5 2301 255 35 0 0 0",
            "9223372036854775807+1; $x+${y}; $(echo 3)+1; $((1+2))*3 => (9223372036854775807 + 1) X(P(x|get)L(+)P(y|get)) X(C1L(+1)) X(A<(1 + 2)>L(*3))",
            "`date`+1; 1+`date`; `wc -w` => X(C1L(+1)) X(L(1+)C1) X(C1)",
            "$1+$#; \"${#a[@]}\" == 0 => X(P(1|get)L(+)P(Count|get)) X(P(a[@]|len)L( == 0))",
            "10#$n; 0x${h}; v_$x = 1; ${a}${b} + 1 => X(L(10#)P(n|get)) X(L(0x)P(h|get)) X(L(v_)P(x|get)L( = 1)) X(P(a|get)P(b|get)L( + 1))",
        ],
        |src| {
            let each: Vec<_> = src
                .split("; ")
                .map(|e| arith(&source_arith(e).unwrap()))
                .collect();
            each.join(" ")
        },
    );
    for src in ["09", "2#", "65#1", "1#0", "1e3"] {
        assert!(
            matches!(source_arith(src), Some(Arith::Source(_))),
            "{src:?}"
        );
        assert!(parse_expanded_arith(src).is_err());
    }
    for src in [
        "1 +", "1 2", "a b", "09 +", "a[", "a[]", "1=2", "09=2", "a ? b", "@",
    ] {
        assert_eq!(err_code(&format!("(( {src} ))")), "E_ARITH", "{src:?}");
        assert!(parse_expanded_arith(src).is_err());
    }
    for data in [
        "$x",
        "$(id)",
        "`id`",
        "1+$x",
        "$((1))",
        "${x}",
        "x$y",
        "1$y",
        "\"$x\"",
        "a ? $x : 1",
    ] {
        assert!(
            parse_expanded_arith(data).is_err(),
            "{data} came out of an expansion"
        );
    }
    assert!(parse_expanded_arith("a[$i] + a[`id`]").is_ok());
    codes(&[
        "echo ${x:1+ => E_UNCLOSED_ARITH",
        "echo $(( 1 + => E_UNEXPECTED_EOF",
    ]);
}

#[test]
fn compound_commands_and_lists() {
    for src in [
        "if a; then b; elif c; then d; e; else f; fi",
        "while a; do b; done",
        "for x in a \"b c\" $d; do echo; done",
        "for x; do :; done",
        "for x in; do :; done",
        "case $x in a|b) echo 1;; c) echo 2;& *.txt|\"q\") echo 3;;& d) echo 4;; esac",
        "case x in a) ;; esac",
        "{ a; b; }",
        "(a; b)",
        "((a); (b))",
        "a && b || c; d & e",
        "! a | b",
    ] {
        assert_eq!(sx(src), src);
    }
    cases(
        &[
            "if a\nthen\n b\nfi => if a; then b; fi",
            "for x in a b\ndo :\ndone => for x in a b; do :; done",
            "for ((i=0; i<3; i++)); do echo $i; done => for (((i = 0);(i < 3);(i++))); do echo $i; done",
            "case $x in\n (a|b) echo 1;;\n d) echo 4\nesac => case $x in a|b) echo 1;; d) echo 4;;; esac",
            "{ a\n b\n} => { a; b; }",
            "( (a) ) => ((a))",
            "(( x = 1 + 2 )); ((1)); (( )); (((1+2)*3)); (( pscnt = `wc -w` + 0 )) => (( (x = (1 + 2)) )); (( 1 )); (( 0 )); (( ((1 + 2) * 3) )); (( X(L( pscnt = )C1L( + 0 )) ))",
            "a && b || c; d & e\nf |& g | h => a && b || c; d & e; f 2DupWrite:|& | g | h",
            "a &&\n\n b; a |\n b; a # trailing\nb => a && b; a | b; a; b",
            "# only a comment\n\n  \n => ",
            "f() { echo; }; f ()\n{ echo; }; function f { echo; }; function f ( ) { echo; } => f() { echo; }; f() { echo; }; f() { echo; }; f() { echo; }",
            "f() ( echo ); f() if a; then b; fi; f() [[ a ]]; f() ((1)) => f() (echo); f() if a; then b; fi; f() [[ N(L(a)) ]]; f() (( 1 ))",
            "f() { echo; } >out 2>&1 => f() { echo; } Write:out 2DupWrite:1",
            "{ a; } > f; ( a ) 2>f; if a; then b; fi >f; ((1)) >f; [[ a ]] 2>/dev/null => { a; } Write:f; (a) 2Write:f; if a; then b; fi Write:f; (( 1 )) Write:f; [[ N(L(a)) ]] 2Write:/dev/null",
            "case x in a) :;; esac >f; for x in a; do :; done >f => case x in a) :;; esac Write:f; for x in a; do :; done Write:f",
        ],
        sx,
    );
    codes(&[
        "function 'a b' { :; } => E_FUNC_NAME",
        "function a$b { :; } => E_FUNC_NAME",
        "function if { :; } => E_FUNC_NAME",
        "f() echo => E_FUNC_BODY",
        "f(x) { :; } => E_UNEXPECTED_TOKEN",
    ]);
}

#[test]
fn keywords_only_in_command_position() {
    assert_eq!(
        args("echo if then fi done { in ]] \"if\" \\if {a,b} echo#x"),
        [
            "L(echo)",
            "L(if)",
            "L(then)",
            "L(fi)",
            "L(done)",
            "L({)",
            "L(in)",
            "L(]])",
            "D[L(if)]",
            "E(i)L(f)",
            "L({a,b})",
            "L(echo#x)"
        ]
    );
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
    cases(
        &[
            "[[ x ]] => N(L(x))",
            "[[ -f x ]] => U-f(L(x))",
            "[[ -z \"$a\" ]] => U-z(D[P(a|get)])",
            "[[ -f ]] => N(L(-f))",
            "[[ $a == b* ]] => M(P(a|get),L(b*))",
            "[[ $a != \"b*\" ]] => M!(P(a|get),D[L(b*)])",
            "[[ $a =~ ^(a|b)+[0-9]$ ]] => R(P(a|get),L(^(a|b)+[0-9]$))",
            "[[ $a =~ a\\.b ]] => R(P(a|get),L(a)E(.)L(b))",
            "[[ $a =~ (a b) ]] => R(P(a|get),L((a b)))",
            "[[ $a =~ foo\\\nbar ]] => R(P(a|get),L(foobar))",
            "[[ $a =~ \\\n \"x y\" ]] => R(P(a|get),D[L(x y)])",
            "[[ 1 -eq 2 ]] => B-eq(L(1),L(2))",
            "[[ ! -d x ]] => !U-d(L(x))",
            "[[ -n a && -z b || c ]] => ((U-n(L(a)) && U-z(L(b))) || N(L(c)))",
            "[[ a || b && c ]] => (N(L(a)) || (N(L(b)) && N(L(c))))",
            "[[ ( a || b ) && c ]] => ((N(L(a)) || N(L(b))) && N(L(c)))",
            "[[ a == b &&\n c == d ]] => (M(L(a),L(b)) && M(L(c),L(d)))",
        ],
        |src| match &prog(src).items[0].pipeline.commands[0] {
            Command::Compound(Compound {
                kind: CompoundKind::Test(e),
                ..
            }) => test_shape(e),
            other => unreachable!("{src:?}: {other:?}"),
        },
    );
}

#[test]
fn assignments() {
    cases(
        &[
            "a=1 b+=2 c[3]=x d= e=$x$(y)\"z\" cmd arg => a=L(1) b+=L(2) c[L(3)]=L(x) d= e=P(x|get)C1D[L(z)]",
            "a=(x \"y z\" $w) b+=(1) c=() d=([k]=v [$i]=2 plain) => a=(L(x) D[L(y z)] P(w|get)) b+=(L(1)) c=() d=(L(k)=L(v) P(i|get)=L(2) L(plain))",
            "a[i + 1]=x b[$i]+=y a=~/x:~u b[1]=~ => a[L(i + 1)]=L(x) b+[P(i|get)]=L(y) a=T()L(/x:)T(u) b[L(1)]=T()",
            "e=(\n  x # c\n  y\n) => e=(L(x) L(y))",
        ],
        |src| {
            first_simple(src)
                .assignments
                .iter()
                .map(assignment)
                .collect::<Vec<_>>()
                .join(" ")
        },
    );
    for (src, want) in [
        ("echo a=1 a#b", vec!["L(echo)", "L(a=1)", "L(a#b)"]),
        (
            "cmd a[1]=2 a[1] b[$i] a[ b",
            vec![
                "L(cmd)",
                "L(a[1]=2)",
                "L(a[1])",
                "L(b[)P(i|get)L(])",
                "L(a[)",
                "L(b)",
            ],
        ),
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
    codes(&["a=(1 2 => E_UNEXPECTED_EOF", "a=([k]v) => E_BAD_ASSIGN"]);
    for util in ["declare", "typeset", "local", "export", "readonly"] {
        let want = [
            format!("L({util})"),
            "L(x=)[L(1) L(k)=L(b)]".into(),
            "L(y+=)[L(2)]".into(),
            "L(z=3)".into(),
        ];
        assert_eq!(
            args(&format!("{util} x=(1 [k]=b) y+=(2) z=3")),
            want,
            "{util}"
        );
    }
    let c = first_simple(">f a=1 cmd");
    assert_eq!(
        (c.assignments.len(), c.words.len(), c.redirections.len()),
        (1, 1, 1)
    );
}

#[test]
fn redirections() {
    cases(
        &[
            "cmd <f >f >>f >|f <>f &>f &>>f >&f => cmd Read:f Write:f Append:f Clobber:f ReadWrite:f WriteBoth:f AppendBoth:f WriteBoth:f",
            "cmd >&2 >&- >&$fd <&3 <&- => cmd DupWrite:2 DupWrite:- DupWrite:$fd DupRead:3 DupRead:-",
            "cmd 2>f 2>>f 2>&1 1>&2 10>f 3<f 3<&0 3<>f 2>|f 3<<<x => cmd 2Write:f 2Append:f 2DupWrite:1 1DupWrite:2 10Write:f 3Read:f 3DupRead:0 3ReadWrite:f 2Clobber:f 3HereString:x",
            "cmd <<<word <<< \"a $b\" > \"a b\" >$out => cmd HereString:word HereString:\"a $b\" Write:\"a b\" Write:$out",
            "2>err cmd a >out <in b => cmd a b 2Write:err Write:out Read:in",
            "echo a2>f; echo 2 >f; echo where > f => echo a2 Write:f; echo 2 Write:f; echo where Write:f",
        ],
        sx,
    );
    codes(&[
        "cmd > => E_EXPECTED_REDIR_TARGET",
        "cmd > ; => E_EXPECTED_REDIR_TARGET",
        "cmd < => E_EXPECTED_REDIR_TARGET",
        "cmd 99999999999>f => E_BAD_FD",
    ]);
}

#[test]
fn here_documents() {
    cases(
        &[
            "cat <<EOF\nline $x\nsecond \\$y\nEOF\necho after => cat HereDoc:L(line )P(x|get)L(\nsecond )E($)L(y\n); echo after",
            "cat <<'EOF'\n$x `y` \\z\nEOF => cat HereDoc:S($x `y` \\z\n)",
            "cat <<E\"O\"F\n$x\nEOF => cat HereDoc:S($x\n)",
            "cat <<-EOF\n\t\tindented $x\n\tmore\n\t\tEOF\n => cat HereDoc:L(indented )P(x|get)L(\nmore\n)",
            "cat <<-'EOF'\n\ta\n\t\tb\n\tEOF => cat HereDoc:S(a\nb\n)",
            "cat <<A <<B\none\nA\ntwo\nB\n => cat HereDoc:L(one\n) HereDoc:L(two\n)",
            "cat <<EOF\nEOF\n => cat HereDoc:",
            "cat <<EOF\n\\\njoined\nEOF => cat HereDoc:L(joined\n)",
            "cat <<EOF\n$(echo a) `b` ${c:-d} $((1+1))\nEOF => cat HereDoc:C1L( )C1L( )P(c|Use:true:L(d))L( )A<(1 + 1)>L(\n)",
            "cat <<EOF\n\"q\" 'r'\nEOF => cat HereDoc:L(\"q\" 'r'\n)",
            "cat <<EOF; echo \"a\nb\"\nBODY\nEOF\n => cat HereDoc:L(BODY\n); echo \"a\nb\"",
            "if x; then cat <<EOF\nbody\nEOF\nfi\necho after => if x; then cat HereDoc:L(body\n); fi; echo after",
            "cat <<EOF | tr a b\nbody\nEOF\n => cat HereDoc:L(body\n) | tr a b",
            "x=$(cat <<EOF\nbody\nEOF\n)\necho y => x=$(cat <<EOF\nbody\nEOF\n); echo y",
        ],
        sx,
    );
    codes(&[
        "cat <<EOF\nbody\n => E_UNTERMINATED_HEREDOC",
        "cat <<-EOF\nx\n  EOF\n => E_UNTERMINATED_HEREDOC",
        "cat << => E_EXPECTED_REDIR_TARGET",
    ]);
}

#[test]
fn where_glue_and_words_that_look_like_other_constructs() {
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
    assert_eq!(first_simple("where >f").redirections.len(), 1);
    assert_eq!(
        args("echo @(a b|c;d)e x!(\"a)\"|$v(f)) !(a)"),
        [
            "L(echo)",
            "L(@(a b|c;d)e)",
            "L(x!()D[L(a))]L(|)P(v|get)L((f)))",
            "L(!(a))"
        ]
    );
    for src in ["echo @(a|b", "a=(+(b)", "case x in !(a"] {
        assert!(needs_more_input(src), "{src:?}");
    }
    for src in ["echo a(b)", "echo \\@(a)", "echo $x(a)"] {
        assert_eq!(err_code(src), "E_UNEXPECTED_TOKEN", "{src:?}");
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
        "select name",
        "select a b c",
        "while a | select x; do :; done",
        "select x in a b; do echo; done",
        "select x; do echo; done",
        "coproc cat",
        "coproc NAME { cat; }",
        "coproc NAME (cat)",
        "coproc while :; do :; done 2>&1",
        "a | select x y",
    ] {
        assert!(parse(src).is_ok(), "{src:?}");
    }
}

#[test]
fn bare_bang_negates_an_empty_pipeline() {
    let negations = |src: &str| {
        prog(src)
            .items
            .iter()
            .map(|item| (item.pipeline.commands.len(), item.pipeline.negated))
            .collect::<Vec<_>>()
    };
    assert_eq!(negations("!"), [(0, true)]);
    assert_eq!(negations("! !; !\n! a"), [(0, false), (0, true), (1, true)]);
    assert_eq!(negations("(!)"), [(1, false)]);
    assert_eq!(negations("!&"), [(0, true)]);
}

#[test]
fn syntax_error_codes_and_spans() {
    codes(&[
        "echo 'abc => E_UNCLOSED_SINGLE_QUOTE",
        "echo \"abc => E_UNCLOSED_DOUBLE_QUOTE",
        "echo ${x:-a => E_UNCLOSED_BRACE",
        "echo `abc => E_UNCLOSED_BACKTICK",
        "(( 1+2 => E_UNEXPECTED_EOF",
        "if a; then b => E_UNEXPECTED_EOF",
        "if a; then fi => E_EXPECTED_COMMAND",
        "for 1x in a; do :; done => E_BAD_FOR_VAR",
        "case x in a) b;; => E_UNEXPECTED_EOF",
        "case x a) b;; esac => E_UNEXPECTED_TOKEN",
        "a |\n => E_EXPECTED_PIPE_CMD",
        "a &&  => E_EXPECTED_COMMAND",
        "! | a => E_UNEXPECTED_TOKEN",
        "! && a => E_UNEXPECTED_TOKEN",
        "[[ a == b => E_UNEXPECTED_EOF",
        "[[ a == ]] => E_TEST_SYNTAX",
    ]);
    let src = "echo hi\nif a; then b";
    let e = parse(src).unwrap_err();
    assert_eq!(&src[e.span.start..e.span.end], "if");
    assert!(e.hint.as_deref().is_some_and(|h| h.contains("fi")));
    let deep =
        |prefix: &str, unit: &str, tail: &str| format!("{prefix}{}{tail}", unit.repeat(20_000));
    for src in [
        format!("echo {}a{}", "$(".repeat(5000), ")".repeat(5000)),
        deep("", "(", ""),
        deep("echo ", "${a:-", ""),
        deep("(( ", "(", "1 ))"),
        deep("(( ", "2**", "1 ))"),
        deep("(( ", "a=", " ))"),
    ] {
        assert_eq!(err_code(&src), "E_NESTING");
    }
    assert!(parse(&format!("echo {}x{}", "$(".repeat(25), ")".repeat(25))).is_ok());
}

#[test]
fn line_continuation_and_tokenizer() {
    for src in [
        "echo a \\",
        "echo 'abc",
        "echo \"abc",
        "if true; then",
        "for x in a b; do",
        "case x in",
        "{ echo",
        "( echo",
        "echo a |",
        "echo a &&",
        "cat <<EOF",
        "cat <<EOF\nbody",
        "echo $(",
        "echo `",
        "echo ${x",
        "f() {",
        "[[ a ==",
        "[[ a =~",
        "cat >",
        "cat <<",
        "a=(1 2",
        "if a; then b; elif",
        "echo $((1 +",
        "echo \"a $(echo",
    ] {
        assert!(needs_more_input(src), "{src:?} should continue");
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
        assert!(!needs_more_input(src), "{src:?} should not continue");
    }
    assert_eq!(tokenize("a | b && c || d ; e & f\n").unwrap().len(), 13);
    assert_eq!(tokenize("cat <<EOF\nbody $x\nEOF\necho").unwrap().len(), 6);
    assert!(tokenize("echo 'x").is_err());
}

#[test]
fn lexer_marks_redirect_targets() {
    let src = "cat >out 2>&1 <<EOF x\nbody\nEOF\nls";
    let targets: Vec<_> = tokenize(src)
        .unwrap()
        .iter()
        .filter(|t| t.redirect_target)
        .map(|t| t.span.slice(src))
        .collect();
    assert_eq!(targets, ["out", "1", "EOF"]);
}

#[test]
fn alias_expansion() {
    let aliases = |name: &str| match name {
        "ll" => Some("ls -l".to_string()),
        "g" => Some("git ".to_string()),
        "loop" => Some("loop".to_string()),
        "both" => Some("a; b".to_string()),
        _ => None,
    };
    cases(
        &[
            "ll => ls -l",
            "echo ll => echo ll",
            "a | ll => a | ls -l",
            "a && ll; ll => a && ls -l; ls -l",
            "g ll => git  ls -l",
            "loop => loop",
            "both => a; b",
            "v=1 ll => v=1 ls -l",
            ">f ll => >f ls -l",
            "if ll; then ll; fi => if ls -l; then ls -l; fi",
            "for ll in ll; do ll; done => for ll in ll; do ls -l; done",
            "case ll in ll) ll;; esac; ll => case ll in ll) ls -l;; esac; ls -l",
            "cat <<EOF\nll\nEOF\nll => cat <<EOF\nll\nEOF\nls -l",
        ],
        |src| expand_aliases(src, aliases).unwrap().into_owned(),
    );
    assert!(matches!(
        expand_aliases("echo a", aliases).unwrap(),
        std::borrow::Cow::Borrowed(_)
    ));
}
