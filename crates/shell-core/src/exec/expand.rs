use crate::state::budget::{Budget, Lease, Overrun};
use crate::state::io::decimal;
use crate::state::options::Options;
use crate::sys::brace;
use crate::sys::pathname::{expand as pathname_expand, has_meta};
use crate::sys::pattern::Matcher;
use crate::value::{Code, PATTERN_SPECIAL, REGEX_SPECIAL, Status, StructuredDiagnostic};
use crate::{Endpoint, Key, Kind, Session, Sym, VarError, VarValue, Variable};
use shell_syntax::ast::{
    Arith, AssignValue, Assignment, Command, DefaultKind, ListItem, Name, Param, ParamExpansion,
    ParamOp, RedirectKind, ReplaceMode, Special, Subscript, Transform, Word, WordPart,
};
use shell_syntax::{Span, ansi_decode, parse_prompt};
use std::io::ErrorKind;

use super::detach;
use super::diagnostics::diag;
use super::pipeline::{Ctx, run_apart, run_list};
use super::quote::{Quote, assignment_rhs, pairs, quote};
use super::transform::{change_case, decode_prompt};
use super::traps::{current_command, run_exit_trap};
use super::xtrace;
use crate::sys::job_signals::ending_signal;

/// What a failed expansion ends, as in bash. `pipeline::failure` applies it; inside a pipeline
/// of several commands only the stage ends, whatever the kind.
pub enum Failure {
    /// `set -u` met this unset variable: ends the script.
    Unbound(String),
    /// Ends the script with the same status as `Unbound`, for example `${x?message}`.
    Fatal,
    /// Ends the script with status 1.
    Abort,
    /// Ends the script under `set -e`, otherwise the rest of the line.
    Errexit,
    /// Ends the rest of the line, for example a division by zero in `$(( ))`.
    Line,
    /// Only the command fails.
    Plain,
    /// A signal that ends the shell arrived during a command substitution.
    Ended,
}

pub struct ExpandError {
    pub diag: StructuredDiagnostic,
    pub failure: Failure,
}

pub type Expanded<T> = Result<T, ExpandError>;

impl From<StructuredDiagnostic> for ExpandError {
    fn from(diag: StructuredDiagnostic) -> Self {
        Self {
            diag,
            failure: Failure::Plain,
        }
    }
}

impl From<VarError> for ExpandError {
    fn from(err: VarError) -> Self {
        let failure = if matches!(err, VarError::Readonly(_)) {
            Failure::Errexit
        } else {
            Failure::Plain
        };
        Self {
            diag: diag(Code::Assign, err.to_string()),
            failure,
        }
    }
}

pub(crate) fn error(code: Code, message: impl Into<String>) -> ExpandError {
    ExpandError {
        diag: diag(code, message),
        failure: Failure::Errexit,
    }
}

pub(crate) fn nested(diag: StructuredDiagnostic) -> ExpandError {
    ExpandError {
        diag,
        failure: Failure::Abort,
    }
}

fn over(overrun: Overrun, what: &str) -> ExpandError {
    StructuredDiagnostic::new(
        Code::Expansion,
        format!("{what} {overrun}"),
        None,
        Some("narrow the pattern or range".to_string()),
    )
    .into()
}

fn unsupported(what: &str) -> ExpandError {
    StructuredDiagnostic::new(
        Code::Unsupported,
        format!("{what} is not supported yet"),
        None,
        Some("run it explicitly with `bash -c` if you need it".to_string()),
    )
    .into()
}

const PARAM_COST: u32 = 3;
const SUBST_COST: u32 = 2;

enum End {
    Prefix,
    Suffix,
}

fn trim_slice<'a>(value: &'a str, pat: &Matcher, longest: bool, end: End) -> &'a str {
    match end {
        End::Prefix => pat
            .match_prefix(value, longest)
            .map_or(value, |end| &value[end..]),
        End::Suffix => pat
            .match_suffix(value, longest)
            .map_or(value, |start| &value[..start]),
    }
}

fn substitute(out: &mut String, with: &str, matched: &str, patsub: bool) {
    if !patsub {
        out.push_str(with);
        return;
    }
    let mut chars = with.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.clone().next() {
                Some(next @ ('&' | '\\')) => {
                    out.push(next);
                    chars.next();
                }
                _ => out.push('\\'),
            },
            '&' => out.push_str(matched),
            c => out.push(c),
        }
    }
}

fn replace(pat: &Matcher, value: &str, mode: ReplaceMode, with: &str, patsub: bool) -> String {
    let mode = match mode {
        ReplaceMode::All if value.is_empty() => ReplaceMode::First,
        mode => mode,
    };
    let splice = |start: usize, end: usize| {
        let mut out = String::with_capacity(value.len() + with.len());
        out.push_str(&value[..start]);
        substitute(&mut out, with, &value[start..end], patsub);
        out.push_str(&value[end..]);
        out
    };
    match mode {
        ReplaceMode::Prefix => match pat.match_prefix(value, true) {
            Some(end) => splice(0, end),
            None => value.to_string(),
        },
        ReplaceMode::Suffix => match pat.match_suffix(value, true) {
            Some(start) => splice(start, value.len()),
            None => value.to_string(),
        },
        ReplaceMode::First => match pat.finder(value).find(0) {
            Some((start, end)) => splice(start, end),
            None => value.to_string(),
        },
        ReplaceMode::All => {
            let mut out = String::with_capacity(value.len());
            let mut at = 0;
            let mut finder = pat.finder(value);
            while at <= value.len() {
                match finder.find(at) {
                    Some((start, end)) if end > start => {
                        out.push_str(&value[at..start]);
                        substitute(&mut out, with, &value[start..end], patsub);
                        at = end;
                    }
                    Some((start, _)) => {
                        let Some(c) = value[start..].chars().next() else {
                            break;
                        };
                        out.push_str(&value[at..start]);
                        substitute(&mut out, with, "", patsub);
                        out.push(c);
                        at = start + c.len_utf8();
                    }
                    None => break,
                }
            }
            out.push_str(&value[at.min(value.len())..]);
            out
        }
    }
}

enum Val {
    Unset,
    One(String),
    Many(Vec<String>, bool),
}

impl Val {
    fn is_absent(&self) -> bool {
        match self {
            Val::Unset => true,
            Val::One(_) => false,
            Val::Many(items, _) => items.is_empty(),
        }
    }

    fn is_null(&self, quoted: bool) -> bool {
        match self {
            Val::One(s) => s.is_empty(),
            Val::Many(items, _) => {
                items.is_empty() || (!quoted && items.len() == 1 && items[0].is_empty())
            }
            Val::Unset => true,
        }
    }

    fn map(self, f: impl Fn(String) -> String) -> Self {
        match self {
            Val::Unset => Val::Unset,
            Val::One(s) => Val::One(f(s)),
            Val::Many(items, joined) => Val::Many(items.into_iter().map(f).collect(), joined),
        }
    }
}

trait Out {
    fn text(&mut self, text: &str, kind: Kind);
    fn mark(&mut self, kind: Kind);
}

impl Out for Vec<Sym> {
    fn text(&mut self, text: &str, kind: Kind) {
        self.extend(text.chars().map(|ch| Sym { ch, kind }));
    }

    fn mark(&mut self, kind: Kind) {
        self.push(Sym { ch: '\0', kind });
    }
}

impl Out for String {
    fn text(&mut self, text: &str, _: Kind) {
        self.push_str(text);
    }

    fn mark(&mut self, kind: Kind) {
        if kind == Kind::Break {
            self.push(' ');
        }
    }
}

