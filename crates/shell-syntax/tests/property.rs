use std::time::Instant;

use shell_syntax::ast::{
    Arith, ArrayElement, Command, Compound, CompoundKind, ListItem, Param, ParamExpansion, ParamOp,
    Pipeline, Redirection, SimpleCommand, Subscript, TestExpr, Word, WordPart,
};
use shell_syntax::{Program, Span, expand_aliases, line_continues, parse, tokenize};

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

struct Spans<'a> {
    src: &'a str,
    bad: Vec<String>,
}

impl Spans<'_> {
    fn span(&mut self, span: Span, what: &str) {
        let ok = span.start <= span.end
            && span.end <= self.src.len()
            && self.src.is_char_boundary(span.start)
            && self.src.is_char_boundary(span.end);
        if !ok {
            self.bad.push(format!("{what}: {span:?}"));
        }
    }

    fn items(&mut self, items: &[ListItem]) {
        for item in items {
            self.span(item.span, "item");
            self.pipeline(&item.pipeline);
        }
    }

    fn pipeline(&mut self, p: &Pipeline) {
        self.span(p.span, "pipeline");
        for c in &p.commands {
            match c {
                Command::Simple(s) => self.simple(s),
                Command::Compound(c) => self.compound(c),
                Command::Function(f) => {
                    self.span(f.span, "function");
                    self.compound(&f.body);
                }
                _ => {}
            }
        }
    }

    fn simple(&mut self, s: &SimpleCommand) {
        self.span(s.span, "simple");
        for a in &s.assignments {
            self.span(a.span, "assignment");
            if let Some(i) = &a.index {
                self.word(i);
            }
            match &a.value {
                shell_syntax::ast::AssignValue::Scalar(w) => self.word(w),
                shell_syntax::ast::AssignValue::Array(els) => self.elements(els),
            }
        }
        for w in &s.words {
            self.word(w);
        }
        self.redirs(&s.redirections);
    }

    fn redirs(&mut self, rs: &[Redirection]) {
        for r in rs {
            self.span(r.span, "redirection");
            self.word(&r.target);
        }
    }

    fn elements(&mut self, els: &[ArrayElement]) {
        for e in els {
            if let Some(k) = &e.key {
                self.word(k);
            }
            self.word(&e.value);
        }
    }

    fn compound(&mut self, c: &Compound) {
        self.span(c.span, "compound");
        self.redirs(&c.redirections);
        match &c.kind {
            CompoundKind::Brace(i) | CompoundKind::Subshell(i) => self.items(i),
            CompoundKind::If {
                branches,
                otherwise,
            } => {
                for b in branches {
                    self.items(&b.cond);
                    self.items(&b.body);
                }
                if let Some(o) = otherwise {
                    self.items(o);
                }
            }
            CompoundKind::Loop { cond, body, .. } => {
                self.items(cond);
                self.items(body);
            }
            CompoundKind::For { words, body, .. } => {
                for w in words.iter().flatten() {
                    self.word(w);
                }
                self.items(body);
            }
            CompoundKind::ArithFor {
                init,
                cond,
                step,
                body,
            } => {
                for a in [init, cond, step].into_iter().flatten() {
                    self.arith(a);
                }
                self.items(body);
            }
            CompoundKind::Case { word, arms } => {
                self.word(word);
                for arm in arms {
                    for p in &arm.patterns {
                        self.word(p);
                    }
                    self.items(&arm.body);
                }
            }
            CompoundKind::Arith(a) => self.arith(a),
            CompoundKind::Test(t) => self.test(t),
        }
    }

    fn test(&mut self, t: &TestExpr) {
        match t {
            TestExpr::Unary(_, w) | TestExpr::NonEmpty(w) => self.word(w),
            TestExpr::Binary(_, a, b)
            | TestExpr::Regex {
                subject: a,
                pattern: b,
            } => {
                self.word(a);
                self.word(b);
            }
            TestExpr::Match {
                subject, pattern, ..
            } => {
                self.word(subject);
                self.word(pattern);
            }
            TestExpr::Not(e) => self.test(e),
            TestExpr::And(a, b) | TestExpr::Or(a, b) => {
                self.test(a);
                self.test(b);
            }
        }
    }

    fn arith(&mut self, a: &Arith) {
        match a {
            Arith::Number(_) | Arith::Var(_) => {}
            Arith::Element { index, .. } => self.arith(index),
            Arith::Param(p) => self.param(p),
            Arith::CommandSubst(items) => self.items(items),
            Arith::Expand(w) => self.word(w),
            Arith::Unary(_, e) => self.arith(e),
            Arith::Binary(_, a, b) => {
                self.arith(a);
                self.arith(b);
            }
            Arith::Assign { target, value, .. } => {
                self.arith(target);
                self.arith(value);
            }
            Arith::Step { target, .. } => self.arith(target),
            Arith::Ternary(a, b, c) => {
                self.arith(a);
                self.arith(b);
                self.arith(c);
            }
        }
    }

    fn param(&mut self, p: &ParamExpansion) {
        self.span(p.span, "param");
        if let Param::Element {
            index: Subscript::Key(w),
            ..
        } = &p.param
        {
            self.word(w);
        }
        match &p.op {
            ParamOp::Default { word, .. } => self.word(word),
            ParamOp::TrimPrefix { pattern, .. } | ParamOp::TrimSuffix { pattern, .. } => {
                self.word(pattern)
            }
            ParamOp::Replace {
                pattern,
                replacement,
                ..
            } => {
                self.word(pattern);
                self.word(replacement);
            }
            ParamOp::Slice { offset, length } => {
                self.arith(offset);
                if let Some(l) = length {
                    self.arith(l);
                }
            }
            _ => {}
        }
    }

    fn word(&mut self, w: &Word) {
        self.span(w.span, "word");
        self.parts(&w.parts);
    }

    fn parts(&mut self, parts: &[WordPart]) {
        for part in parts {
            match part {
                WordPart::Literal { span, .. }
                | WordPart::Escaped { span, .. }
                | WordPart::SingleQuoted { span, .. }
                | WordPart::Tilde { span, .. } => self.span(*span, "part"),
                WordPart::DoubleQuoted { parts, span } => {
                    self.span(*span, "dq");
                    self.parts(parts);
                }
                WordPart::Param(p) => self.param(p),
                WordPart::CommandSubst { body, span }
                | WordPart::ProcessSubst { body, span, .. } => {
                    self.span(*span, "subst");
                    self.items(body);
                }
                WordPart::Arith { expr, span } => {
                    self.span(*span, "arith");
                    self.arith(expr);
                }
                WordPart::Array { elements, span } => {
                    self.span(*span, "array");
                    self.elements(elements);
                }
            }
        }
    }
}

