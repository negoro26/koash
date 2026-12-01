use std::fs::{self, Metadata};
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::path::Path;

use grep_matcher::Matcher;
use grep_regex::RegexMatcher;
use nix::unistd::{AccessFlags, access, isatty};
use shell_kernel::arith::eval_arith;
use shell_kernel::{Session, expand_word_with};
use shell_syntax::{BracketToken, Word, WordPart};
use shell_value::{StructuredDiagnostic, Value};

use super::common::resolve_path;
use crate::builtin::{Builtin, InputMode, Placement, Signature, TxPolicy};

pub(super) struct TestCmd;
pub(super) struct BracketCmd;

static TEST_SIGNATURE: Signature = Signature {
    name: "test",
    aliases: &[],
    description: "Evaluate conditional expression",
    flags: &[],
    columns: &[],
    input: InputMode::None,
    placement: Placement::Any,
    tx: TxPolicy::Skip,
    strict_options: false,
};

static BRACKET_SIGNATURE: Signature = Signature {
    name: "[",
    aliases: &[],
    description: "Evaluate conditional expression",
    flags: &[],
    columns: &[],
    input: InputMode::None,
    placement: Placement::Any,
    tx: TxPolicy::Skip,
    strict_options: false,
};

impl Builtin for TestCmd {
    fn signature(&self) -> &'static Signature {
        &TEST_SIGNATURE
    }

    fn run(
        &self,
        session: &mut Session,
        args: &[String],
        _input: Value,
    ) -> Result<Value, StructuredDiagnostic> {
        run_test_result(eval_test_args(session, args)?)
    }
}

impl Builtin for BracketCmd {
    fn signature(&self) -> &'static Signature {
        &BRACKET_SIGNATURE
    }

    fn run(
        &self,
        session: &mut Session,
        args: &[String],
        _input: Value,
    ) -> Result<Value, StructuredDiagnostic> {
        let Some((last, rest)) = args.split_last() else {
            return Err(test_syntax_err("[: missing `]`"));
        };
        if last != "]" {
            return Err(test_syntax_err("[: missing `]`"));
        }
        run_test_result(eval_test_args(session, rest)?)
    }
}

fn run_test_result(ok: bool) -> Result<Value, StructuredDiagnostic> {
    if ok {
        Ok(Value::Empty)
    } else {
        Err(StructuredDiagnostic::new("E_TEST_FALSE", "", None, None))
    }
}

fn test_syntax_err(msg: impl Into<String>) -> StructuredDiagnostic {
    StructuredDiagnostic::new("E_ARGS", msg, None, None)
}

fn eval_test_args(session: &Session, args: &[String]) -> Result<bool, StructuredDiagnostic> {
    match args {
        [] => Ok(false),
        [a] => Ok(!a.is_empty()),
        [a, b] => {
            if a == "!" {
                Ok(b.is_empty())
            } else if is_unary_op(a) {
                eval_unary(session, a, b)
            } else {
                Err(test_syntax_err(format!("test: unexpected operator `{a}`")))
            }
        }
        [a, b, c] => {
            if is_binary_op(b) {
                eval_binary_test(session, a, b, c)
            } else if a == "!" {
                Ok(!eval_test_args(session, &args[1..])?)
            } else if a == "(" && c == ")" {
                Ok(!b.is_empty())
            } else if b == "-a" {
                Ok(!a.is_empty() && !c.is_empty())
            } else if b == "-o" {
                Ok(!a.is_empty() || !c.is_empty())
            } else {
                Err(test_syntax_err(format!("test: unexpected operator `{b}`")))
            }
        }
        [a, b, c, d] if a == "!" => Ok(!eval_test_args(
            session,
            &[b.clone(), c.clone(), d.clone()],
        )?),
        [a, b, c, d] if a == "(" && d == ")" => eval_test_args(session, &[b.clone(), c.clone()]),
        _ => {
            let mut parser = TestParser {
                session,
                args,
                pos: 0,
            };
            let val = parser.parse_or()?;
            if parser.pos < parser.args.len() {
                return Err(test_syntax_err(format!(
                    "test: unexpected token `{}`",
                    parser.args[parser.pos]
                )));
            }
            Ok(val)
        }
    }
}

struct TestParser<'a> {
    session: &'a Session,
    args: &'a [String],
    pos: usize,
}