pub struct Expander<'a> {
    pub session: &'a mut Session,
    pub ctx: &'a Ctx<'a>,
    run: bool,
    pub(crate) depth: u32,
    subst_status: Option<Status>,
    budget: Budget,
    lease: Lease,
}

fn sole_list(parts: &[WordPart]) -> bool {
    matches!(
        parts,
        [WordPart::Param(p)] if matches!(
            (&p.param, &p.op),
            (
                Param::Special(Special::All) | Param::Element { index: Subscript::All, .. },
                _
            ) | (_, ParamOp::Prefixed { joined: false })
        )
    )
}

fn is_glob(text: &str) -> bool {
    let bytes = text.as_bytes();
    memchr::memchr3(b'{', b'*', b'?', bytes).is_some()
        || memchr::memchr(b'(', bytes).is_some()
        || memchr::memchr(b'[', bytes)
            .is_some_and(|at| memchr::memchr(b']', &bytes[at..]).is_some())
}

pub(crate) fn globs(value: &str, options: &Options) -> bool {
    !options.noglob
        && (memchr::memchr3(b'*', b'?', b'[', value.as_bytes()).is_some()
            || (options.extglob && value.contains('(')))
}

fn pure_word(word: &Word) -> bool {
    word.parts.iter().all(|part| match part {
        WordPart::Literal { .. } | WordPart::Escaped { .. } | WordPart::SingleQuoted { .. } => true,
        WordPart::DoubleQuoted { parts, .. } => parts.iter().all(|p| {
            matches!(
                p,
                WordPart::Literal { .. } | WordPart::Escaped { .. } | WordPart::SingleQuoted { .. }
            )
        }),
        _ => false,
    })
}

pub(crate) fn expands_quietly(word: &Word) -> bool {
    parts_expand_quietly(&word.parts)
}

fn parts_expand_quietly(parts: &[WordPart]) -> bool {
    parts.iter().all(|part| match part {
        WordPart::Literal { .. }
        | WordPart::Escaped { .. }
        | WordPart::SingleQuoted { .. }
        | WordPart::Tilde { .. } => true,
        WordPart::DoubleQuoted { parts, .. } => parts_expand_quietly(parts),
        WordPart::Param(p) => {
            matches!(
                p.param,
                Param::Named(_) | Param::Positional(_) | Param::Special(_)
            ) && matches!(p.op, ParamOp::Get | ParamOp::Length)
        }
        _ => false,
    })
}

fn scalar_param(p: &ParamExpansion) -> bool {
    let scalar = match &p.param {
        Param::Named(_) | Param::Positional(_) => true,
        Param::Special(special) => !matches!(special, Special::All | Special::Joined),
        Param::Element { .. } | Param::Indirect(_) => false,
    };
    scalar
        && match &p.op {
            ParamOp::Get | ParamOp::Length | ParamOp::Invalid | ParamOp::BadTransform => true,
            ParamOp::Transform(how) => *how != Transform::Prompt,
            ParamOp::Case { pattern, .. } => pattern.as_ref().is_none_or(pure_word),
            ParamOp::Default { word, .. } => pure_word(word),
            ParamOp::TrimPrefix { pattern, .. } | ParamOp::TrimSuffix { pattern, .. } => {
                pure_word(pattern)
            }
            ParamOp::Replace {
                pattern,
                replacement,
                ..
            } => pure_word(pattern) && pure_word(replacement),
            ParamOp::Keys | ParamOp::Prefixed { .. } | ParamOp::Slice { .. } => false,
        }
}

fn keeps_quotes(p: &ParamExpansion) -> bool {
    matches!(
        &p.op,
        ParamOp::Default { word, .. }
            if !word.parts.iter().all(|part| matches!(part, WordPart::Literal { .. }))
    )
}

#[derive(Default)]
struct Shape {
    arith: bool,
    may_bail: bool,
}

fn single_field(parts: &[WordPart], quoted: bool, shape: &mut Shape) -> bool {
    parts.iter().all(|part| match part {
        WordPart::Literal { text, .. } => {
            shape.may_bail |= !quoted && is_glob(text);
            true
        }
        WordPart::Escaped { .. } | WordPart::SingleQuoted { .. } => true,
        WordPart::DoubleQuoted { parts, .. } => single_field(parts, true, shape),
        WordPart::Param(p) => {
            shape.may_bail |= !quoted;
            scalar_param(p)
        }
        WordPart::Arith { .. } => {
            shape.arith = true;
            true
        }
        _ => false,
    })
}

fn param_name(param: &Param) -> String {
    match param {
        Param::Named(n) | Param::Element { name: n, .. } => n.to_string(),
        Param::Positional(n) => n.to_string(),
        Param::Special(Special::LastBackground) => "!".to_string(),
        Param::Special(_) => String::new(),
        Param::Indirect(inner) => param_name(inner),
    }
}

fn bad_subst(span: Span) -> ExpandError {
    ExpandError {
        diag: StructuredDiagnostic::new(Code::BadSubst, "bad substitution", Some(span), None),
        failure: Failure::Errexit,
    }
}

pub(crate) fn unbound(name: String) -> ExpandError {
    ExpandError {
        diag: StructuredDiagnostic::new(
            Code::Unbound,
            format!("{name}: unbound variable"),
            None,
            None,
        ),
        failure: Failure::Unbound(name),
    }
}

impl<'a> Expander<'a> {
    pub fn new(session: &'a mut Session, ctx: &'a Ctx<'a>) -> Self {
        let lease = session.retained().lease();
        Self {
            session,
            ctx,
            run: true,
            depth: 0,
            subst_status: None,
            budget: Budget::default(),
            lease,
        }
    }

    pub(crate) fn take_lease(&mut self) -> Lease {
        let fresh = self.session.retained().lease();
        std::mem::replace(&mut self.lease, fresh)
    }

    pub fn without_effects(session: &'a mut Session, ctx: &'a Ctx<'a>) -> Self {
        Self {
            run: false,
            ..Self::new(session, ctx)
        }
    }

    pub(crate) fn has_effects(&self) -> bool {
        self.run
    }

    pub fn command_words(&mut self, words: &[Word]) -> Expanded<(Vec<String>, Option<Status>)> {
        self.subst_status = None;
        let expanded = self.words(words)?;
        Ok((expanded, self.subst_status))
    }

    pub fn words(&mut self, words: &[Word]) -> Expanded<Vec<String>> {
        let mut out = Vec::with_capacity(words.len());
        for word in words {
            self.field_word(word, &mut out)?;
        }
        Ok(out)
    }

    pub fn string(&mut self, word: &Word) -> Expanded<String> {
        let mut text = String::new();
        self.parts(&word.parts, false, &mut text)?;
        Ok(text)
    }

    fn escaped(
        &mut self,
        word: &Word,
        special: &str,
        mut written: Option<&mut String>,
    ) -> Expanded<String> {
        if let [WordPart::Literal { text, .. }] = word.parts.as_slice() {
            if let Some(written) = written {
                written.push_str(text);
            }
            return Ok(text.clone());
        }
        let mut syms = Vec::new();
        self.parts(&word.parts, false, &mut syms)?;
        let mut text = String::with_capacity(syms.len());
        for sym in &syms {
            let ch = match sym.kind {
                Kind::Break => ' ',
                Kind::Anchor | Kind::Joint => continue,
                _ => sym.ch,
            };
            if let Some(written) = written.as_deref_mut() {
                written.push(ch);
            }
            if matches!(sym.kind, Kind::Quoted) && special.contains(ch) {
                text.push('\\');
            }
            text.push(ch);
        }
        Ok(text)
    }

