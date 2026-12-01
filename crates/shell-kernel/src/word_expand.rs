use shell_syntax::{Command, ParamOp, Parser, Pipeline, Word, WordPart, tokenize};
use shell_value::StructuredDiagnostic;

use crate::arith::eval_arith;
use crate::brace;
use crate::env::SessionEnv;
use crate::pathname;
use crate::session::Session;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Raw,
    Value,
    Quoted,
}

#[derive(Clone, Copy)]
pub(crate) struct Sym {
    pub ch: char,
    pub kind: Kind,
}

struct Field {
    text: String,
    runs: Vec<(usize, Kind)>,
    keep_empty: bool,
}

impl Field {
    fn empty(keep_empty: bool) -> Self {
        Self {
            text: String::new(),
            runs: Vec::new(),
            keep_empty,
        }
    }

    fn new(word: &Word, env: &SessionEnv, last_status: i32) -> Self {
        let mut field = Field::empty(word.parts.iter().any(kept_when_empty));
        let mut env_clone = env.clone();
        for part in &word.parts {
            field.push_part_static(part, false, &mut env_clone, last_status);
        }
        field
    }

    fn push(&mut self, s: &str, kind: Kind) {
        if s.is_empty() {
            return;
        }
        self.text.push_str(s);
        let end = self.text.len();
        match self.runs.last_mut() {
            Some((run_end, run_kind)) if *run_kind == kind => *run_end = end,
            _ => self.runs.push((end, kind)),
        }
    }

    fn push_part_static(
        &mut self,
        part: &WordPart,
        quoted: bool,
        env: &mut SessionEnv,
        last_status: i32,
    ) {
        let unquoted = |kind| if quoted { Kind::Quoted } else { kind };
        match part {
            WordPart::Literal { text, .. } => self.push(text, unquoted(Kind::Raw)),
            WordPart::SingleQuoted { text, .. } => self.push(text, Kind::Quoted),
            WordPart::Escaped { ch, .. } => self.push(ch.encode_utf8(&mut [0; 4]), Kind::Quoted),
            WordPart::DoubleQuoted { parts, .. } => {
                for p in parts {
                    self.push_part_static(p, true, env, last_status);
                }
            }
            WordPart::Var { name, .. } => {
                let kind = unquoted(Kind::Value);
                if let Some(val) = lookup_var(name, env, last_status) {
                    self.push(&val, kind);
                }
            }
            WordPart::ParamExp { name, op, word, .. } => {
                let kind = unquoted(Kind::Value);
                if let Some(out) = eval_param_exp(name, *op, word.as_deref(), env, last_status) {
                    self.push(&out, kind);
                }
            }
            WordPart::Arith { expr, .. } => {
                if let Ok(val) = eval_arith(expr, env, last_status) {
                    self.push(&val.to_string(), unquoted(Kind::Value));
                }
            }
            WordPart::CmdSubst { .. } => {}
            WordPart::Tilde { .. } => match env.get("HOME") {
                Some(home) => self.push(&home, Kind::Quoted),
                None => self.push("~", Kind::Quoted),
            },
        }
    }

    fn needs_expansion(&self) -> bool {
        let mut start = 0;
        self.runs.iter().any(|&(end, kind)| {
            let run = &self.text[start..end];
            start = end;
            match kind {
                Kind::Raw => run.contains(['{', '*', '?', '[']),
                Kind::Value => run.contains(['*', '?', '[']),
                Kind::Quoted => false,
            }
        })
    }

    fn syms(&self) -> Vec<Sym> {
        let mut start = 0;
        let mut syms = Vec::with_capacity(self.text.len());
        for &(end, kind) in &self.runs {
            syms.extend(self.text[start..end].chars().map(|ch| Sym { ch, kind }));
            start = end;
        }
        syms
    }
}

fn eval_param_exp(
    name: &str,
    op: ParamOp,
    word: Option<&str>,
    env: &SessionEnv,
    last_status: i32,
) -> Option<String> {
    let val = lookup_var(name, env, last_status);
    match op {
        ParamOp::Len => Some(val.as_deref().map_or(0, |s| s.chars().count()).to_string()),
        ParamOp::Default { colon } => {
            let use_default = match val.as_deref() {
                None => true,
                Some("") if colon => true,
                _ => false,
            };
            if use_default {
                word.map(str::to_string)
            } else {
                val
            }
        }
        ParamOp::Alt { colon } => {
            let use_alt = match val.as_deref() {
                None => false,
                Some("") if colon => false,
                _ => true,
            };
            if use_alt {
                word.map(str::to_string)
            } else {
                None
            }
        }
    }
}