fn check_program(src: &str, program: &Program) {
    let mut spans = Spans {
        src,
        bad: Vec::new(),
    };
    spans.span(program.span, "program");
    spans.items(&program.items);
    assert!(spans.bad.is_empty(), "{src:?}: {:?}", spans.bad);
    assert_eq!(program.source, src);
}

fn check_input(src: &str) {
    let first = parse(src);
    let second = parse(src);
    assert_eq!(first, second, "parse is not deterministic for {src:?}");
    match &first {
        Ok(program) => check_program(src, program),
        Err(e) => {
            let mut spans = Spans {
                src,
                bad: Vec::new(),
            };
            spans.span(e.span, "error");
            assert!(spans.bad.is_empty(), "{src:?}: {:?}", spans.bad);
            assert!(e.code.starts_with("E_"), "{src:?}: {e:?}");
            assert!(!e.message.is_empty(), "{src:?}: {e:?}");
        }
    }
    if let Ok(tokens) = tokenize(src) {
        for t in tokens {
            let mut spans = Spans {
                src,
                bad: Vec::new(),
            };
            spans.span(t.span, "token");
            assert!(spans.bad.is_empty(), "{src:?}: {:?}", spans.bad);
        }
    }
    let _ = line_continues(src);
    let _ = expand_aliases(src, |name| {
        (name.len() == 1).then(|| "echo a; ".to_string())
    });
}

const ALPHABET: &[&str] = &[
    "a", "b", "x", "1", "0", " ", " ", "\t", "\n", "\r", "$", "{", "}", "(", ")", "[", "]", "'",
    "\"", "`", "\\", ";", "&", "|", "<", ">", "=", "+", "-", "*", "?", "!", "#", "~", "/", ":",
    ",", "^", "%", "@", "é", "日", "😀", "\u{0}", "\u{7f}", "\u{1b}",
];

