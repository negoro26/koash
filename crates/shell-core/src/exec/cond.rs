use std::cell::RefCell;
use std::collections::BTreeMap;

use crate::sys::pattern::Matcher;
use crate::sys::test_eval::{TestContext, binary, unary};
use crate::value::{Code, Status};
use crate::{Key, Session, VarValue};
use regex_automata::Input;
use regex_automata::meta::Regex;
use rustc_hash::FxHashMap;
use shell_syntax::ast::{BinaryTest, Name, TestExpr, UnaryTest, Word};

use super::arith::plain;
use super::diagnostics::diag;
use super::expand::nested;
use super::pipeline::{Ctx, Outcome, Run, expand, failure, report};

pub fn regex_error(written: &str, message: &str) -> String {
    let reason = message
        .rsplit_once("\nerror: ")
        .map_or(message, |(_, reason)| reason);
    format!("invalid regular expression `{written}`: {reason}")
}

pub fn with_context<R>(session: &Session, f: impl FnOnce(&TestContext) -> R) -> R {
    let var_is_set = |name: &str| session.vars.is_set(name);
    let is_reference = |name: &str| session.vars.reference(name).is_some();
    let option = |name: &str| session.options.is_set_named(name);
    f(&TestContext {
        cwd: &session.cwd,
        var_is_set: &var_is_set,
        is_reference: &is_reference,
        option_is_set: &option,
    })
}

fn set_rematch(session: &mut Session, groups: BTreeMap<u64, String>) {
    if let Some(name) = Name::parse("BASH_REMATCH") {
        let _ = session.vars.assign(&name, VarValue::Indexed(groups));
    }
}

fn string(session: &mut Session, ctx: &Ctx<'_>, word: &Word) -> Run<String> {
    expand(session, ctx, true, |e| e.string(word))
}

fn number(session: &mut Session, ctx: &Ctx<'_>, text: &str) -> Run<i64> {
    expand(session, ctx, true, |e| e.arith_text(text).map_err(plain))
}

fn failed(session: &Session, ctx: &Ctx<'_>, code: Code, message: String) -> Outcome {
    report(session, ctx, &diag(code, message));
    Outcome::of(Status::USAGE)
}

fn subscripted_is_set(session: &mut Session, ctx: &Ctx<'_>, operand: &str) -> Run<Option<bool>> {
    let Some((name, subscript)) = operand.strip_suffix(']').and_then(|o| o.split_once('[')) else {
        return Ok(None);
    };
    let Some(name) = Name::parse(name) else {
        return Ok(None);
    };
    if matches!(subscript, "@" | "*") {
        let populated = session
            .vars
            .get(name.as_str())
            .is_some_and(|v| v.value.count() > 0);
        return Ok(Some(populated));
    }
    expand(session, ctx, true, |e| {
        let key = if e.is_assoc(&name) {
            Key::Text(subscript.to_string())
        } else {
            let n = e.arith_text(subscript)?;
            match e.index_key(&name, n) {
                Ok(key) => key,
                Err(_) => return Ok(Some(false)),
            }
        };
        Ok(Some(e.element(name.as_str(), &key).is_some()))
    })
}

const REGEX_CACHE: usize = 64;

thread_local! {
    static REGEXES: RefCell<FxHashMap<String, Regex>> = RefCell::default();
}

fn compiled(source: &str, fold: bool) -> Result<Regex, String> {
    let key = if fold {
        format!("(?i){source}")
    } else {
        source.to_string()
    };
    REGEXES.with_borrow_mut(|cache| {
        if let Some(regex) = cache.get(&key) {
            return Ok(regex.clone());
        }
        let regex = Regex::new(&key).map_err(|e| {
            e.syntax_error()
                .map_or_else(|| e.to_string(), ToString::to_string)
        })?;
        if cache.len() >= REGEX_CACHE {
            cache.clear();
        }
        cache.insert(key, regex.clone());
        Ok(regex)
    })
}

fn regex_match(
    session: &mut Session,
    ctx: &Ctx<'_>,
    subject: &str,
    (source, written): &(String, String),
) -> Run<bool> {
    let regex = compiled(source, session.options.nocasematch)
        .map_err(|e| failed(session, ctx, Code::Regex, regex_error(written, &e)))?;
    let mut captures = regex.create_captures();
    regex.search_captures(&Input::new(subject), &mut captures);
    let groups = if captures.is_match() {
        (0..captures.group_len())
            .map(|i| {
                let span = captures.get_group(i);
                (
                    i as u64,
                    span.map_or("", |s| &subject[s.start..s.end]).to_string(),
                )
            })
            .collect()
    } else {
        BTreeMap::new()
    };
    set_rematch(session, groups);
    Ok(captures.is_match())
}

pub(crate) fn eval(session: &mut Session, ctx: &Ctx<'_>, expr: &TestExpr) -> Run<bool> {
    session
        .enter(1)
        .map_err(|diag| failure(session, ctx, &nested(diag), true))?;
    let value = evaluate(session, ctx, expr);
    session.leave(1);
    value
}

fn evaluate(session: &mut Session, ctx: &Ctx<'_>, expr: &TestExpr) -> Run<bool> {
    match expr {
        TestExpr::Not(inner) => eval(session, ctx, inner).map(|v| !v),
        TestExpr::And(terms) => {
            for term in terms {
                if !eval(session, ctx, term)? {
                    return Ok(false);
                }
            }
            Ok(true)
        }
        TestExpr::Or(terms) => {
            for term in terms {
                if eval(session, ctx, term)? {
                    return Ok(true);
                }
            }
            Ok(false)
        }
        TestExpr::NonEmpty(word) => Ok(!string(session, ctx, word)?.is_empty()),
        TestExpr::Unary(op, word) => {
            let operand = string(session, ctx, word)?;
            if *op == UnaryTest::VarSet
                && let Some(set) = subscripted_is_set(session, ctx, &operand)?
            {
                return Ok(set);
            }
            Ok(with_context(session, |tc| unary(*op, &operand, tc)))
        }
        TestExpr::Binary(op, left, right) => {
            use BinaryTest::{IntEq, IntGe, IntGt, IntLe, IntLt, IntNe};
            if matches!(op, IntEq | IntNe | IntLt | IntLe | IntGt | IntGe) {
                let (l, r) = (string(session, ctx, left)?, string(session, ctx, right)?);
                let (l, r) = (number(session, ctx, &l)?, number(session, ctx, &r)?);
                return Ok(match op {
                    IntEq => l == r,
                    IntNe => l != r,
                    IntLt => l < r,
                    IntLe => l <= r,
                    IntGt => l > r,
                    _ => l >= r,
                });
            }
            let (l, r) = (string(session, ctx, left)?, string(session, ctx, right)?);
            with_context(session, |tc| binary(*op, &l, &r, tc))
                .map_err(|e| failed(session, ctx, Code::Test, format!("{e:?}")))
        }
        TestExpr::Match {
            negated,
            subject,
            pattern,
        } => {
            let subject = string(session, ctx, subject)?;
            let text = expand(session, ctx, true, |e| e.pattern(pattern))?;
            let fold = session.options.nocasematch;
            let twice = Matcher::compile(&[(&text, false)], true, fold).matches(&subject);
            Ok((Matcher::compile(&[(&text, false)], true, fold).matches(&subject) && twice) != *negated)
        }
        TestExpr::Regex { subject, pattern } => {
            let subject = string(session, ctx, subject)?;
            let source = expand(session, ctx, true, |e| e.regex(pattern))?;
            regex_match(session, ctx, &subject, &source)
        }
    }
}
