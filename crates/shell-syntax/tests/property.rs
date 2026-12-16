use std::time::Instant;

use shell_syntax::{expand_aliases, line_continues, parse, tokenize};

struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }
}

fn check_spans(src: &str, debug: &str) {
    for chunk in debug.split("Span { start: ").skip(1) {
        let numbers: Vec<usize> = chunk
            .split(|c: char| !c.is_ascii_digit())
            .filter_map(|n| n.parse().ok())
            .take(2)
            .collect();
        let [start, end] = numbers[..] else {
            unreachable!("{chunk}")
        };
        assert!(
            start <= end && end <= src.len(),
            "{src:?}: span {start}..{end}"
        );
        assert!(
            src.is_char_boundary(start) && src.is_char_boundary(end),
            "{src:?}"
        );
    }
}

fn check_input(src: &str) {
    let first = parse(src);
    assert_eq!(first, parse(src), "parse is not deterministic for {src:?}");
    check_spans(src, &format!("{first:?}"));
    match &first {
        Ok(program) => assert_eq!(program.source, src),
        Err(e) => assert!(e.code.starts_with("E_") && !e.message.is_empty(), "{e:?}"),
    }
    check_spans(src, &format!("{:?}", tokenize(src)));
    let _ = line_continues(src);
    let _ = expand_aliases(src, |name| {
        (name.len() == 1).then(|| "echo a; ".to_string())
    });
}

const ALPHABET: &str = "abx10  \t\n\r${}()[]'\"`\\;&|<>=+-*?!#~/:,^%@é日😀\u{0}\u{7f}\u{1b}";

const FRAGMENTS: &str = "if then elif else fi while until do done for in case esac function select \
    coproc { } [[ ]] (( )) ( ) $( $(( ${ ${# ${! ${a[@]} ${x:- ${x//a/b} ${x:1:2} $' $\" ` <( >( << <<- \
    <<< EOF 'EOF' ; ;; ;& ;;& && || | |& & > >> < 2>&1 &> >| a= a+= a[1]= a=( x y echo \" ' \\ $x $1 \
    $@ ~ ~u ! where =~ == -f -eq *( @( +( !( ?( {fd} 1 2 0x1f 2#101 ++ -- ? : , ** <<= # ))  ] [ } =";

fn random_tokens(rng: &mut Rng) -> String {
    let fragments: Vec<&str> = FRAGMENTS.split_whitespace().collect();
    let mut out = String::new();
    for _ in 0..1 + rng.below(28) {
        out.push_str(fragments[rng.below(fragments.len())]);
        out.push_str(["", "", " ", "\n"][rng.below(4)]);
    }
    out
}

#[test]
fn random_inputs_never_panic_and_spans_are_valid() {
    let alphabet: Vec<char> = ALPHABET.chars().collect();
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    for _ in 0..6000 {
        let len = rng.below(48);
        let s: String = (0..len)
            .map(|_| alphabet[rng.below(alphabet.len())])
            .collect();
        check_input(&s);
    }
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
    "where size >= 1 | to json",
    "x=\"é日😀\" `echo \\`echo $x\\`` | tr a b |& cat &",
];

#[test]
fn every_prefix_and_corrupted_script_is_handled() {
    let alphabet: Vec<char> = ALPHABET.chars().collect();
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
                let (at, other) = (rng.below(copy.len()), rng.below(copy.len()));
                match rng.below(3) {
                    0 => drop(copy.remove(at)),
                    1 => copy.insert(at, alphabet[rng.below(alphabet.len())]),
                    _ => copy.swap(at, other),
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
        assert!(
            (1..script.len()).any(|end| line_continues(&script[..end])),
            "{script:?}"
        );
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
        "ls | where size >= 2 | to json",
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
    let start = Instant::now();
    let program = parse(&script).unwrap_or_else(|e| panic!("{e:?}"));
    let elapsed = start.elapsed();
    println!(
        "parsed {} bytes into {} items in {elapsed:?} (debug_assertions={})",
        script.len(),
        program.items.len(),
        cfg!(debug_assertions)
    );
    assert!(program.items.len() >= 20_000);
    assert!(elapsed.as_secs() < 5, "parsing took {elapsed:?}");
    let start = Instant::now();
    let _ = parse(&mixed_script(40_000)).unwrap_or_else(|e| panic!("{e:?}"));
    assert!(start.elapsed() < elapsed * 6 + std::time::Duration::from_millis(50));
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
            &input[..20.min(input.len())],
            start.elapsed()
        );
    }
}