impl<'a> TestParser<'a> {
    fn peek(&self) -> Option<&'a str> {
        self.args.get(self.pos).map(String::as_str)
    }

    fn peek_at(&self, offset: usize) -> Option<&'a str> {
        self.args.get(self.pos + offset).map(String::as_str)
    }

    fn parse_or(&mut self) -> Result<bool, StructuredDiagnostic> {
        let mut lhs = self.parse_and()?;
        while self.peek() == Some("-o") {
            self.pos += 1;
            let rhs = self.parse_and()?;
            lhs = lhs || rhs;
        }
        Ok(lhs)
    }

    fn parse_and(&mut self) -> Result<bool, StructuredDiagnostic> {
        let mut lhs = self.parse_not()?;
        while self.peek() == Some("-a") {
            self.pos += 1;
            let rhs = self.parse_not()?;
            lhs = lhs && rhs;
        }
        Ok(lhs)
    }

    fn parse_not(&mut self) -> Result<bool, StructuredDiagnostic> {
        if self.peek() == Some("!") && self.peek_at(1).is_some() {
            self.pos += 1;
            return Ok(!self.parse_not()?);
        }
        self.parse_primary()
    }

    fn parse_primary(&mut self) -> Result<bool, StructuredDiagnostic> {
        let Some(first) = self.peek() else {
            return Err(test_syntax_err("test: expected expression"));
        };
        if first == "(" {
            self.pos += 1;
            let val = self.parse_or()?;
            if self.peek() != Some(")") {
                return Err(test_syntax_err("test: missing `)`"));
            }
            self.pos += 1;
            return Ok(val);
        }
        if let (Some(op), Some(rhs)) = (self.peek_at(1), self.peek_at(2))
            && is_binary_op(op)
        {
            self.pos += 3;
            return eval_binary_test(self.session, first, op, rhs);
        }
        if is_unary_op(first)
            && let Some(arg) = self.peek_at(1)
        {
            self.pos += 2;
            return eval_unary(self.session, first, arg);
        }
        self.pos += 1;
        Ok(!first.is_empty())
    }
}

fn is_unary_op(s: &str) -> bool {
    matches!(
        s,
        "-z" | "-n"
            | "-e"
            | "-f"
            | "-d"
            | "-L"
            | "-h"
            | "-r"
            | "-w"
            | "-x"
            | "-s"
            | "-p"
            | "-S"
            | "-b"
            | "-c"
            | "-u"
            | "-g"
            | "-k"
            | "-O"
            | "-G"
            | "-t"
            | "-v"
    )
}

fn is_binary_op(s: &str) -> bool {
    matches!(
        s,
        "=" | "=="
            | "!="
            | "<"
            | ">"
            | "-eq"
            | "-ne"
            | "-lt"
            | "-le"
            | "-gt"
            | "-ge"
            | "-nt"
            | "-ot"
            | "-ef"
    )
}

fn is_var_set(session: &Session, name: &str) -> bool {
    if !name.is_empty() && name.bytes().all(|b| b.is_ascii_digit()) {
        return name
            .parse::<usize>()
            .ok()
            .and_then(|n| n.checked_sub(1))
            .is_some_and(|idx| idx < session.positional().len());
    }
    session.env.get(name).is_some()
}