    pub fn pattern(&mut self, word: &Word) -> Expanded<String> {
        self.escaped(word, PATTERN_SPECIAL, None)
    }

    pub fn regex(&mut self, word: &Word) -> Expanded<(String, String)> {
        let mut written = String::new();
        let source = self.escaped(word, REGEX_SPECIAL, Some(&mut written))?;
        Ok((source, written))
    }

    fn sole_value(&mut self, parts: &[WordPart]) -> Expanded<Option<String>> {
        match parts {
            [WordPart::CommandSubst { body, .. }] => self.command_subst(body).map(Some),
            [WordPart::Param(p)] if scalar_param(p) && !keeps_quotes(p) => {
                let mut text = String::new();
                self.param(p, false, &mut text)?;
                Ok(Some(text))
            }
            _ => Ok(None),
        }
    }

    fn field_word(&mut self, word: &Word, out: &mut Vec<String>) -> Expanded<()> {
        let braced =
            brace::expand(&mut self.budget, word).map_err(|e| over(e, "brace expansion"))?;
        let Some(braced) = braced else {
            let start = out.len();
            self.fields(word, out)?;
            return self.retain(&out[start..]);
        };
        let footprint = braced.footprint();
        self.lease
            .charge(footprint)
            .map_err(|e| over(e, "brace expansion"))?;
        for word in braced.words() {
            let start = out.len();
            self.fields(&word, out)?;
            let added = &out[start..];
            self.budget
                .expanded(added.iter().map(String::len).sum())
                .map_err(|e| over(e, "brace expansion"))?;
            self.retain(added)?;
        }
        self.lease.release(footprint);
        Ok(())
    }

    fn retain(&mut self, added: &[String]) -> Expanded<()> {
        let bytes = added.iter().map(|s| size_of::<String>() + s.len()).sum();
        self.lease
            .charge(bytes)
            .map_err(|e| over(e, "command arguments"))
    }

    fn fields(&mut self, word: &Word, out: &mut Vec<String>) -> Expanded<()> {
        if let [WordPart::Literal { text, .. }] = word.parts.as_slice()
            && !is_glob(text)
        {
            out.push(text.clone());
            return Ok(());
        }
        if let Some(value) = self.sole_value(&word.parts)? {
            return self.expand_sole_value(value, out);
        }
        let mut syms = Vec::new();
        {
            let mut shape = Shape::default();
            if single_field(&word.parts, false, &mut shape)
                && !(shape.arith && shape.may_bail)
                && !(shape.arith
                    && self
                        .session
                        .vars
                        .ifs()
                        .contains(|c: char| c == '-' || c.is_ascii_digit()))
            {
                let mut text = String::new();
                let mut anchored = false;
                if self.one_field(&word.parts, false, &mut text, &mut anchored)? {
                    if !text.is_empty() || anchored {
                        out.push(text);
                    }
                    return Ok(());
                }
            }
            self.parts(&word.parts, false, &mut syms)?;
        }
        self.glob_fields(&syms, out)
    }

    pub(crate) fn expand_sole_value(
        &mut self,
        value: String,
        out: &mut Vec<String>,
    ) -> Expanded<()> {
        if !globs(&value, &self.session.options) {
            split_value(&value, self.session.vars.ifs(), out);
            return Ok(());
        }
        let syms: Vec<Sym> = value
            .chars()
            .map(|ch| Sym {
                ch,
                kind: Kind::Value,
            })
            .collect();
        self.glob_fields(&syms, out)
    }

    fn glob_fields(&mut self, syms: &[Sym], out: &mut Vec<String>) -> Expanded<()> {
        for field in split_fields(syms, self.session.vars.ifs()) {
            let options = &self.session.options;
            if !options.noglob && has_meta(&field.syms, options.extglob) {
                let matches = pathname_expand(
                    &field.syms,
                    &self.session.cwd,
                    &self.session.options,
                    &mut self.budget,
                )
                .map_err(|e| over(e, "pathname expansion"))?;
                if !matches.is_empty() {
                    out.extend(matches);
                    continue;
                }
                if self.session.options.failglob {
                    let text: String = field.syms.iter().map(|s| s.ch).collect();
                    return Err(ExpandError {
                        diag: StructuredDiagnostic::new(
                            Code::Glob,
                            format!("no match: {text}"),
                            None,
                            None,
                        ),
                        failure: Failure::Errexit,
                    });
                }
                if self.session.options.nullglob {
                    continue;
                }
            }
            let text: String = field.syms.iter().map(|s| s.ch).collect();
            if !text.is_empty() || field.keep {
                out.push(text);
            }
        }
        Ok(())
    }

    fn one_field(
        &mut self,
        parts: &[WordPart],
        quoted: bool,
        text: &mut String,
        anchored: &mut bool,
    ) -> Expanded<bool> {
        for part in parts {
            match part {
                WordPart::Literal { text: t, .. } => {
                    if !quoted && (is_glob(t) || t.contains('[')) {
                        return Ok(false);
                    }
                    text.push_str(t);
                }
                WordPart::Escaped { ch, .. } => text.push(*ch),
                WordPart::SingleQuoted { text: t, .. } => {
                    *anchored = true;
                    text.push_str(t);
                }
                WordPart::DoubleQuoted { parts, .. } => {
                    *anchored = true;
                    if !self.one_field(parts, true, text, anchored)? {
                        return Ok(false);
                    }
                }
                WordPart::Param(p) => {
                    let start = text.len();
                    self.param(p, quoted, text)?;
                    let ifs = self.session.vars.ifs();
                    let extglob = self.session.options.extglob;
                    if !quoted
                        && text[start..].contains(|c: char| {
                            ifs.contains(c) || matches!(c, '*' | '?' | '[') || (extglob && c == '(')
                        })
                    {
                        return Ok(false);
                    }
                }
                WordPart::Arith { expr, .. } => {
                    let n = self.arith(expr)?;
                    text.push_str(decimal(n, &mut [0; 20]));
                }
                _ => return Ok(false),
            }
        }
        Ok(true)
    }

    fn parts(&mut self, parts: &[WordPart], quoted: bool, out: &mut dyn Out) -> Expanded<()> {
        let literal = if quoted { Kind::Quoted } else { Kind::Raw };
        self.parts_as(parts, quoted, literal, out)
    }

    fn parts_as(
        &mut self,
        parts: &[WordPart],
        quoted: bool,
        literal: Kind,
        out: &mut dyn Out,
    ) -> Expanded<()> {
        let value = if quoted { Kind::Quoted } else { Kind::Value };
        for part in parts {
            match part {
                WordPart::Literal { text, .. } => out.text(text, literal),
                WordPart::Escaped { ch, .. } => out.text(ch.encode_utf8(&mut [0; 4]), Kind::Quoted),
                WordPart::SingleQuoted { text, .. } => {
                    out.mark(Kind::Anchor);
                    out.text(text, Kind::Quoted);
                }
                WordPart::DoubleQuoted { parts, .. } => {
                    if !sole_list(parts) {
                        out.mark(Kind::Anchor);
                    }
                    self.parts(parts, true, out)?;
                }
                WordPart::Param(p) => self.param(p, quoted, out)?,
                WordPart::Tilde { user, .. } => {
                    out.mark(Kind::Anchor);
                    out.text(&self.tilde(user.as_deref()), Kind::Quoted);
                }
                WordPart::CommandSubst { body, .. } => {
                    let text = self.command_subst(body)?;
                    out.text(&text, value);
                }
                WordPart::Arith { expr, .. } => {
                    let n = self.arith(expr)?;
                    out.text(decimal(n, &mut [0; 20]), value);
                }
                WordPart::ProcessSubst { output, span, .. } => {
                    let name = if self.run {
                        super::wiring::spawn_procsubst(self.session, self.ctx, *output, *span)?
                    } else {
                        "/dev/null".to_string()
                    };
                    out.text(&name, Kind::Quoted);
                }
                WordPart::Array { .. } => {
                    return Err(unsupported("an array literal outside an assignment"));
                }
            }
        }
        Ok(())
    }