const FRAGMENTS: &[&str] = &[
    "if",
    "then",
    "elif",
    "else",
    "fi",
    "while",
    "until",
    "do",
    "done",
    "for",
    "in",
    "case",
    "esac",
    "function",
    "select",
    "coproc",
    "{",
    "}",
    "[[",
    "]]",
    "((",
    "))",
    "(",
    ")",
    "$(",
    "$((",
    "${",
    "${#",
    "${!",
    "${a[@]}",
    "${x:-",
    "${x//a/b}",
    "${x:1:2}",
    "$'",
    "$\"",
    "`",
    "<(",
    ">(",
    "<<",
    "<<-",
    "<<<",
    "EOF",
    "'EOF'",
    "\n",
    ";",
    ";;",
    ";&",
    ";;&",
    "&&",
    "||",
    "|",
    "|&",
    "&",
    ">",
    ">>",
    "<",
    "2>&1",
    "&>",
    ">|",
    "a=",
    "a+=",
    "a[1]=",
    "a=(",
    "x",
    "y",
    "echo",
    "\"",
    "'",
    "\\",
    "$x",
    "$1",
    "$@",
    "~",
    "~u",
    "!",
    "@py",
    "@sql",
    "where",
    "=~",
    "==",
    "-f",
    "-eq",
    "*(",
    "@(",
    "+(",
    "!(",
    "?(",
    "{fd}",
    "1",
    "2",
    "0x1f",
    "2#101",
    "++",
    "--",
    "?",
    ":",
    ",",
    "**",
    "<<=",
    "#",
    "$(( ",
    "))",
    "]",
    "[",
    "}",
    "=",
    "\t",
    " ",
    " ",
    " ",
];

fn random_string(rng: &mut Rng) -> String {
    let len = rng.below(48);
    (0..len)
        .map(|_| ALPHABET[rng.below(ALPHABET.len())])
        .collect()
}

fn random_tokens(rng: &mut Rng) -> String {
    let count = 1 + rng.below(28);
    let mut out = String::new();
    for _ in 0..count {
        out.push_str(FRAGMENTS[rng.below(FRAGMENTS.len())]);
        match rng.below(4) {
            0 => out.push(' '),
            1 => out.push('\n'),
            _ => {}
        }
    }
    out
}

#[test]
fn arbitrary_strings_never_panic_and_spans_are_valid() {
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    for _ in 0..6000 {
        check_input(&random_string(&mut rng));
    }
}

#[test]
fn random_token_sequences_never_panic_and_spans_are_valid() {
    let mut rng = Rng(0xD1B5_4A32_D192_ED03);
    for _ in 0..8000 {
        check_input(&random_tokens(&mut rng));
    }
}

const CORPUS: &[&str] = &[
    "if a; then b; elif c; then d; else e; fi",
    "for x in a b; do echo \"$x é\" >out 2>&1; done",
    "case $x in a|b) echo 1;; *) echo 2;& c) :;;& esac",
    "cat <<-EOF >f\n\t$(echo `date`) ${x:-é} $((1+2))\n\tEOF\necho after",
    "a=(1 [k]=v) b[2]+=x export c=~/d:~u",
    "f() { [[ $a =~ ^(a|b)+$ && -n \"$b\" ]] || return $((x**2)); } 2>&1",
    "(( i++ )); ((echo a); (echo b)); for ((i=0;i<3;i++)); do :; done",
    "echo $'a\\n\\x41\\u00e9' ${a[@]} ${#a[@]} ${!a[@]} ${x//a/b} ${x:1:2} <(ls) >(cat)",
    "@sql SELECT 5 AS n WHERE n > 1 | to json; where size >= 1",
    "x=\"é日😀\" `echo \\`echo $x\\`` | tr a b |& cat &",
];

#[test]
fn every_prefix_and_corrupted_script_is_handled() {
    let mut rng = Rng(0xA076_1D64_78BD_642F);
    for script in CORPUS {
        assert!(parse(script).is_ok(), "{script:?} should parse");
        for end in (0..=script.len()).filter(|&i| script.is_char_boundary(i)) {
            check_input(&script[..end]);
        }
        let chars: Vec<char> = script.chars().collect();
        for _ in 0..200 {
            let mut copy = chars.clone();
            for _ in 0..1 + rng.below(3) {
                let at = rng.below(copy.len());
                match rng.below(3) {
                    0 => {
                        copy.remove(at);
                    }
                    1 => copy.insert(
                        at,
                        ALPHABET[rng.below(ALPHABET.len())]
                            .chars()
                            .next()
                            .unwrap_or(' '),
                    ),
                    _ => {
                        let other = rng.below(copy.len());
                        copy.swap(at, other);
                    }
                }
            }
            check_input(&copy.into_iter().collect::<String>());
        }
    }
}

