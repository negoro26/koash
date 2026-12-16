use regex_automata::Input;
use regex_automata::meta::Regex;
use shell_kernel::pattern::Pattern;
use shell_kernel::test_eval::{TestContext, binary, unary};
use shell_kernel::{Session, VarValue};
use shell_syntax::ast::{BinaryTest, Name, TestExpr};
use shell_value::StructuredDiagnostic;
use std::collections::BTreeMap;

use crate::expand::Expander;
use crate::pipeline::{Ctx, Outcome, failure, report};

const REMATCH: &str = "BASH_REMATCH";

fn option_is_set(session: &Session, name: &str) -> bool {
    match name {
        "errexit" => session.errexit,
        "noglob" => session.noglob,
        "nounset" => session.nounset,
        "pipefail" => session.pipefail,
        _ => false,
    }
}

fn set_rematch(session: &mut Session, groups: BTreeMap<u64, String>) {
    if let Some(name) = Name::parse(REMATCH) {
        let _ = session.vars.assign(&name, VarValue::Indexed(groups));
    }
}

fn string(
    session: &mut Session,
    ctx: &Ctx<'_>,
    word: &shell_syntax::ast::Word,
) -> Result<String, Outcome> {
    Expander::new(session, ctx)
        .string(word)
        .map_err(|err| failure(session, ctx, &err, true))
}

fn pattern(
    session: &mut Session,
    ctx: &Ctx<'_>,
    word: &shell_syntax::ast::Word,
) -> Result<String, Outcome> {
    Expander::new(session, ctx)
        .pattern(word)
        .map_err(|err| failure(session, ctx, &err, true))
}

fn number(
    session: &mut Session,
    ctx: &Ctx<'_>,
    word: &shell_syntax::ast::Word,
) -> Result<i64, Outcome> {
    let text = string(session, ctx, word)?;
    Expander::new(session, ctx)
        .arith_text(&text)
        .map_err(|err| failure(session, ctx, &err, false))
}

fn regex_match(
    session: &mut Session,
    ctx: &Ctx<'_>,
    subject: &str,
    source: &str,
) -> Result<bool, Outcome> {
    let regex = Regex::new(source).map_err(|e| {
        let diag = StructuredDiagnostic::new(
            "E_REGEX",
            format!("invalid regular expression `{source}`: {e}"),
            None,
            None,
        );
        report(session, ctx, &diag);
        Outcome::of(2)
    })?;
    let mut captures = regex.create_captures();
    regex.search_captures(&Input::new(subject), &mut captures);
    if !captures.is_match() {
        set_rematch(session, BTreeMap::new());
        return Ok(false);
    }
    let groups = (0..captures.group_len())
        .map(|i| {
            let text = captures
                .get_group(i)
                .map_or("", |span| &subject[span.start..span.end]);
            (i as u64, text.to_string())
        })
        .collect();
    set_rematch(session, groups);
    Ok(true)
}

pub(crate) fn eval(session: &mut Session, ctx: &Ctx<'_>, expr: &TestExpr) -> Result<bool, Outcome> {
    match expr {
        TestExpr::Not(inner) => eval(session, ctx, inner).map(|v| !v),
        TestExpr::And(left, right) => Ok(eval(session, ctx, left)? && eval(session, ctx, right)?),
        TestExpr::Or(left, right) => Ok(eval(session, ctx, left)? || eval(session, ctx, right)?),
        TestExpr::NonEmpty(word) => Ok(!string(session, ctx, word)?.is_empty()),
        TestExpr::Unary(op, word) => {
            let operand = string(session, ctx, word)?;
            let cwd = session.cwd.clone();
            let session = &*session;
            let var_is_set = |name: &str| session.vars.is_set(name);
            let option = |name: &str| option_is_set(session, name);
            let tc = TestContext {
                cwd: &cwd,
                var_is_set: &var_is_set,
                option_is_set: &option,
            };
            Ok(unary(*op, &operand, &tc))
        }
        TestExpr::Binary(
            op @ (BinaryTest::IntEq
            | BinaryTest::IntNe
            | BinaryTest::IntLt
            | BinaryTest::IntLe
            | BinaryTest::IntGt
            | BinaryTest::IntGe),
            left,
            right,
        ) => {
            let (l, r) = (number(session, ctx, left)?, number(session, ctx, right)?);
            Ok(match op {
                BinaryTest::IntEq => l == r,
                BinaryTest::IntNe => l != r,
                BinaryTest::IntLt => l < r,
                BinaryTest::IntLe => l <= r,
                BinaryTest::IntGt => l > r,
                _ => l >= r,
            })
        }
        TestExpr::Binary(op, left, right) => {
            let (l, r) = (string(session, ctx, left)?, string(session, ctx, right)?);
            let cwd = session.cwd.clone();
            let session = &*session;
            let var_is_set = |name: &str| session.vars.is_set(name);
            let option = |name: &str| option_is_set(session, name);
            let tc = TestContext {
                cwd: &cwd,
                var_is_set: &var_is_set,
                option_is_set: &option,
            };
            binary(*op, &l, &r, &tc).map_err(|e| {
                let diag = StructuredDiagnostic::new("E_TEST", format!("{e:?}"), None, None);
                report(session, ctx, &diag);
                Outcome::of(2)
            })
        }
        TestExpr::Match {
            negated,
            subject,
            pattern: word,
        } => {
            let subject = string(session, ctx, subject)?;
            let text = pattern(session, ctx, word)?;
            Ok(Pattern::compile(&[(&text, false)]).matches(&subject) != *negated)
        }
        TestExpr::Regex {
            subject,
            pattern: word,
        } => {
            let subject = string(session, ctx, subject)?;
            let source = Expander::new(session, ctx)
                .regex(word)
                .map_err(|err| failure(session, ctx, &err, true))?;
            regex_match(session, ctx, &subject, &source)
        }
    }
}
