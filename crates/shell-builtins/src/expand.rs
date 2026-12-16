use std::fmt::Write as _;

use shell_kernel::pathname::{expand as pathname_expand, has_meta};
use shell_kernel::pattern::Pattern;
use shell_kernel::{Key, Kind, Session, Sym, VarError, VarValue, brace};
use shell_syntax::ast::{
    AssignValue, Assignment, DefaultKind, ListItem, Name, Param, ParamExpansion, ParamOp,
    ReplaceMode, Special, Subscript, Word, WordPart,
};
use shell_value::StructuredDiagnostic;

use crate::pipeline::{Ctx, run_list};

pub(crate) enum Failure {
    Unbound(String),
    Abort,
    Plain,
}

pub(crate) struct ExpandError {
    pub diag: StructuredDiagnostic,
    pub failure: Failure,
}

pub(crate) type Expanded<T> = Result<T, ExpandError>;

pub(crate) fn error(code: &str, message: impl Into<String>) -> ExpandError {
    ExpandError {
        diag: StructuredDiagnostic::new(code, message, None, None),
        failure: Failure::Plain,
    }
}

impl From<StructuredDiagnostic> for ExpandError {
    fn from(diag: StructuredDiagnostic) -> Self {
        Self {
            diag,
            failure: Failure::Plain,
        }
    }
}

fn unsupported(what: &str) -> ExpandError {
    ExpandError {
        diag: StructuredDiagnostic::new(
            "E_UNSUPPORTED",
            format!("{what} is not supported yet"),
            None,
            Some("run it explicitly with `bash -c` if you need it".to_string()),
        ),
        failure: Failure::Plain,
    }
}

impl From<VarError> for ExpandError {
    fn from(err: VarError) -> Self {
        error("E_ASSIGN", err.to_string())
    }
}

pub enum PatternOp<'a> {
    TrimPrefix {
        longest: bool,
    },
    TrimSuffix {
        longest: bool,
    },
    Replace {
        mode: ReplaceMode,
        replacement: &'a str,
    },
}

pub fn pattern_op(
    op: PatternOp<'_>,
    value: &str,
    pattern: &str,
) -> Result<String, StructuredDiagnostic> {
    let pat = Pattern::compile(&[(pattern, false)]);
    Ok(match op {
        PatternOp::TrimPrefix { longest } => match pat.match_prefix(value, longest) {
            Some(end) => value[end..].to_string(),
            None => value.to_string(),
        },
        PatternOp::TrimSuffix { longest } => match pat.match_suffix(value, longest) {
            Some(start) => value[..start].to_string(),
            None => value.to_string(),
        },
        PatternOp::Replace { .. } if pattern.is_empty() => value.to_string(),
        PatternOp::Replace { mode, replacement } => replace(&pat, value, mode, replacement),
    })
}