fn eval_unary(session: &Session, op: &str, arg: &str) -> Result<bool, StructuredDiagnostic> {
    let meta = |p: &Path| fs::metadata(p).ok();
    let lmeta = |p: &Path| fs::symlink_metadata(p).ok();
    let check = |f: fn(&Metadata) -> bool| {
        let path = resolve_path(session, arg);
        meta(&path).is_some_and(|m| f(&m))
    };
    Ok(match op {
        "-z" => arg.is_empty(),
        "-n" => !arg.is_empty(),
        "-v" => is_var_set(session, arg),
        "-e" => meta(&resolve_path(session, arg)).is_some(),
        "-f" => check(Metadata::is_file),
        "-d" => check(Metadata::is_dir),
        "-L" | "-h" => {
            lmeta(&resolve_path(session, arg)).is_some_and(|m| m.file_type().is_symlink())
        }
        "-r" => access(&resolve_path(session, arg), AccessFlags::R_OK).is_ok(),
        "-w" => access(&resolve_path(session, arg), AccessFlags::W_OK).is_ok(),
        "-x" => access(&resolve_path(session, arg), AccessFlags::X_OK).is_ok(),
        "-s" => check(|m| m.len() > 0),
        "-p" => check(|m| m.file_type().is_fifo()),
        "-S" => check(|m| m.file_type().is_socket()),
        "-b" => check(|m| m.file_type().is_block_device()),
        "-c" => check(|m| m.file_type().is_char_device()),
        "-u" => check(|m| m.mode() & 0o4000 != 0),
        "-g" => check(|m| m.mode() & 0o2000 != 0),
        "-k" => check(|m| m.mode() & 0o1000 != 0),
        "-O" => {
            let euid = fs::metadata("/proc/self").map(|m| m.uid()).ok();
            let target = meta(&resolve_path(session, arg));
            matches!((euid, target), (Some(uid), Some(m)) if m.uid() == uid)
        }
        "-G" => {
            let egid = fs::metadata("/proc/self").map(|m| m.gid()).ok();
            let target = meta(&resolve_path(session, arg));
            matches!((egid, target), (Some(gid), Some(m)) if m.gid() == gid)
        }
        "-t" => {
            let fd = arg.trim().parse::<i64>().map_err(|_| {
                test_syntax_err(format!("test: integer expression expected: `{arg}`"))
            })?;
            i32::try_from(fd)
                .ok()
                .is_some_and(|f| isatty(f).unwrap_or(false))
        }
        _ => {
            return Err(test_syntax_err(format!(
                "test: unknown unary operator `{op}`"
            )));
        }
    })
}

fn parse_test_int(s: &str) -> Result<i64, StructuredDiagnostic> {
    s.trim()
        .parse::<i64>()
        .map_err(|_| test_syntax_err(format!("test: integer expression expected: `{s}`")))
}

fn eval_file_binary(session: &Session, lhs: &str, op: &str, rhs: &str) -> bool {
    let lm = fs::metadata(resolve_path(session, lhs)).ok();
    let rm = fs::metadata(resolve_path(session, rhs)).ok();
    match op {
        "-ef" => matches!((lm, rm), (Some(a), Some(b)) if a.dev() == b.dev() && a.ino() == b.ino()),
        "-nt" => match (lm, rm) {
            (Some(a), Some(b)) => a.modified().ok() > b.modified().ok(),
            (Some(_), None) => true,
            _ => false,
        },
        "-ot" => match (lm, rm) {
            (Some(a), Some(b)) => a.modified().ok() < b.modified().ok(),
            (None, Some(_)) => true,
            _ => false,
        },
        _ => false,
    }
}

pub(crate) fn eval_binary_test(
    session: &Session,
    lhs: &str,
    op: &str,
    rhs: &str,
) -> Result<bool, StructuredDiagnostic> {
    Ok(match op {
        "=" | "==" => lhs == rhs,
        "!=" => lhs != rhs,
        "<" => lhs < rhs,
        ">" => lhs > rhs,
        "-eq" => parse_test_int(lhs)? == parse_test_int(rhs)?,
        "-ne" => parse_test_int(lhs)? != parse_test_int(rhs)?,
        "-lt" => parse_test_int(lhs)? < parse_test_int(rhs)?,
        "-le" => parse_test_int(lhs)? <= parse_test_int(rhs)?,
        "-gt" => parse_test_int(lhs)? > parse_test_int(rhs)?,
        "-ge" => parse_test_int(lhs)? >= parse_test_int(rhs)?,
        "-nt" | "-ot" | "-ef" => eval_file_binary(session, lhs, op, rhs),
        _ => {
            return Err(test_syntax_err(format!(
                "test: unknown binary operator `{op}`"
            )));
        }
    })
}

pub(crate) fn eval_double_bracket<F>(
    session: &mut Session,
    tokens: &[BracketToken],
    eval_subst: &mut F,
) -> Result<bool, StructuredDiagnostic>
where
    F: FnMut(&mut Session, &str) -> Result<String, StructuredDiagnostic>,
{
    if tokens.is_empty() {
        return Ok(false);
    }
    let mut parser = DoubleBracketParser {
        session,
        tokens,
        pos: 0,
        eval_subst,
    };
    let val = parser.parse_or(true)?;
    if parser.pos < parser.tokens.len() {
        return Err(test_syntax_err("unexpected token in `[[ ... ]]`"));
    }
    Ok(val)
}

struct DoubleBracketParser<'a, F> {
    session: &'a mut Session,
    tokens: &'a [BracketToken],
    pos: usize,
    eval_subst: &'a mut F,
}