fn expand_arith_expr<F>(
    expr: &str,
    session: &mut Session,
    eval_subst: &mut F,
) -> Result<String, StructuredDiagnostic>
where
    F: FnMut(&mut Session, &str) -> Result<String, StructuredDiagnostic>,
{
    if !expr.contains('$') {
        return Ok(expr.to_string());
    }
    let wrapped = format!("\"{}\"", expr.replace('"', "\\\""));
    let Ok(tokens) = tokenize(&wrapped) else {
        return Ok(expr.to_string());
    };
    let Some(shell_syntax::Token {
        kind: shell_syntax::TokenKind::Word(word),
        ..
    }) = tokens.first()
    else {
        return Ok(expr.to_string());
    };
    expand_word_with(word, session, eval_subst)
}

fn push_part_live<F>(
    fields: &mut Vec<Field>,
    part: &WordPart,
    quoted: bool,
    split_subst: bool,
    session: &mut Session,
    eval_subst: &mut F,
) -> Result<(), StructuredDiagnostic>
where
    F: FnMut(&mut Session, &str) -> Result<String, StructuredDiagnostic>,
{
    let unquoted = |kind| if quoted { Kind::Quoted } else { kind };
    match part {
        WordPart::Literal { text, .. } => {
            if let Some(f) = fields.last_mut() {
                f.push(text, unquoted(Kind::Raw));
            }
        }
        WordPart::SingleQuoted { text, .. } => {
            if let Some(f) = fields.last_mut() {
                f.keep_empty = true;
                f.push(text, Kind::Quoted);
            }
        }
        WordPart::Escaped { ch, .. } => {
            if let Some(f) = fields.last_mut() {
                f.push(ch.encode_utf8(&mut [0; 4]), Kind::Quoted);
            }
        }
        WordPart::DoubleQuoted { parts, .. } => {
            if let Some(f) = fields.last_mut()
                && !matches!(parts.as_slice(), [WordPart::Var { name, .. }] if name == "@")
            {
                f.keep_empty = true;
            }
            for p in parts {
                push_part_live(fields, p, true, false, session, eval_subst)?;
            }
        }
        WordPart::Var { name, .. } => {
            let kind = unquoted(Kind::Value);
            if let Some(val) = lookup_var(name, &session.env, session.last_status)
                && let Some(f) = fields.last_mut()
            {
                f.push(&val, kind);
            }
        }
        WordPart::ParamExp { name, op, word, .. } => {
            let kind = unquoted(Kind::Value);
            if let Some(out) = eval_param_exp(
                name,
                *op,
                word.as_deref(),
                &session.env,
                session.last_status,
            ) && let Some(f) = fields.last_mut()
            {
                f.push(&out, kind);
            }
        }
        WordPart::Arith { expr, .. } => {
            let expanded = expand_arith_expr(expr, session, eval_subst)?;
            let val = eval_arith(&expanded, &mut session.env, session.last_status)?;
            if let Some(f) = fields.last_mut() {
                f.push(&val.to_string(), unquoted(Kind::Value));
            }
        }
        WordPart::CmdSubst { src, .. } => {
            let out = eval_subst(session, src)?;
            if !split_subst || quoted {
                if let Some(f) = fields.last_mut() {
                    f.push(&out, if quoted { Kind::Quoted } else { Kind::Value });
                }
            } else {
                let mut cur = String::new();
                let mut saw_ws = false;
                for ch in out.chars() {
                    if matches!(ch, ' ' | '\t' | '\n') {
                        if !cur.is_empty() {
                            if let Some(f) = fields.last_mut() {
                                f.push(&cur, Kind::Value);
                            }
                            cur.clear();
                            fields.push(Field::empty(false));
                        } else if !saw_ws
                            && fields
                                .last()
                                .is_some_and(|f| !f.text.is_empty() || f.keep_empty)
                        {
                            fields.push(Field::empty(false));
                        }
                        saw_ws = true;
                    } else {
                        saw_ws = false;
                        cur.push(ch);
                    }
                }
                if !cur.is_empty()
                    && let Some(f) = fields.last_mut()
                {
                    f.push(&cur, Kind::Value);
                }
            }
        }
        WordPart::Tilde { .. } => {
            if let Some(f) = fields.last_mut() {
                f.keep_empty = true;
                match session.env.get("HOME") {
                    Some(home) => f.push(&home, Kind::Quoted),
                    None => f.push("~", Kind::Quoted),
                }
            }
        }
    }
    Ok(())
}

pub fn expand_word(word: &Word, env: &SessionEnv, last_status: i32) -> String {
    Field::new(word, env, last_status).text
}