fn replace(pat: &Pattern, value: &str, mode: ReplaceMode, replacement: &str) -> String {
    match mode {
        ReplaceMode::Prefix => match pat.match_prefix(value, true) {
            Some(end) => format!("{replacement}{}", &value[end..]),
            None => value.to_string(),
        },
        ReplaceMode::Suffix => match pat.match_suffix(value, true) {
            Some(start) => format!("{}{replacement}", &value[..start]),
            None => value.to_string(),
        },
        ReplaceMode::First => match pat.find(value, 0) {
            Some((start, end)) => format!("{}{replacement}{}", &value[..start], &value[end..]),
            None => value.to_string(),
        },
        ReplaceMode::All => {
            let mut out = String::with_capacity(value.len());
            let mut at = 0;
            while at <= value.len() {
                match pat.find(value, at) {
                    Some((start, end)) if end > start => {
                        out.push_str(&value[at..start]);
                        out.push_str(replacement);
                        at = end;
                    }
                    Some((start, _)) => {
                        let Some(c) = value[start..].chars().next() else {
                            break;
                        };
                        out.push_str(&value[at..start + c.len_utf8()]);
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

pub(crate) struct Expander<'a> {
    pub session: &'a mut Session,
    pub ctx: &'a Ctx<'a>,
    run: bool,
    pub(crate) depth: u32,
    subst_status: Option<i32>,
}

fn push_text(out: &mut Vec<Sym>, text: &str, kind: Kind) {
    out.extend(text.chars().map(|ch| Sym { ch, kind }));
}

fn marker(out: &mut Vec<Sym>, kind: Kind) {
    out.push(Sym { ch: '\0', kind });
}

fn sole_list(parts: &[WordPart]) -> bool {
    matches!(
        parts,
        [WordPart::Param(p)] if matches!(
            p.param,
            Param::Special(Special::All) | Param::Element { index: Subscript::All, .. }
        )
    )
}

fn plain_text(parts: &[WordPart], text: &mut String, globbable: bool) -> bool {
    parts.iter().all(|part| match part {
        WordPart::Literal { text: t, .. } => {
            let active = if globbable {
                t.contains(['{', '*', '?', '['])
            } else {
                false
            };
            text.push_str(t);
            !active
        }
        WordPart::SingleQuoted { text: t, .. } => {
            text.push_str(t);
            true
        }
        WordPart::Escaped { ch, .. } => {
            text.push(*ch);
            true
        }
        WordPart::DoubleQuoted { parts, .. } => plain_text(parts, text, false),
        _ => false,
    })
}

impl<'a> Expander<'a> {
    pub fn new(session: &'a mut Session, ctx: &'a Ctx<'a>) -> Self {
        Self {
            session,
            ctx,
            run: true,
            depth: 0,
            subst_status: None,
        }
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

    pub fn command_words(&mut self, words: &[Word]) -> Expanded<(Vec<String>, Option<i32>)> {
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
        if plain_text(&word.parts, &mut text, false) {
            return Ok(text);
        }
        let mut syms = Vec::new();
        self.parts(&word.parts, false, &mut syms)?;
        Ok(syms_to_string(&syms))
    }

    pub fn pattern(&mut self, word: &Word) -> Expanded<String> {
        let mut syms = Vec::new();
        self.parts(&word.parts, false, &mut syms)?;
        let mut text = String::with_capacity(syms.len());
        for sym in &syms {
            match sym.kind {
                Kind::Break => text.push(' '),
                Kind::Anchor => {}
                Kind::Quoted if matches!(sym.ch, '\\' | '*' | '?' | '[' | ']') => {
                    text.push('\\');
                    text.push(sym.ch);
                }
                _ => text.push(sym.ch),
            }
        }
        Ok(text)
    }

    pub fn regex(&mut self, word: &Word) -> Expanded<String> {
        let mut syms = Vec::new();
        self.parts(&word.parts, false, &mut syms)?;
        let mut text = String::with_capacity(syms.len());
        for sym in &syms {
            match sym.kind {
                Kind::Break => text.push(' '),
                Kind::Anchor => {}
                Kind::Quoted if "\\.+*?()|[]{}^$".contains(sym.ch) => {
                    text.push('\\');
                    text.push(sym.ch);
                }
                _ => text.push(sym.ch),
            }
        }
        Ok(text)
    }

    fn field_word(&mut self, word: &Word, out: &mut Vec<String>) -> Expanded<()> {
        let mut text = String::new();
        if plain_text(&word.parts, &mut text, true) {
            out.push(text);
            return Ok(());
        }
        let mut syms = Vec::new();
        self.parts(&word.parts, false, &mut syms)?;
        for braced in brace::expand(&syms) {
            for field in split_fields(&braced, self.session.vars.ifs()) {
                self.push_pathname(field, out);
            }
        }
        Ok(())
    }

    fn push_pathname(&mut self, field: Field, out: &mut Vec<String>) {
        if !self.session.noglob && has_meta(&field.syms) {
            let matches = pathname_expand(&field.syms, &self.session.cwd);
            if !matches.is_empty() {
                out.extend(matches);
                return;
            }
            if self.session.nullglob {
                return;
            }
        }
        let text: String = field.syms.iter().map(|s| s.ch).collect();
        if !text.is_empty() || field.keep {
            out.push(text);
        }
    }

    fn parts(&mut self, parts: &[WordPart], quoted: bool, out: &mut Vec<Sym>) -> Expanded<()> {
        let literal = if quoted { Kind::Quoted } else { Kind::Raw };
        let value = if quoted { Kind::Quoted } else { Kind::Value };
        for part in parts {
            match part {
                WordPart::Literal { text, .. } => push_text(out, text, literal),
                WordPart::Escaped { ch, .. } => out.push(Sym {
                    ch: *ch,
                    kind: Kind::Quoted,
                }),
                WordPart::SingleQuoted { text, .. } => {
                    marker(out, Kind::Anchor);
                    push_text(out, text, Kind::Quoted);
                }
                WordPart::DoubleQuoted { parts, .. } => {
                    if !sole_list(parts) {
                        marker(out, Kind::Anchor);
                    }
                    self.parts(parts, true, out)?;
                }
                WordPart::Param(p) => self.param(p, quoted, out)?,
                WordPart::Tilde { user, .. } => {
                    marker(out, Kind::Anchor);
                    let home = self.tilde(user.as_deref());
                    push_text(out, &home, Kind::Quoted);
                }
                WordPart::CommandSubst { body, .. } => {
                    let text = self.command_subst(body)?;
                    push_text(out, &text, value);
                }
                WordPart::Arith { expr, .. } => {
                    let n = self.arith(expr)?;
                    push_text(out, &n.to_string(), value);
                }
                WordPart::ProcessSubst { .. } => return Err(unsupported("process substitution")),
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
        found.unwrap_or_else(|| match user {
            Some(name) => format!("~{name}"),
            None => "~".to_string(),
        })
    }

    pub(crate) fn command_subst(&mut self, body: &[ListItem]) -> Expanded<String> {
        if !self.run {
            return Ok(String::new());
        }
        let (endpoint, buffer) = shell_kernel::Endpoint::buffer();
        let ctx = self.ctx;
        let before = self.session.last_status;
        let status = self.session.scoped(|s| {
            s.errexit = false;
            s.fds.set(1, endpoint);
            run_list(s, body, ctx);
            s.last_status
        });
        self.session.last_status = before;
        self.subst_status = Some(status);
        let bytes = std::mem::take(
            &mut *buffer
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()),
        );
        let mut text = String::from_utf8_lossy(&bytes).into_owned();
        text.truncate(text.trim_end_matches('\n').len());
        Ok(text)
    }

    fn param_name(param: &Param) -> String {
        match param {
            Param::Named(n) | Param::Element { name: n, .. } => n.to_string(),
            Param::Positional(n) => n.to_string(),
            Param::Special(_) => String::new(),
        }
    }

    fn lookup(&mut self, param: &Param) -> Expanded<Val> {
        let session = &*self.session;
        Ok(match param {
            Param::Named(name) => match session
                .vars
                .get(name.as_str())
                .and_then(|v| v.value.first())
            {
                Some(s) => Val::One(s.to_string()),
                None => Val::Unset,
            },
            Param::Positional(0) | Param::Special(Special::ShellName) => {
                Val::One(session.vars.script_name().to_string())
            }
            Param::Positional(n) => match session.vars.positional().get(*n as usize - 1) {
                Some(s) => Val::One(s.clone()),
                None => Val::Unset,
            },
            Param::Special(special) => match special {
                Special::Status => Val::One(session.last_status.to_string()),
                Special::ShellPid => Val::One(std::process::id().to_string()),
                Special::Count => Val::One(session.vars.positional().len().to_string()),
                Special::All => Val::Many(session.vars.positional().to_vec(), false),
                Special::Joined => Val::Many(session.vars.positional().to_vec(), true),
                Special::Flags => Val::One(self.flags()),
                Special::LastBackground => session
                    .vars
                    .last_background()
                    .map_or(Val::Unset, |pid| Val::One(pid.to_string())),
                Special::ShellName => Val::Unset,
            },
            Param::Element { name, index } => {
                let value = session.vars.get(name.as_str()).map(|v| &v.value);
                match index {
                    Subscript::All | Subscript::Joined => {
                        let items = value
                            .map(|v| v.values().into_iter().map(str::to_string).collect())
                            .unwrap_or_default();
                        Val::Many(items, matches!(index, Subscript::Joined))
                    }
                    Subscript::Key(word) => {
                        let word = word.clone();
                        let key = self.element_key(name, &word)?;
                        self.element(name.as_str(), &key)
                    }
                }
            }
        })
    }

    fn element(&self, name: &str, key: &Key) -> Val {
        let found = match (self.session.vars.get(name).map(|v| &v.value), key) {
            (Some(VarValue::Indexed(m)), Key::Index(i)) => m.get(i),
            (Some(VarValue::Assoc(m)), Key::Text(k)) => m.get(k),
            (Some(VarValue::Scalar(s)), Key::Index(0)) => Some(s),
            _ => None,
        };
        found.map_or(Val::Unset, |s| Val::One(s.clone()))
    }

    fn flags(&self) -> String {
        let s = &*self.session;
        [
            (s.errexit, 'e'),
            (s.noglob, 'f'),
            (s.nounset, 'u'),
            (s.interactive, 'i'),
        ]
        .iter()
        .filter(|(on, _)| *on)
        .map(|(_, c)| *c)
        .collect()
    }

    pub(crate) fn element_key(&mut self, name: &Name, index: &Word) -> Expanded<Key> {
        let text = self.string(index)?;
        if matches!(
            self.session.vars.get(name.as_str()).map(|v| &v.value),
            Some(VarValue::Assoc(_))
        ) {
            return Ok(Key::Text(text));
        }
        let n = self.arith_text(&text)?;
        self.session
            .vars
            .resolve_index(name.as_str(), n)
            .map(Key::Index)
            .ok_or_else(|| error("E_SUBSCRIPT", format!("{name}: bad array subscript")))
    }

    pub(crate) fn param_text(&mut self, p: &ParamExpansion) -> Expanded<String> {
        let mut out = Vec::new();
        self.param(p, false, &mut out)?;
        Ok(syms_to_string(&out))
    }

    fn param(&mut self, p: &ParamExpansion, quoted: bool, out: &mut Vec<Sym>) -> Expanded<()> {
        if let ParamOp::Indirect = p.op {
            let val = self.indirect(&p.param)?;
            return self.emit(val, quoted, out);
        }
        if let ParamOp::Keys = p.op {
            let Param::Element { name, .. } = &p.param else {
                return Err(error("E_PARAM", "bad substitution"));
            };
            let keys = self
                .session
                .vars
                .get(name.as_str())
                .map(|v| v.value.keys())
                .unwrap_or_default();
            return self.emit(Val::Many(keys, false), quoted, out);
        }
        let val = self.lookup(&p.param)?;
        let defaulting = matches!(p.op, ParamOp::Default { .. });
        if matches!(val, Val::Unset)
            && self.session.nounset
            && !defaulting
            && !matches!(p.param, Param::Special(_))
        {
            return Err(ExpandError {
                diag: StructuredDiagnostic::new(
                    "E_UNBOUND",
                    format!("{}: unbound variable", Self::param_name(&p.param)),
                    None,
                    None,
                ),
                failure: Failure::Unbound(Self::param_name(&p.param)),
            });
        }
        match &p.op {
            ParamOp::Get | ParamOp::Indirect | ParamOp::Keys => self.emit(val, quoted, out),
            ParamOp::Length => {
                let n = match &val {
                    Val::Unset => 0,
                    Val::One(s) if matches!(p.param, Param::Special(Special::Count)) => {
                        s.chars().count()
                    }
                    Val::One(s) => s.chars().count(),
                    Val::Many(items, _) => items.len(),
                };
                self.emit(Val::One(n.to_string()), quoted, out)
            }
            ParamOp::Default {
                kind,
                null_too,
                word,
            } => {
                let missing = match &val {
                    Val::Unset => true,
                    Val::One(s) => *null_too && s.is_empty(),
                    Val::Many(items, _) => items.is_empty(),
                };
                match (kind, missing) {
                    (DefaultKind::Use, true) | (DefaultKind::Alternative, false) => {
                        self.parts(&word.parts, quoted, out)
                    }
                    (DefaultKind::Use, false) => self.emit(val, quoted, out),
                    (DefaultKind::Alternative, true) => Ok(()),
                    (DefaultKind::Assign, false) => self.emit(val, quoted, out),
                    (DefaultKind::Assign, true) => {
                        let text = self.string(word)?;
                        if self.run {
                            self.assign_param(&p.param, text.clone())?;
                        }
                        self.emit(Val::One(text), quoted, out)
                    }
                    (DefaultKind::Error, false) => self.emit(val, quoted, out),
                    (DefaultKind::Error, true) => {
                        let message = self.string(word)?;
                        let message = if message.is_empty() {
                            "parameter null or not set".to_string()
                        } else {
                            message
                        };
                        Err(ExpandError {
                            diag: StructuredDiagnostic::new(
                                "E_PARAM",
                                format!("{}: {message}", Self::param_name(&p.param)),
                                None,
                                None,
                            ),
                            failure: Failure::Abort,
                        })
                    }
                }
            }
            ParamOp::TrimPrefix { longest, pattern } => {
                self.map_items(val, quoted, out, pattern, |v, pat| {
                    pattern_op(PatternOp::TrimPrefix { longest: *longest }, v, pat)
                        .map_err(ExpandError::from)
                })
            }
            ParamOp::TrimSuffix { longest, pattern } => {
                self.map_items(val, quoted, out, pattern, |v, pat| {
                    pattern_op(PatternOp::TrimSuffix { longest: *longest }, v, pat)
                        .map_err(ExpandError::from)
                })
            }
            ParamOp::Replace {
                mode,
                pattern,
                replacement,
            } => {
                let replacement = self.string(replacement)?;
                self.map_items(val, quoted, out, pattern, |v, pat| {
                    pattern_op(
                        PatternOp::Replace {
                            mode: *mode,
                            replacement: &replacement,
                        },
                        v,
                        pat,
                    )
                    .map_err(ExpandError::from)
                })
            }
            ParamOp::Slice { offset, length } => {
                let offset = self.arith(offset)?;
                let length = length.as_ref().map(|l| self.arith(l)).transpose()?;
                let sliced = self.slice(&p.param, val, offset, length)?;
                self.emit(sliced, quoted, out)
            }
            ParamOp::Case { upper, all } => {
                let val = map_val(val, |s| change_case(s, *upper, *all));
                self.emit(val, quoted, out)
            }
            ParamOp::Quote => {
                let val = map_val(val, |s| shell_quote(&s));
                self.emit(val, quoted, out)
            }
        }
    }

    fn map_items(
        &mut self,
        val: Val,
        quoted: bool,
        out: &mut Vec<Sym>,
        pattern: &Word,
        apply: impl Fn(&str, &str) -> Expanded<String>,
    ) -> Expanded<()> {
        let pattern = self.pattern(pattern)?;
        let mapped = match val {
            Val::Unset => Val::Unset,
            Val::One(s) => Val::One(apply(&s, &pattern)?),
            Val::Many(items, joined) => Val::Many(
                items
                    .iter()
                    .map(|s| apply(s, &pattern))
                    .collect::<Expanded<Vec<_>>>()?,
                joined,
            ),
        };
        self.emit(mapped, quoted, out)
    }

    fn slice(&self, param: &Param, val: Val, offset: i64, length: Option<i64>) -> Expanded<Val> {
        let negative = || error("E_PARAM", "substring expression < 0");
        match val {
            Val::Unset => Ok(Val::Unset),
            Val::One(s) => {
                let chars: Vec<char> = s.chars().collect();
                let len = chars.len() as i64;
                let start = if offset < 0 { len + offset } else { offset };
                if start < 0 || start > len {
                    return Ok(Val::One(String::new()));
                }
                let end = match length {
                    None => len,
                    Some(n) if n < 0 => {
                        let end = len + n;
                        if end < start {
                            return Err(negative());
                        }
                        end
                    }
                    Some(n) => (start + n).min(len),
                };
                Ok(Val::One(
                    chars[start as usize..end as usize].iter().collect(),
                ))
            }
            Val::Many(items, joined) => {
                let items = match param {
                    Param::Special(_) => {
                        let mut all = items;
                        if offset == 0 {
                            all.insert(0, self.session.vars.script_name().to_string());
                            all
                        } else {
                            let start = if offset < 0 {
                                all.len() as i64 + offset + 1
                            } else {
                                offset
                            };
                            if start < 1 {
                                return Ok(Val::Many(Vec::new(), joined));
                            }
                            all.into_iter().skip(start as usize - 1).collect()
                        }
                    }
                    _ => {
                        let skip = if offset < 0 {
                            (items.len() as i64 + offset).max(0)
                        } else {
                            offset
                        };
                        items.into_iter().skip(skip as usize).collect()
                    }
                };
                let items = match length {
                    None => items,
                    Some(n) if n < 0 => return Err(negative()),
                    Some(n) => items.into_iter().take(n as usize).collect(),
                };
                Ok(Val::Many(items, joined))
            }
        }
    }

    fn indirect(&mut self, param: &Param) -> Expanded<Val> {
        let Val::One(target) = self.lookup(param)? else {
            return Ok(Val::Unset);
        };
        let bad = || error("E_PARAM", format!("{target}: invalid indirect expansion"));
        if let Some(name) = Name::parse(&target) {
            return self.lookup(&Param::Named(name));
        }
        if let Ok(n) = target.parse::<u32>() {
            return self.lookup(&Param::Positional(n));
        }
        let special = match target.as_str() {
            "@" => Special::All,
            "*" => Special::Joined,
            "#" => Special::Count,
            "?" => Special::Status,
            "-" => Special::Flags,
            "$" => Special::ShellPid,
            "!" => Special::LastBackground,
            _ => {
                let (name, rest) = target.split_once('[').ok_or_else(bad)?;
                let key = rest.strip_suffix(']').ok_or_else(bad)?;
                let name = Name::parse(name).ok_or_else(bad)?;
                let index = match key {
                    "@" => Subscript::All,
                    "*" => Subscript::Joined,
                    text => Subscript::Key(Word {
                        parts: vec![WordPart::Literal {
                            text: text.to_string(),
                            span: shell_syntax::Span::empty(0),
                        }],
                        span: shell_syntax::Span::empty(0),
                    }),
                };
                return self.lookup(&Param::Element { name, index });
            }
        };
        self.lookup(&Param::Special(special))
    }

    fn emit(&mut self, val: Val, quoted: bool, out: &mut Vec<Sym>) -> Expanded<()> {
        let kind = if quoted { Kind::Quoted } else { Kind::Value };
        match val {
            Val::Unset => {}
            Val::One(s) => push_text(out, &s, kind),
            Val::Many(items, true) if quoted => {
                let ifs = self.session.vars.ifs();
                let sep = ifs.chars().next().map(String::from).unwrap_or_default();
                push_text(out, &items.join(&sep), Kind::Quoted);
            }
            Val::Many(items, _) => {
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        marker(out, Kind::Break);
                    }
                    if quoted {
                        marker(out, Kind::Anchor);
                    }
                    push_text(out, item, kind);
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
            _ => Err(error("E_PARAM", "cannot assign in this way")),
        }
    }

    pub(crate) fn assign_scalar(
        &mut self,
        name: &Name,
        text: String,
        append: bool,
    ) -> Expanded<()> {
        let integer = self
            .session
            .vars
            .get(name.as_str())
            .is_some_and(|v| v.integer);
        if integer {
            let mut n = self.arith_text(&text)?;
            if append {
                let existing = self
                    .session
                    .vars
                    .get_scalar(name.as_str())
                    .map(str::to_string);
                let current = match existing {
                    Some(text) => self.arith_text(&text)?,
                    None => 0,
                };
                n = current.wrapping_add(n);
            }
            self.session.vars.set_scalar(name, n.to_string())?;
        } else if append {
            self.session.vars.append_scalar(name, &text)?;
        } else {
            self.session.vars.set_scalar(name, text)?;
        }
        Ok(())
    }

    pub fn assign_all(&mut self, assignments: &[Assignment]) -> Expanded<Option<i32>> {
        self.subst_status = None;
        for assignment in assignments {
            self.assign(assignment)?;
        }
        Ok(self.subst_status)
    }

    pub fn assign(&mut self, a: &Assignment) -> Expanded<()> {
        match (&a.index, &a.value) {
            (Some(index), AssignValue::Scalar(word)) => {
                let key = self.element_key(&a.name, index)?;
                let text = self.string(word)?;
                self.session
                    .vars
                    .set_element(&a.name, key, text, a.append)?;
                Ok(())
            }
            (None, AssignValue::Scalar(word)) => {
                let text = self.string(word)?;
                self.assign_scalar(&a.name, text, a.append)
            }
            (_, AssignValue::Array(elements)) => {
                let existing = self
                    .session
                    .vars
                    .get(a.name.as_str())
                    .map(|v| v.value.clone());
                let assoc = matches!(existing, Some(VarValue::Assoc(_)));
                let mut value = match (a.append, existing) {
                    (true, Some(v @ (VarValue::Indexed(_) | VarValue::Assoc(_)))) => v,
                    (true, Some(VarValue::Scalar(s))) => {
                        VarValue::Indexed([(0, s)].into_iter().collect())
                    }
                    _ if assoc => VarValue::Assoc(Default::default()),
                    _ => VarValue::Indexed(Default::default()),
                };
                let mut next = match &value {
                    VarValue::Indexed(m) => m.keys().next_back().map_or(0, |k| k + 1),
                    _ => 0,
                };
                for element in elements {
                    match (&mut value, &element.key) {
                        (VarValue::Assoc(map), Some(key)) => {
                            let key = self.string(key)?;
                            map.insert(key, self.string(&element.value)?);
                        }
                        (VarValue::Assoc(_), None) => {
                            return Err(error(
                                "E_ASSIGN",
                                format!("{}: associative array elements need a key", a.name),
                            ));
                        }
                        (VarValue::Indexed(map), Some(key)) => {
                            let text = self.string(key)?;
                            let at = self.arith_text(&text)?;
                            let at = u64::try_from(at).map_err(|_| {
                                error("E_SUBSCRIPT", format!("{}: bad array subscript", a.name))
                            })?;
                            map.insert(at, self.string(&element.value)?);
                            next = at + 1;
                        }
                        (VarValue::Indexed(_), None) => {
                            for field in self.words(std::slice::from_ref(&element.value))? {
                                if let VarValue::Indexed(map) = &mut value {
                                    map.insert(next, field);
                                    next += 1;
                                }
                            }
                        }
                        _ => {}
                    }
                }
                self.session.vars.assign(&a.name, value)?;
                Ok(())
            }
        }
    }
}

fn map_val(val: Val, f: impl Fn(String) -> String) -> Val {
    match val {
        Val::Unset => Val::Unset,
        Val::One(s) => Val::One(f(s)),
        Val::Many(items, joined) => Val::Many(items.into_iter().map(f).collect(), joined),
    }
}

fn change_case(s: String, upper: bool, all: bool) -> String {
    let convert = |c: char| -> String {
        if upper {
            c.to_uppercase().collect()
        } else {
            c.to_lowercase().collect()
        }
    };
    if all {
        return s.chars().map(convert).collect();
    }
    let mut chars = s.chars();
    match chars.next() {
        Some(first) => convert(first) + chars.as_str(),
        None => s,
    }
}

pub(crate) fn shell_quote(s: &str) -> String {
    if !s.chars().any(|c| c.is_control()) {
        return format!("'{}'", s.replace('\'', "'\\''"));
    }
    let mut out = String::from("$'");
    for c in s.chars() {
        match c {
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\\' => out.push_str("\\\\"),
            '\'' => out.push_str("\\'"),
            c if c.is_control() => {
                let _ = write!(out, "\\x{:02x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('\'');
    out
}

fn syms_to_string(syms: &[Sym]) -> String {
    syms.iter()
        .filter_map(|s| match s.kind {
            Kind::Anchor => None,
            Kind::Break => Some(' '),
            _ => Some(s.ch),
        })
        .collect()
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
    let flush = |current: &mut Field, fields: &mut Vec<Field>| {
        fields.push(std::mem::replace(
            current,
            Field {
                syms: Vec::new(),
                keep: false,
            },
        ));
    };
    for &sym in syms {
        match sym.kind {
            Kind::Break => {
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

pub fn expand_words_without_effects(session: &mut Session, words: &[Word]) -> Vec<String> {
    let ctx = Ctx::new(shell_surface::SurfaceMode::Plain, "");
    let expanded = Expander::without_effects(session, &ctx)
        .words(words)
        .unwrap_or_default();
    session.take_reports();
    expanded
}