impl<'a, F> DoubleBracketParser<'a, F>
where
    F: FnMut(&mut Session, &str) -> Result<String, StructuredDiagnostic>,
{
    fn peek(&self) -> Option<&'a BracketToken> {
        self.tokens.get(self.pos)
    }

    fn peek_at(&self, offset: usize) -> Option<&'a BracketToken> {
        self.tokens.get(self.pos + offset)
    }

    fn plain_word(tok: &BracketToken) -> Option<&str> {
        match tok {
            BracketToken::Word(w) => match w.parts.as_slice() {
                [WordPart::Literal { text, .. }] => Some(text.as_str()),
                _ => None,
            },
            _ => None,
        }
    }

    fn parse_or(&mut self, eval: bool) -> Result<bool, StructuredDiagnostic> {
        let mut lhs = self.parse_and(eval)?;
        while matches!(self.peek(), Some(BracketToken::Or)) {
            self.pos += 1;
            let rhs = self.parse_and(eval && !lhs)?;
            lhs = lhs || rhs;
        }
        Ok(lhs)
    }

    fn parse_and(&mut self, eval: bool) -> Result<bool, StructuredDiagnostic> {
        let mut lhs = self.parse_not(eval)?;
        while matches!(self.peek(), Some(BracketToken::And)) {
            self.pos += 1;
            let rhs = self.parse_not(eval && lhs)?;
            lhs = lhs && rhs;
        }
        Ok(lhs)
    }

    fn parse_not(&mut self, eval: bool) -> Result<bool, StructuredDiagnostic> {
        if matches!(self.peek(), Some(BracketToken::Not)) {
            self.pos += 1;
            return Ok(!self.parse_not(eval)?);
        }
        self.parse_primary(eval)
    }

    fn parse_primary(&mut self, eval: bool) -> Result<bool, StructuredDiagnostic> {
        let Some(first) = self.peek() else {
            return Err(test_syntax_err("expected expression in `[[ ... ]]`"));
        };
        if let Some(op) = Self::plain_word(first)
            && is_unary_op(op)
            && let Some(BracketToken::Word(arg_word)) = self.peek_at(1)
        {
            self.pos += 2;
            if !eval {
                return Ok(false);
            }
            let arg = expand_word_with(arg_word, self.session, self.eval_subst)?;
            return eval_unary(self.session, op, &arg);
        }
        let BracketToken::Word(lhs_word) = first else {
            return Err(test_syntax_err("unexpected operator in `[[ ... ]]`"));
        };
        match self.peek_at(1) {
            Some(BracketToken::Lt | BracketToken::Gt) => {
                let is_lt = matches!(self.peek_at(1), Some(BracketToken::Lt));
                let Some(BracketToken::Word(rhs_word)) = self.peek_at(2) else {
                    return Err(test_syntax_err(
                        "expected right-hand operand in `[[ ... ]]`",
                    ));
                };
                self.pos += 3;
                if !eval {
                    return Ok(false);
                }
                let lhs = expand_word_with(lhs_word, self.session, self.eval_subst)?;
                let rhs = expand_word_with(rhs_word, self.session, self.eval_subst)?;
                Ok(if is_lt { lhs < rhs } else { lhs > rhs })
            }
            Some(op_tok)
                if Self::plain_word(op_tok).is_some_and(|op| is_binary_op(op) || op == "=~") =>
            {
                let Some(op) = Self::plain_word(op_tok) else {
                    return Err(test_syntax_err("expected operator in `[[ ... ]]`"));
                };
                let Some(BracketToken::Word(rhs_word)) = self.peek_at(2) else {
                    return Err(test_syntax_err(
                        "expected right-hand operand in `[[ ... ]]`",
                    ));
                };
                self.pos += 3;
                if !eval {
                    return Ok(false);
                }
                match op {
                    "=" | "==" => {
                        let lhs = expand_word_with(lhs_word, self.session, self.eval_subst)?;
                        if let [WordPart::Literal { text: pat_s, .. }] = rhs_word.parts.as_slice()
                            && lhs.is_ascii()
                            && pat_s.is_ascii()
                        {
                            return Ok(glob_match_ascii(lhs.as_bytes(), pat_s.as_bytes()));
                        }
                        let pat = expand_pattern_word(rhs_word, self.session, self.eval_subst)?;
                        Ok(glob_match(&lhs, &pat))
                    }
                    "!=" => {
                        let lhs = expand_word_with(lhs_word, self.session, self.eval_subst)?;
                        if let [WordPart::Literal { text: pat_s, .. }] = rhs_word.parts.as_slice()
                            && lhs.is_ascii()
                            && pat_s.is_ascii()
                        {
                            return Ok(!glob_match_ascii(lhs.as_bytes(), pat_s.as_bytes()));
                        }
                        let pat = expand_pattern_word(rhs_word, self.session, self.eval_subst)?;
                        Ok(!glob_match(&lhs, &pat))
                    }
                    "=~" => {
                        let lhs = expand_word_with(lhs_word, self.session, self.eval_subst)?;
                        let rhs = expand_regex_word(rhs_word, self.session, self.eval_subst)?;
                        let matcher = RegexMatcher::new(&rhs)
                            .map_err(|e| test_syntax_err(format!("invalid regex `{rhs}`: {e}")))?;
                        Ok(matcher.is_match(lhs.as_bytes()).unwrap_or(false))
                    }
                    "-eq" | "-ne" | "-lt" | "-le" | "-gt" | "-ge" => {
                        let a = match eval_arith_word_fast(lhs_word, self.session) {
                            Some(v) => v,
                            None => {
                                let lhs =
                                    expand_word_with(lhs_word, self.session, self.eval_subst)?;
                                eval_arith(&lhs, &mut self.session.env)?
                            }
                        };
                        let b = match eval_arith_word_fast(rhs_word, self.session) {
                            Some(v) => v,
                            None => {
                                let rhs =
                                    expand_word_with(rhs_word, self.session, self.eval_subst)?;
                                eval_arith(&rhs, &mut self.session.env)?
                            }
                        };
                        Ok(match op {
                            "-eq" => a == b,
                            "-ne" => a != b,
                            "-lt" => a < b,
                            "-le" => a <= b,
                            "-gt" => a > b,
                            "-ge" => a >= b,
                            _ => false,
                        })
                    }
                    "-nt" | "-ot" | "-ef" => {
                        let lhs = expand_word_with(lhs_word, self.session, self.eval_subst)?;
                        let rhs = expand_word_with(rhs_word, self.session, self.eval_subst)?;
                        Ok(eval_file_binary(self.session, &lhs, op, &rhs))
                    }
                    _ => Err(test_syntax_err(format!("unknown operator `{op}`"))),
                }
            }
            _ => {
                self.pos += 1;
                if !eval {
                    return Ok(false);
                }
                let val = expand_word_with(lhs_word, self.session, self.eval_subst)?;
                Ok(!val.is_empty())
            }
        }
    }
}