#[test]
fn incomplete_prefixes_of_valid_scripts_ask_for_more_input() {
    for script in [
        "if a; then b; fi",
        "while a; do b; done",
        "case x in a) b;; esac",
        "f() { echo; }",
        "echo \"a b\"",
        "cat <<EOF\nbody\nEOF",
        "echo $(a b)",
    ] {
        let mut asked = false;
        for end in 1..script.len() {
            if line_continues(&script[..end]) {
                asked = true;
            }
        }
        assert!(asked, "{script:?}");
        assert!(!line_continues(script), "{script:?}");
    }
}

fn mixed_script(lines: usize) -> String {
    const TEMPLATES: &[&str] = &[
        "echo \"hello $USER\" 'x y' \\$z >> /tmp/out 2>&1",
        "if [[ -f \"$f$i\" && $x =~ ^a(b|c)+$ ]]; then echo ${x:-def} ${#x}; elif (( i > 3 )); then ((i++)); else : ; fi",
        "for f in *.txt $(ls) `date`; do cp \"$f\" ~/backup/${f%.txt}.bak || exit $?; done",
        "while read -r line; do echo \"$line\" | tr a-z A-Z; done < <(cat file) > out",
        "case $1 in start|run) echo go;; stop) echo halt;& *) echo ?;;& esac",
        "greet() { local name=${1:-world}; echo \"hi $name\"; return $((n+1)); }",
        "arr=(a b \"c d\" [k]=v); arr+=(e); declare -A m=([x]=1); echo ${arr[@]} ${!arr[@]} ${arr[1]}",
        "cat <<EOF\nline $x ${y:-z} $(echo a)\nEOF",
        "cat <<-'EOF' | sort -u >out\n\traw $x\n\tEOF",
        "for ((i=0; i<10; i++)); do (( s += i * 2 )); done; echo $((s % 7))",
        "x=$'tab\\there' y=\"${z//a/b}\" w=${v:1:2} u=${t^^}; echo $x$y$w$u",
        "{ a; b; } > f 2>&1 && ( cd /tmp && ls ) || echo failed &",
        "@sql SELECT 5 AS n WHERE n > 1 | where n >= 2 | to json",
        "diff <(sort a) <(sort b) | head -n 5 |& tee log",
        "! grep -q x file && echo missing; [[ a < b ]] && echo lt",
    ];
    let mut out = String::new();
    let mut line = 0;
    while line < lines {
        let template = TEMPLATES[line % TEMPLATES.len()];
        out.push_str(template);
        out.push('\n');
        line += template.matches('\n').count() + 1;
    }
    out
}

#[test]
fn twenty_thousand_line_script_parses_fast() {
    let script = mixed_script(20_000);
    let lines = script.lines().count();
    let start = Instant::now();
    let program = parse(&script).unwrap_or_else(|e| panic!("{e:?}"));
    let elapsed = start.elapsed();
    println!(
        "parsed {lines} lines / {} bytes into {} items in {elapsed:?} (debug_assertions={})",
        script.len(),
        program.items.len(),
        cfg!(debug_assertions)
    );
    assert!(program.items.len() >= 20_000);
    assert!(elapsed.as_secs() < 5, "parsing took {elapsed:?}");
    let double = mixed_script(40_000);
    let start = Instant::now();
    let _ = parse(&double).unwrap_or_else(|e| panic!("{e:?}"));
    let doubled = start.elapsed();
    println!("doubling the input took {doubled:?}");
    assert!(doubled < elapsed * 6 + std::time::Duration::from_millis(50));
}

#[test]
fn adversarial_inputs_stay_linear_enough() {
    let inputs: Vec<String> = vec![
        "((".repeat(50_000),
        "$((".repeat(50_000),
        "(( ( ".repeat(20_000),
        "a[ ".repeat(50_000),
        "a[$(".repeat(20_000),
        "echo ".to_string() + &"${x:-".repeat(50_000),
        "<<EOF ".repeat(20_000),
        "'".repeat(100_000),
        "\"$(".repeat(20_000),
        "a=( ".repeat(20_000),
        "x ".repeat(200_000),
        "$(( 1 + ".repeat(20_000),
        "echo ${a[".repeat(20_000),
        "if ".repeat(30_000),
        "case x in ".repeat(30_000),
        "[[ ".repeat(30_000),
        "\\".repeat(100_000),
    ];
    for input in inputs {
        let start = Instant::now();
        let _ = parse(&input);
        let _ = tokenize(&input);
        let _ = line_continues(&input);
        assert!(
            start.elapsed().as_secs() < 5,
            "{:?}... took {:?}",
            &input[..input.len().min(20)],
            start.elapsed()
        );
    }
}