    fn tilde(&self, user: Option<&str>) -> String {
        let vars = &self.session.vars;
        let found = match user {
            None => vars.get_scalar("HOME").map(str::to_string),
            Some("+") => Some(vars.get_scalar("PWD").map_or_else(
                || self.session.cwd.to_string_lossy().into_owned(),
                str::to_string,
            )),
            Some("-") => vars.get_scalar("OLDPWD").map(str::to_string),
            Some(name) => nix::unistd::User::from_name(name)
                .ok()
                .flatten()
                .map(|u| u.dir.to_string_lossy().into_owned()),
        };
        found.unwrap_or_else(|| format!("~{}", user.unwrap_or_default()))
    }

    pub(crate) fn deeper<T>(
        &mut self,
        cost: u32,
        f: impl FnOnce(&mut Self) -> Expanded<T>,
    ) -> Expanded<T> {
        self.session.enter(cost).map_err(nested)?;
        let out = f(self);
        self.session.leave(cost);
        out
    }

    pub(crate) fn command_subst(&mut self, body: &[ListItem]) -> Expanded<String> {
        self.deeper(SUBST_COST, |e| e.substituted(body))
    }

    fn substituted(&mut self, body: &[ListItem]) -> Expanded<String> {
        if !self.run {
            return Ok(String::new());
        }
        let (status, mut bytes) = match self.file_shorthand(body)? {
            Some(read) => read,
            None => {
                let (endpoint, buffer) = Endpoint::buffer();
                let ctx = self.ctx;
                let status = self.session.scoped(|s| {
                    s.trace_depth += 1;
                    s.options.errexit &= s.options.inherit_errexit;
                    s.fds.set(1, endpoint);
                    let span = detach::list_span(ctx, body);
                    if detach::wants_process(s, ctx, span) {
                        run_apart(s, body, span, ctx);
                    } else {
                        run_list(s, body, ctx);
                    }
                    run_exit_trap(s, ctx.terminal, ctx.registry)
                });
                self.session.note_children(1);
                if let Some(sig) = ending_signal() {
                    return Err(ExpandError {
                        diag: diag(Code::Signal, sig.as_str()),
                        failure: Failure::Ended,
                    });
                }
                let bytes = std::mem::take(
                    &mut *buffer
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner()),
                );
                (status, bytes)
            }
        };
        self.session.last_status = status;
        self.subst_status = Some(status);
        if memchr::memchr(0, &bytes).is_some() {
            bytes.retain(|&b| b != 0);
        }
        let mut text = match String::from_utf8(bytes) {
            Ok(text) => text,
            Err(bad) => String::from_utf8_lossy(bad.as_bytes()).into_owned(),
        };
        text.truncate(text.trim_end_matches('\n').len());
        Ok(text)
    }

    fn file_shorthand(&mut self, body: &[ListItem]) -> Expanded<Option<(Status, Vec<u8>)>> {
        let [item] = body else {
            return Ok(None);
        };
        let [Command::Simple(simple)] = item.pipeline.commands.as_slice() else {
            return Ok(None);
        };
        let ([], [], [redir]) = (
            simple.assignments.as_slice(),
            simple.words.as_slice(),
            simple.redirections.as_slice(),
        ) else {
            return Ok(None);
        };
        if redir.kind != RedirectKind::Read || !redir.touches(0) {
            return Ok(None);
        }
        let name = self.string(&redir.target)?;
        Ok(Some(match std::fs::read(self.session.cwd.join(&name)) {
            Ok(bytes) => (Status::OK, bytes),
            Err(e) if e.kind() == ErrorKind::IsADirectory => (Status::OK, Vec::new()),
            Err(e) => {
                let diag = StructuredDiagnostic::new(
                    Code::Redir,
                    format!("{name}: {e}"),
                    Some(redir.span),
                    None,
                );
                super::pipeline::report(self.session, self.ctx, &diag);
                (Status::FAILURE, Vec::new())
            }
        }))
    }

    fn lookup(&mut self, param: &Param) -> Expanded<Val> {
        if let Param::Element {
            name,
            index: Subscript::Key(word),
        } = param
        {
            let key = self.element_key(name, word);
            let Some(key) = self.readable(key)? else {
                return Ok(Val::Unset);
            };
            return Ok(self
                .element(name.as_str(), &key)
                .map_or(Val::Unset, Val::One));
        }
        let session = &*self.session;
        let positional = || session.vars.positional().to_vec();
        Ok(match param {
            Param::Indirect(inner) => {
                if let Param::Named(name) = &**inner
                    && session.vars.reference(name.as_str()).is_some()
                {
                    return Ok(Val::One(session.vars.resolved(name.as_str()).to_string()));
                }
                return match self.indirect(inner)? {
                    Some(target) => self.lookup(&target),
                    None => Ok(Val::Unset),
                };
            }
            Param::Named(name) => session
                .vars
                .scalar(name.as_str(), &session.options)
                .map_or(Val::Unset, |s| Val::One(s.into_owned())),
            Param::Positional(0) | Param::Special(Special::ShellName) => {
                Val::One(session.vars.script_name().to_string())
            }
            Param::Positional(n) => session
                .vars
                .positional()
                .get(*n as usize - 1)
                .map_or(Val::Unset, |s| Val::One(s.clone())),
            Param::Special(special) => match special {
                Special::Status => Val::One(session.last_status.to_string()),
                Special::ShellPid => Val::One(session.vars.shell_pid().to_string()),
                Special::Count => Val::One(session.vars.positional().len().to_string()),
                Special::All => Val::Many(positional(), false),
                Special::Joined => Val::Many(positional(), true),
                Special::Flags => Val::One(session.flag_string()),
                Special::LastBackground => session
                    .vars
                    .last_background()
                    .map_or(Val::Unset, |pid| Val::One(pid.to_string())),
                Special::ShellName => Val::Unset,
                Special::CurrentCommand => Val::One(current_command(session, self.ctx)),
            },
            Param::Element { name, index } => Val::Many(
                session
                    .vars
                    .get(name.as_str())
                    .map(|v| v.value.values().into_iter().map(str::to_string).collect())
                    .unwrap_or_default(),
                matches!(index, Subscript::Joined),
            ),
        })
    }

    pub(crate) fn element(&self, name: &str, key: &Key) -> Option<String> {
        match (self.session.vars.get(name).map(|v| &v.value), key) {
            (Some(VarValue::Indexed(m)), Key::Index(i)) => m.get(i).cloned(),
            (Some(VarValue::Assoc(m)), Key::Text(k)) => m.get(k).cloned(),
            (Some(VarValue::Scalar(s)), Key::Index(0)) => Some(s.clone()),
            (None, Key::Index(0)) => {
                let text = self.session.vars.scalar(name, &self.session.options);
                text.map(std::borrow::Cow::into_owned)
            }
            _ => None,
        }
    }

    pub(crate) fn is_assoc(&self, name: &Name) -> bool {
        matches!(
            self.session.vars.get(name.as_str()).map(|v| &v.value),
            Some(VarValue::Assoc(_))
        )
    }

    pub(crate) fn element_key(&mut self, name: &Name, index: &Word) -> Expanded<Key> {
        let text = self.string(index)?;
        if self.is_assoc(name) {
            return Ok(Key::Text(text));
        }
        let n = self.arith_text(&text)?;
        self.index_key(name, n)
    }

    pub(crate) fn readable(&mut self, key: Expanded<Key>) -> Expanded<Option<Key>> {
        match key {
            Err(err) if err.diag.code == Code::Subscript && !self.session.options.errexit => {
                super::pipeline::report(self.session, self.ctx, &err.diag);
                Ok(None)
            }
            key => key.map(Some),
        }
    }

    pub(crate) fn index_key(&self, name: &Name, n: i64) -> Expanded<Key> {
        self.session
            .vars
            .resolve_index(name.as_str(), n)
            .map(Key::Index)
            .ok_or_else(|| error(Code::Subscript, format!("{name}: bad array subscript")))
    }

    pub(crate) fn param_text(&mut self, p: &ParamExpansion) -> Expanded<String> {
        let mut out = String::new();
        self.param(p, false, &mut out)?;
        Ok(out)
    }

    fn compile(&mut self, word: &Word, fold: bool) -> Expanded<(String, Matcher)> {
        let text = self.pattern(word)?;
        let extglob = self.session.options.extglob;
        let pat = Matcher::compile(&[(&text, false)], extglob, fold);
        Ok((text, pat))
    }

    fn param(&mut self, p: &ParamExpansion, quoted: bool, out: &mut dyn Out) -> Expanded<()> {
        if let (ParamOp::Get, Param::Named(name)) = (&p.op, &p.param) {
            match self
                .session
                .vars
                .scalar(name.as_str(), &self.session.options)
            {
                Some(text) => {
                    out.text(&text, if quoted { Kind::Quoted } else { Kind::Value });
                    return Ok(());
                }
                None if !self.session.options.nounset => return Ok(()),
                None => {}
            }
        }
        if scalar_param(p) {
            return self.param_value(p, quoted, out);
        }
        self.deeper(PARAM_COST, |e| e.param_value(p, quoted, out))
    }

    fn param_value(&mut self, p: &ParamExpansion, quoted: bool, out: &mut dyn Out) -> Expanded<()> {
        if let Param::Named(name) = &p.param
            && let ParamOp::TrimPrefix { longest, pattern }
            | ParamOp::TrimSuffix { longest, pattern } = &p.op
            && self
                .session
                .vars
                .get_scalar(name.as_str())
                .is_some_and(|v| !v.is_empty())
        {
            let (_, pat) = self.compile(pattern, false)?;
            if let Some(value) = self.session.vars.get_scalar(name.as_str()) {
                let end = match p.op {
                    ParamOp::TrimPrefix { .. } => End::Prefix,
                    _ => End::Suffix,
                };
                let kept = trim_slice(value, &pat, *longest, end);
                out.text(kept, if quoted { Kind::Quoted } else { Kind::Value });
            }
            return Ok(());
        }
        let target = match &p.param {
            Param::Indirect(inner)
                if matches!(p.op, ParamOp::Slice { .. } | ParamOp::Transform(_))
                    && !self.names_reference(inner) =>
            {
                self.indirect(inner)?
            }
            _ => None,
        };
        let val = match (&p.op, target.as_ref().unwrap_or(&p.param)) {
            (ParamOp::Keys, Param::Element { name, index }) => {
                let keys = self.session.vars.get(name.as_str());
                let keys = keys.map(|v| v.value.keys()).unwrap_or_default();
                let joined = matches!(index, Subscript::Joined);
                return self.emit(Val::Many(keys, joined), quoted, out);
            }
            (ParamOp::Prefixed { joined }, Param::Named(prefix)) => {
                let names = self.session.vars.names();
                let names = names.filter(|name| name.starts_with(prefix.as_str()));
                let mut names: Vec<String> = names.map(str::to_string).collect();
                names.sort_unstable();
                return self.emit(Val::Many(names, *joined), quoted, out);
            }
            (ParamOp::Invalid, _) => {
                return Err(bad_subst(p.span));
            }
            (ParamOp::Keys | ParamOp::Prefixed { .. }, _) => {
                return Err(error(Code::Param, "bad substitution"));
            }
            (
                ParamOp::Length,
                Param::Element {
                    name,
                    index: Subscript::All | Subscript::Joined,
                },
            ) => {
                let var = self.session.vars.get(name.as_str());
                let array = |v: &Variable| {
                    v.is_set() && matches!(v.value, VarValue::Indexed(_) | VarValue::Assoc(_))
                };
                if self.session.options.nounset && !var.is_some_and(array) {
                    return Err(ExpandError {
                        failure: Failure::Errexit,
                        ..unbound(name.to_string())
                    });
                }
                let count = var.map_or(0, |v| v.value.count());
                return self.emit(Val::One(count.to_string()), quoted, out);
            }
            (
                ParamOp::Slice { offset, length },
                Param::Element {
                    name,
                    index: index @ (Subscript::All | Subscript::Joined),
                },
            ) => {
                let items = self.array_slice(name, offset, length.as_ref())?;
                return self.emit(
                    Val::Many(items, matches!(index, Subscript::Joined)),
                    quoted,
                    out,
                );
            }
            (
                ParamOp::Slice { offset, length },
                Param::Special(special @ (Special::All | Special::Joined)),
            ) => {
                let items = self.positional_slice(offset, length.as_ref())?;
                return self.emit(
                    Val::Many(items, matches!(special, Special::Joined)),
                    quoted,
                    out,
                );
            }
            (_, param) => self.lookup(param)?,
        };
        if matches!(val, Val::Unset)
            && self.session.options.nounset
            && !matches!(p.op, ParamOp::Default { .. })
        {
            return Err(unbound(param_name(&p.param)));
        }
        let val = match &p.op {
            ParamOp::Get | ParamOp::Keys | ParamOp::Prefixed { .. } | ParamOp::Invalid => val,
            ParamOp::BadTransform if val.is_absent() => val,
            ParamOp::BadTransform => {
                return Err(ExpandError {
                    failure: Failure::Fatal,
                    ..bad_subst(p.span)
                });
            }
            ParamOp::Length => Val::One(
                match &val {
                    Val::Unset => 0,
                    Val::One(s) => s.chars().count(),
                    Val::Many(items, _) => items.len(),
                }
                .to_string(),
            ),
            ParamOp::Default {
                kind,
                null_too,
                word,
            } => {
                let missing = match &val {
                    Val::Unset => true,
                    Val::One(s) => *null_too && s.is_empty(),
                    Val::Many(items, _) => match items.as_slice() {
                        [] => true,
                        [only] => *null_too && only.is_empty(),
                        _ => false,
                    },
                };
                match (kind, missing) {
                    (DefaultKind::Use, true) | (DefaultKind::Alternative, false) => {
                        if quoted {
                            out.mark(Kind::Anchor);
                        }
                        let literal = if quoted { Kind::Quoted } else { Kind::Value };
                        return self.parts_as(&word.parts, quoted, literal, out);
                    }
                    (DefaultKind::Alternative, true) => return Ok(()),
                    (DefaultKind::Assign, true) => {
                        let text = self.string(word)?;
                        if self.run {
                            self.assign_param(&p.param, text.clone())?;
                        }
                        Val::One(text)
                    }
                    (DefaultKind::Error, true) => {
                        let message = self.string(word)?;
                        let message = if message.is_empty() {
                            "parameter null or not set".to_string()
                        } else {
                            message
                        };
                        return Err(ExpandError {
                            diag: diag(Code::Param, format!("{}: {message}", param_name(&p.param))),
                            failure: Failure::Fatal,
                        });
                    }
                    _ => val,
                }
            }
            ParamOp::TrimPrefix { .. } | ParamOp::TrimSuffix { .. } if val.is_null(quoted) => val,
            ParamOp::Replace { .. } | ParamOp::Case { .. } if val.is_absent() => val,
            ParamOp::Slice { .. } if val.is_absent() => val,
            ParamOp::TrimPrefix { longest, pattern } => {
                let (_, pat) = self.compile(pattern, false)?;
                val.map(|v| trim_slice(&v, &pat, *longest, End::Prefix).to_string())
            }
            ParamOp::TrimSuffix { longest, pattern } => {
                let (_, pat) = self.compile(pattern, false)?;
                val.map(|v| trim_slice(&v, &pat, *longest, End::Suffix).to_string())
            }
            ParamOp::Replace {
                mode,
                pattern,
                replacement,
            } => {
                let (text, pat) = self.compile(pattern, self.session.options.nocasematch)?;
                let patsub = self.session.options.patsub_replacement;
                let replacement = if patsub {
                    self.escaped(replacement, "&\\", None)?
                } else {
                    self.string(replacement)?
                };
                val.map(|v| {
                    if text.is_empty() && matches!(mode, ReplaceMode::First | ReplaceMode::All) {
                        v
                    } else {
                        replace(&pat, &v, *mode, &replacement, patsub)
                    }
                })
            }
            ParamOp::Slice { offset, length } => {
                let offset = self.arith(offset)?;
                let length = length.as_ref().map(|l| self.arith(l)).transpose()?;
                match val {
                    Val::One(s) => Val::One(substring(&s, offset, length)?),
                    other => other,
                }
            }
            ParamOp::Case {
                upper,
                all,
                pattern,
            } => {
                let pat = match pattern {
                    Some(word) => {
                        let (text, pat) = self.compile(word, false)?;
                        let quoted = word.parts.iter().any(|part| {
                            matches!(
                                part,
                                WordPart::DoubleQuoted { .. } | WordPart::SingleQuoted { .. }
                            )
                        });
                        (quoted || !text.is_empty()).then_some(pat)
                    }
                    None => None,
                };
                val.map(|s| change_case(s, *upper, *all, pat.as_ref()))
            }
            ParamOp::Transform(how) => {
                let (named, val) = match &p.param {
                    Param::Indirect(inner) if self.names_reference(inner) => {
                        (&**inner, self.referenced(inner, val))
                    }
                    param => (target.as_ref().unwrap_or(param), val),
                };
                self.transform(*how, named, val, quoted)?
            }
        };
        self.emit(val, quoted, out)
    }

    fn transform(
        &mut self,
        how: Transform,
        param: &Param,
        val: Val,
        quoted: bool,
    ) -> Expanded<Val> {
        Ok(match how {
            Transform::Quote => val.map(|s| quote(&s, Quote::Single)),
            Transform::Upper => val.map(|s| change_case(s, true, true, None)),
            Transform::Capital => val.map(|s| change_case(s, true, false, None)),
            Transform::Lower => val.map(|s| change_case(s, false, true, None)),
            Transform::Escape => val.map(|s| ansi_decode(s.as_bytes())),
            Transform::Prompt => match val {
                Val::Unset => Val::Unset,
                Val::One(s) => Val::One(self.prompt(&s)?),
                Val::Many(items, joined) => {
                    let items = items.iter().map(|s| self.prompt(s));
                    Val::Many(items.collect::<Expanded<_>>()?, joined)
                }
            },
            Transform::Assign => self.assignment(param, val, quoted),
            Transform::Attributes => {
                let attributes = match param {
                    Param::Named(name) | Param::Element { name, .. } => {
                        self.session.vars.attributes(name.as_str())
                    }
                    _ => String::new(),
                };
                match val {
                    Val::Many(_, joined)
                        if attributes.is_empty() && matches!(param, Param::Element { .. }) =>
                    {
                        Val::Many(Vec::new(), joined)
                    }
                    Val::Many(items, joined) => Val::Many(vec![attributes; items.len()], joined),
                    _ => Val::One(attributes),
                }
            }
            Transform::Pairs | Transform::Words => {
                let var = match (param, &val) {
                    (Param::Element { name, .. }, Val::Many(..)) => {
                        self.session.vars.get(name.as_str())
                    }
                    _ => None,
                };
                match (var.map(|v| &v.value), val) {
                    (
                        Some(value @ (VarValue::Indexed(_) | VarValue::Assoc(_))),
                        Val::Many(items, joined),
                    ) => Val::Many(
                        if how == Transform::Pairs {
                            pairs(value).into_iter().collect()
                        } else {
                            let keys = value.keys().into_iter();
                            keys.zip(items).flat_map(|(k, v)| [k, v]).collect()
                        },
                        joined,
                    ),
                    (_, val) => val.map(|s| quote(&s, Quote::Single)),
                }
            }
        })
    }

    fn assignment(&self, param: &Param, val: Val, quoted: bool) -> Val {
        let vars = &self.session.vars;
        let apart = quoted && vars.ifs().contains(' ');
        let (name, val) = match (param, val) {
            (Param::Named(name) | Param::Element { name, .. }, val) => {
                (vars.resolved(name.as_str()), val)
            }
            (Param::Special(_), Val::Many(items, joined)) => {
                let mut items: Vec<String> =
                    items.iter().map(|s| quote(s, Quote::Single)).collect();
                if apart && !joined && !items.is_empty() {
                    items.splice(..0, ["set".to_string(), "--".to_string()]);
                } else if let Some(first) = items.first_mut() {
                    first.insert_str(0, "set -- ");
                }
                return Val::Many(items, joined);
            }
            _ => return Val::Unset,
        };
        let attributes = vars.attributes(name);
        let var = vars.get(name);
        let whole = matches!(
            param,
            Param::Element {
                index: Subscript::All | Subscript::Joined,
                ..
            }
        );
        if whole
            && let Some(var) = var
            && matches!(var.value, VarValue::Indexed(_) | VarValue::Assoc(_))
        {
            let rhs = var
                .is_set()
                .then(|| assignment_rhs(&var.value, Quote::Double));
            let rhs = rhs.flatten().map(|rhs| format!("={rhs}"));
            let text = format!("{name}{}", rhs.unwrap_or_default());
            return if apart && !matches!(val, Val::Many(_, true)) {
                Val::Many(
                    vec!["declare".to_string(), format!("-{attributes}"), text],
                    false,
                )
            } else {
                Val::One(format!("declare -{attributes} {text}"))
            };
        }
        let text = match val {
            Val::Unset => None,
            Val::One(text) => Some(text),
            Val::Many(items, joined) => match items.into_iter().next() {
                Some(text) => Some(text),
                None => return Val::Many(Vec::new(), joined),
            },
        };
        let rhs = text.map(|text| format!("={}", quote(&text, Quote::Single)));
        match (attributes.is_empty(), rhs) {
            (true, None) => Val::Unset,
            (true, Some(rhs)) => Val::One(format!("{name}{rhs}")),
            (false, rhs) => Val::One(format!(
                "declare -{attributes} {name}{}",
                rhs.unwrap_or_default()
            )),
        }
    }

    pub(super) fn prompt(&mut self, text: &str) -> Expanded<String> {
        let text = decode_prompt(text, self.session)
            .map_err(|message| StructuredDiagnostic::new(Code::Unsupported, message, None, None))?;
        let word = parse_prompt(&text).map_err(|err| error(Code::BadSubst, err.message))?;
        let held = (self.session.last_status, self.subst_status);
        let mut out = String::new();
        let done = self.parts(&word.parts, true, &mut out);
        (self.session.last_status, self.subst_status) = held;
        done.map(|()| out)
    }

    fn slice_bounds(
        &mut self,
        offset: &Arith,
        length: Option<&Arith>,
    ) -> Expanded<(i64, Option<i64>)> {
        let offset = self.arith(offset)?;
        Ok((offset, length.map(|l| self.arith(l)).transpose()?))
    }

    fn array_slice(
        &mut self,
        name: &Name,
        offset: &Arith,
        length: Option<&Arith>,
    ) -> Expanded<Vec<String>> {
        if self
            .session
            .vars
            .get(name.as_str())
            .is_none_or(|v| v.value.count() == 0)
        {
            return Ok(Vec::new());
        }
        let (offset, length) = self.slice_bounds(offset, length)?;
        let Some(var) = self.session.vars.get(name.as_str()) else {
            return Ok(Vec::new());
        };
        let end = var.value.end() as i64;
        let from = if offset < 0 { end + offset } else { offset };
        match &var.value {
            VarValue::Unset => Ok(Vec::new()),
            VarValue::Scalar(s) => Ok(vec![substring(s, offset, length)?]),
            VarValue::Indexed(_) if from < 0 => Ok(Vec::new()),
            VarValue::Indexed(m) => {
                let items = m.range(from as u64..).map(|(_, text)| text);
                Ok(items.take(limit(length)?).cloned().collect())
            }
            VarValue::Assoc(m) => {
                let skip = if offset < 0 {
                    (m.len() as i64 + offset).max(0)
                } else {
                    (offset - 1).max(0)
                };
                let items = m.values().skip(skip as usize);
                Ok(items.take(limit(length)?).cloned().collect())
            }
        }
    }

    fn positional_slice(
        &mut self,
        offset: &Arith,
        length: Option<&Arith>,
    ) -> Expanded<Vec<String>> {
        let (offset, length) = self.slice_bounds(offset, length)?;
        let args = self.session.vars.positional();
        let from = if offset < 0 {
            args.len() as i64 + 1 + offset
        } else {
            offset
        };
        if from < 0 {
            return Ok(Vec::new());
        }
        let limit = limit(length)?;
        if from == 0 {
            let name = std::iter::once(self.session.vars.script_name().to_string());
            return Ok(name.chain(args.iter().cloned()).take(limit).collect());
        }
        let items = args.iter().skip(from as usize - 1);
        Ok(items.take(limit).cloned().collect())
    }

    fn names_reference(&self, param: &Param) -> bool {
        matches!(param, Param::Named(name) if self.session.vars.reference(name.as_str()).is_some())
    }

    fn referenced(&self, param: &Param, name: Val) -> Val {
        let Param::Named(reference) = param else {
            return name;
        };
        let var = self.session.vars.get(reference.as_str());
        match var.map(|var| &var.value) {
            None | Some(VarValue::Unset) => Val::Unset,
            Some(VarValue::Scalar(_)) => name,
            Some(value) => value
                .first()
                .map_or(Val::Unset, |text| Val::One(text.to_string())),
        }
    }

    fn indirect(&mut self, param: &Param) -> Expanded<Option<Param>> {
        let Val::One(target) = self.lookup(param)? else {
            if let Param::Named(name) | Param::Element { name, .. } = param
                && !self.session.options.nounset
                && self.session.vars.get(name.as_str()).is_none()
            {
                return Err(error(
                    Code::Param,
                    format!("{name}: invalid indirect expansion"),
                ));
            }
            return Ok(None);
        };
        let bad = || error(Code::Param, format!("{target}: invalid indirect expansion"));
        let resolved = if let Some(name) = Name::parse(&target) {
            Param::Named(name)
        } else if let Ok(n) = target.parse::<u32>() {
            Param::Positional(n)
        } else if let Some(special) = ["@", "*", "#", "?", "-", "$", "!"]
            .iter()
            .position(|s| *s == target)
        {
            Param::Special(
                [
                    Special::All,
                    Special::Joined,
                    Special::Count,
                    Special::Status,
                    Special::Flags,
                    Special::ShellPid,
                    Special::LastBackground,
                ][special],
            )
        } else {
            let (name, rest) = target.split_once('[').ok_or_else(bad)?;
            let key = rest.strip_suffix(']').ok_or_else(bad)?;
            let index = match key {
                "@" => Subscript::All,
                "*" => Subscript::Joined,
                text => Subscript::Key(Word {
                    parts: vec![WordPart::Literal {
                        text: text.to_string(),
                        span: Span::empty(0),
                    }],
                    span: Span::empty(0),
                }),
            };
            Param::Element {
                name: Name::parse(name).ok_or_else(bad)?,
                index,
            }
        };
        Ok(Some(resolved))
    }

    fn emit(&mut self, val: Val, quoted: bool, out: &mut dyn Out) -> Expanded<()> {
        let kind = if quoted { Kind::Quoted } else { Kind::Value };
        match val {
            Val::Unset => {}
            Val::One(s) => out.text(&s, kind),
            Val::Many(items, true) if quoted => {
                let sep: String = self.session.vars.ifs().chars().take(1).collect();
                out.text(&items.join(&sep), Kind::Quoted);
            }
            Val::Many(items, joined) => {
                let sep = (joined && !quoted).then(|| self.session.vars.ifs().chars().next());
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        match sep {
                            Some(Some(sep)) => {
                                out.text(sep.encode_utf8(&mut [0; 4]), Kind::Value);
                            }
                            Some(None) => out.mark(Kind::Joint),
                            None => out.mark(Kind::Break),
                        }
                    }
                    if quoted {
                        out.mark(Kind::Anchor);
                    }
                    out.text(item, kind);
                }
            }
        }
        Ok(())
    }

    fn assign_param(&mut self, param: &Param, text: String) -> Expanded<()> {
        match param {
            Param::Named(name) => self.assign_scalar(name, text, false),
            Param::Element {
                name,
                index: Subscript::Key(word),
            } => {
                let key = self.element_key(name, word)?;
                self.session.vars.set_element(name, key, text, false)?;
                Ok(())
            }
            Param::Indirect(_) => Ok(()),
            _ => Err(error(Code::Param, "cannot assign in this way")),
        }
    }

    pub fn assign_scalar(&mut self, name: &Name, text: String, append: bool) -> Expanded<()> {
        if !self.session.vars.is_integer(name.as_str()) {
            if append {
                self.session.vars.append_scalar(name, &text)?;
            } else {
                self.session.vars.set_scalar(name, text)?;
            }
            return Ok(());
        }
        let mut n = self.arith_text(&text)?;
        if append {
            let existing = self
                .session
                .vars
                .scalar(name.as_str(), &self.session.options)
                .map(std::borrow::Cow::into_owned);
            n = n.wrapping_add(match existing {
                Some(text) => self.arith_text(&text)?,
                None => 0,
            });
        }
        self.session.vars.set_scalar(name, n.to_string())?;
        Ok(())
    }

    fn assign_element(
        &mut self,
        name: &Name,
        key: Key,
        text: String,
        append: bool,
    ) -> Expanded<()> {
        let old = match self.session.vars.get(name.as_str()) {
            Some(var) if var.integer => match (&var.value, &key) {
                (VarValue::Indexed(map), Key::Index(at)) => map.get(at).cloned(),
                (VarValue::Assoc(map), Key::Text(at)) => map.get(at).cloned(),
                (VarValue::Scalar(old), Key::Index(0)) => Some(old.clone()),
                _ => None,
            },
            _ => {
                self.session.vars.set_element(name, key, text, append)?;
                return Ok(());
            }
        };
        let mut n = self.arith_text(&text)?;
        if let Some(old) = old.filter(|_| append) {
            n = n.wrapping_add(self.arith_text(&old)?);
        }
        self.session
            .vars
            .set_element(name, key, n.to_string(), false)?;
        Ok(())
    }

    fn element_text(&mut self, name: &Name, text: String) -> Expanded<String> {
        match self.session.vars.get(name.as_str()) {
            Some(var) if var.integer => Ok(self.arith_text(&text)?.to_string()),
            Some(var) => Ok(var.case.apply(text)),
            None => Ok(text),
        }
    }

    pub fn assign_all(&mut self, assignments: &[Assignment]) -> Expanded<Option<Status>> {
        self.subst_status = None;
        for assignment in assignments {
            self.assign(assignment)?;
        }
        Ok(self.subst_status)
    }

    pub fn assign(&mut self, a: &Assignment) -> Expanded<()> {
        let elements = match (&a.index, &a.value) {
            (Some(index), AssignValue::Scalar(word)) => {
                let key = self.element_key(&a.name, index)?;
                let text = self.string(word)?;
                self.trace_assignment(a, Some(&text));
                return self.assign_element(&a.name, key, text, a.append);
            }
            (None, AssignValue::Scalar(word)) => {
                let text = self.string(word)?;
                self.trace_assignment(a, Some(&text));
                return self.assign_scalar(&a.name, text, a.append);
            }
            (_, AssignValue::Array(elements)) => elements,
        };
        let assoc = self.is_assoc(&a.name);
        let mut next = match self.session.vars.get(a.name.as_str()) {
            Some(var) if a.append => var.value.end(),
            _ => 0,
        };
        let mut items = Vec::with_capacity(elements.len());
        for element in elements {
            match &element.key {
                Some(key) if assoc => {
                    let key = self.string(key)?;
                    let text = self.string(&element.value)?;
                    items.push((Key::Text(key), self.element_text(&a.name, text)?));
                }
                None if assoc => {
                    return Err(error(
                        Code::Assign,
                        format!("{}: associative array elements need a key", a.name),
                    ));
                }
                Some(key) => {
                    let text = self.string(key)?;
                    let at = u64::try_from(self.arith_text(&text)?).map_err(|_| {
                        error(Code::Subscript, format!("{}: bad array subscript", a.name))
                    })?;
                    let text = self.string(&element.value)?;
                    items.push((Key::Index(at), self.element_text(&a.name, text)?));
                    next = at + 1;
                }
                None => {
                    for field in self.words(std::slice::from_ref(&element.value))? {
                        items.push((Key::Index(next), self.element_text(&a.name, field)?));
                        next += 1;
                    }
                }
            }
        }
        self.trace_assignment(a, None);
        self.session.vars.put_elements(&a.name, items, a.append)?;
        Ok(())
    }

    #[inline]
    fn trace_assignment(&mut self, a: &Assignment, value: Option<&str>) {
        if self.session.options.xtrace {
            xtrace::assignment(self.session, self.ctx, a, value);
        }
    }
}