fn push_regex_escaped(out: &mut String, text: &str) {
    for ch in text.chars() {
        if matches!(
            ch,
            '\\' | '.' | '+' | '*' | '?' | '(' | ')' | '|' | '[' | ']' | '{' | '}' | '^' | '$'
        ) {
            out.push('\\');
        }
        out.push(ch);
    }
}

fn expand_regex_word<F>(
    word: &Word,
    session: &mut Session,
    eval_subst: &mut F,
) -> Result<String, StructuredDiagnostic>
where
    F: FnMut(&mut Session, &str) -> Result<String, StructuredDiagnostic>,
{
    let mut out = String::new();
    for part in &word.parts {
        let single = Word {
            parts: vec![part.clone()],
            span: word.span,
        };
        let text = expand_word_with(&single, session, eval_subst)?;
        match part {
            WordPart::SingleQuoted { .. }
            | WordPart::DoubleQuoted { .. }
            | WordPart::Escaped { .. } => push_regex_escaped(&mut out, &text),
            _ => out.push_str(&text),
        }
    }
    Ok(out)
}

fn expand_pattern_word<F>(
    word: &Word,
    session: &mut Session,
    eval_subst: &mut F,
) -> Result<Vec<(char, bool)>, StructuredDiagnostic>
where
    F: FnMut(&mut Session, &str) -> Result<String, StructuredDiagnostic>,
{
    let mut out = Vec::new();
    for part in &word.parts {
        let quoted = matches!(
            part,
            WordPart::SingleQuoted { .. }
                | WordPart::DoubleQuoted { .. }
                | WordPart::Escaped { .. }
        );
        let single = Word {
            parts: vec![part.clone()],
            span: word.span,
        };
        let text = expand_word_with(&single, session, eval_subst)?;
        for ch in text.chars() {
            out.push((ch, quoted));
        }
    }
    Ok(out)
}