pub fn expand_word_with<F>(
    word: &Word,
    session: &mut Session,
    eval_subst: &mut F,
) -> Result<String, StructuredDiagnostic>
where
    F: FnMut(&mut Session, &str) -> Result<String, StructuredDiagnostic>,
{
    let mut fields = vec![Field::empty(word.parts.iter().any(kept_when_empty))];
    for part in &word.parts {
        push_part_live(&mut fields, part, false, false, session, eval_subst)?;
    }
    Ok(fields.into_iter().next().map_or_default(|f| f.text))
}

pub fn unbound_variable<'a>(pipeline: &'a Pipeline, env: &SessionEnv) -> Option<&'a str> {
    pipeline.commands.iter().find_map(|command| {
        let Command::Simple(simple) = command else {
            return None;
        };
        let assigned = simple.assignments.iter().map(|a| &a.value);
        let redirected = simple.redirections.iter().filter_map(|r| r.target.as_ref());
        assigned
            .chain(&simple.words)
            .chain(redirected)
            .find_map(|word| unbound_in(&word.parts, env))
    })
}

fn unbound_in<'a>(parts: &'a [WordPart], env: &SessionEnv) -> Option<&'a str> {
    parts.iter().find_map(|part| match part {
        WordPart::Var { name, .. }
        | WordPart::ParamExp {
            name,
            op: ParamOp::Len,
            ..
        } if !matches!(name.as_str(), "?" | "$" | "@" | "*" | "#" | "-" | "0" | "_")
            && env.get(name).is_none() =>
        {
            Some(name.as_str())
        }
        WordPart::DoubleQuoted { parts, .. } => unbound_in(parts, env),
        _ => None,
    })
}

pub fn expand_words(words: &[Word], session: &Session) -> Vec<String> {
    let mut out: Vec<String> = Vec::with_capacity(words.len());
    let sigil = Parser::is_sigil_cmd(words);
    for (i, word) in words.iter().enumerate() {
        let field = Field::new(word, &session.env, session.last_status);
        if (sigil && i > 0) || !field.needs_expansion() {
            if !field.text.is_empty() || field.keep_empty {
                out.push(field.text);
            }
            continue;
        }
        for syms in brace::expand(&field.syms()) {
            push_pathname(&syms, field.keep_empty, session, &mut out);
        }
    }
    out
}

pub fn expand_words_with<F>(
    words: &[Word],
    session: &mut Session,
    eval_subst: &mut F,
) -> Result<Vec<String>, StructuredDiagnostic>
where
    F: FnMut(&mut Session, &str) -> Result<String, StructuredDiagnostic>,
{
    let mut out: Vec<String> = Vec::with_capacity(words.len());
    let sigil = Parser::is_sigil_cmd(words);
    for (i, word) in words.iter().enumerate() {
        let mut fields = vec![Field::empty(false)];
        let split_subst = !(sigil && i > 0);
        for part in &word.parts {
            push_part_live(&mut fields, part, false, split_subst, session, eval_subst)?;
        }
        for field in fields {
            if (sigil && i > 0) || !field.needs_expansion() {
                if !field.text.is_empty() || field.keep_empty {
                    out.push(field.text);
                }
                continue;
            }
            for syms in brace::expand(&field.syms()) {
                push_pathname(&syms, field.keep_empty, session, &mut out);
            }
        }
    }
    Ok(out)
}

pub fn command_word(words: &[Word], session: &Session) -> Option<String> {
    words.iter().find_map(|word| {
        let field = Field::new(word, &session.env, session.last_status);
        let first = if field.needs_expansion() {
            let syms = brace::expand(&field.syms()).into_iter().next()?;
            syms.iter().map(|s| s.ch).collect()
        } else {
            field.text
        };
        (!first.is_empty() || field.keep_empty).then_some(first)
    })
}

fn push_pathname(syms: &[Sym], keep_empty: bool, session: &Session, out: &mut Vec<String>) {
    if !session.noglob && pathname::has_meta(syms) {
        let matches = pathname::expand(syms, &session.cwd);
        if !matches.is_empty() {
            out.extend(matches);
            return;
        }
    }
    let text: String = syms.iter().map(|s| s.ch).collect();
    if !text.is_empty() || keep_empty {
        out.push(text);
    }
}

fn lookup_var(name: &str, env: &SessionEnv, last_status: i32) -> Option<String> {
    match name {
        "?" => Some(last_status.to_string()),
        "$" => Some(std::process::id().to_string()),
        _ => env.get(name),
    }
}

fn kept_when_empty(part: &WordPart) -> bool {
    match part {
        WordPart::DoubleQuoted { parts, .. } => {
            !matches!(parts.as_slice(), [WordPart::Var { name, .. }] if name == "@")
        }
        WordPart::SingleQuoted { .. } | WordPart::Tilde { .. } => true,
        _ => false,
    }
}