fn negative_length() -> ExpandError {
    ExpandError {
        failure: Failure::Line,
        ..error(Code::Param, "substring expression < 0")
    }
}

fn limit(length: Option<i64>) -> Expanded<usize> {
    length.map_or(Ok(usize::MAX), |n| {
        usize::try_from(n).map_err(|_| negative_length())
    })
}

fn substring(s: &str, offset: i64, length: Option<i64>) -> Expanded<String> {
    let len = s.chars().count() as i64;
    let start = if offset < 0 { len + offset } else { offset };
    if !(0..=len).contains(&start) {
        return Ok(String::new());
    }
    let end = match length {
        None => len,
        Some(n) if n < 0 && len + n < start => return Err(negative_length()),
        Some(n) if n < 0 => len + n,
        Some(n) => start.saturating_add(n).min(len),
    };
    Ok(s.chars()
        .skip(start as usize)
        .take((end - start) as usize)
        .collect())
}

pub(crate) struct Field {
    pub syms: Vec<Sym>,
    pub keep: bool,
}

pub(crate) fn split_fields(syms: &[Sym], ifs: &str) -> Vec<Field> {
    let mut fields = Vec::new();
    let mut current = Field {
        syms: Vec::new(),
        keep: false,
    };
    let mut ws_ended_field = false;
    let keeps_empty = ifs.starts_with(|c: char| !c.is_whitespace());
    let flush = |current: &mut Field, fields: &mut Vec<Field>| {
        let fresh = Field {
            syms: Vec::new(),
            keep: false,
        };
        fields.push(std::mem::replace(current, fresh));
    };
    for &sym in syms {
        match sym.kind {
            Kind::Break | Kind::Joint => {
                current.keep |= keeps_empty;
                flush(&mut current, &mut fields);
                ws_ended_field = false;
            }
            Kind::Anchor => current.keep = true,
            Kind::Value if ifs.contains(sym.ch) => {
                if sym.ch.is_whitespace() {
                    if !current.syms.is_empty() || current.keep {
                        flush(&mut current, &mut fields);
                        ws_ended_field = true;
                    }
                } else if ws_ended_field && current.syms.is_empty() && !current.keep {
                    ws_ended_field = false;
                } else {
                    current.keep = true;
                    flush(&mut current, &mut fields);
                }
            }
            _ => {
                ws_ended_field = false;
                current.syms.push(sym);
            }
        }
    }
    if !current.syms.is_empty() || current.keep {
        fields.push(current);
    }
    fields
}