fn eval_arith_word_fast(word: &Word, session: &Session) -> Option<i64> {
    match word.parts.as_slice() {
        [WordPart::Literal { text, .. }] => {
            if text.len() > 1 && text.starts_with('0') {
                return None;
            }
            if let Ok(n) = text.parse::<i64>() {
                return Some(n);
            }
            if !text.is_empty()
                && text.bytes().enumerate().all(|(i, b)| {
                    (i == 0 && (b.is_ascii_alphabetic() || b == b'_'))
                        || (i > 0 && (b.is_ascii_alphanumeric() || b == b'_'))
                })
            {
                return session.env.get_i64_fast(text).map(|opt| opt.unwrap_or(0));
            }
            None
        }
        [WordPart::Var { name, .. }] if !matches!(name.as_str(), "?" | "$" | "@" | "*" | "#") => {
            session.env.get_i64_fast(name).map(|opt| opt.unwrap_or(0))
        }
        _ => None,
    }
}

fn glob_match_ascii(s: &[u8], pat: &[u8]) -> bool {
    if pat.contains(&b'[') {
        let chars: Vec<(char, bool)> = pat.iter().map(|&b| (b as char, false)).collect();
        return glob_match(std::str::from_utf8(s).unwrap_or(""), &chars);
    }
    let (mut si, mut pi) = (0usize, 0usize);
    let mut star_pi: Option<usize> = None;
    let mut star_si = 0usize;
    while si < s.len() {
        if pi < pat.len() {
            match pat[pi] {
                b'*' => {
                    star_pi = Some(pi);
                    star_si = si;
                    pi += 1;
                    continue;
                }
                b'?' => {
                    si += 1;
                    pi += 1;
                    continue;
                }
                b if b == s[si] => {
                    si += 1;
                    pi += 1;
                    continue;
                }
                _ => {}
            }
        }
        if let Some(sp) = star_pi {
            star_si += 1;
            si = star_si;
            pi = sp + 1;
        } else {
            return false;
        }
    }
    while pi < pat.len() && pat[pi] == b'*' {
        pi += 1;
    }
    pi == pat.len()
}

fn glob_match(text: &str, pat: &[(char, bool)]) -> bool {
    let s: Vec<char> = text.chars().collect();
    let (mut si, mut pi) = (0usize, 0usize);
    let mut star_pi: Option<usize> = None;
    let mut star_si = 0usize;

    while si < s.len() {
        if pi < pat.len() {
            let (pc, literal) = pat[pi];
            if !literal && pc == '*' {
                star_pi = Some(pi);
                star_si = si;
                pi += 1;
                continue;
            }
            if !literal && pc == '?' {
                si += 1;
                pi += 1;
                continue;
            }
            if !literal
                && pc == '['
                && let Some((matched, next_pi)) = match_char_class(s[si], pat, pi)
            {
                if matched {
                    si += 1;
                    pi = next_pi;
                    continue;
                }
            } else if pc == s[si] {
                si += 1;
                pi += 1;
                continue;
            }
        }
        if let Some(sp) = star_pi {
            star_si += 1;
            si = star_si;
            pi = sp + 1;
        } else {
            return false;
        }
    }
    while pi < pat.len() && !pat[pi].1 && pat[pi].0 == '*' {
        pi += 1;
    }
    pi == pat.len()
}

fn match_char_class(ch: char, pat: &[(char, bool)], start: usize) -> Option<(bool, usize)> {
    let mut i = start + 1;
    if i >= pat.len() {
        return None;
    }
    let negate = !pat[i].1 && matches!(pat[i].0, '!' | '^');
    if negate {
        i += 1;
    }
    let mut matched = false;
    let first = i;
    while i < pat.len() {
        if i > first && !pat[i].1 && pat[i].0 == ']' {
            return Some((if negate { !matched } else { matched }, i + 1));
        }
        let lo = pat[i].0;
        if i + 2 < pat.len() && !pat[i + 1].1 && pat[i + 1].0 == '-' && pat[i + 2].0 != ']' {
            let hi = pat[i + 2].0;
            if ch >= lo && ch <= hi {
                matched = true;
            }
            i += 3;
        } else {
            if ch == lo {
                matched = true;
            }
            i += 1;
        }
    }
    None
}