pub(crate) fn iter_default_ifs(value: &str) -> impl Iterator<Item = &str> {
    let bytes = value.as_bytes();
    let mut i = 0;
    std::iter::from_fn(move || {
        while i < bytes.len() && matches!(bytes[i], b' ' | b'\t' | b'\n') {
            i += 1;
        }
        let start = i;
        while i < bytes.len() && !matches!(bytes[i], b' ' | b'\t' | b'\n') {
            i += 1;
        }
        (start < i).then(|| &value[start..i])
    })
}

fn split_value(value: &str, ifs: &str, out: &mut Vec<String>) {
    if ifs == " \t\n" {
        out.extend(iter_default_ifs(value).map(str::to_owned));
        return;
    }
    let mut current = String::new();
    let mut ws_ended_field = false;
    for ch in value.chars() {
        if !ifs.contains(ch) {
            ws_ended_field = false;
            current.push(ch);
        } else if ch.is_whitespace() {
            if !current.is_empty() {
                out.push(std::mem::take(&mut current));
                ws_ended_field = true;
            }
        } else if ws_ended_field && current.is_empty() {
            ws_ended_field = false;
        } else {
            out.push(std::mem::take(&mut current));
        }
    }
    if !current.is_empty() {
        out.push(current);
    }
}

pub fn expand_words_without_effects(
    session: &mut Session,
    words: &[Word],
) -> Result<Vec<String>, String> {
    let ctx = Ctx::new(
        super::sink::Terminal::PLAIN,
        &super::builtin::EMPTY_REGISTRY,
        "",
    );
    let expanded = Expander::without_effects(session, &ctx).words(words);
    session.take_reports();
    match expanded {
        Err(err) if matches!(err.diag.code, Code::Expansion) => Err(err.diag.to_string()),
        other => Ok(other.unwrap_or_default()),
    }
}

#[cfg(test)]
#[path = "../../tests/unit/exec/expand.rs"]
mod tests;
