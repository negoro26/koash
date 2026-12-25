use std::ops::ControlFlow;

use shell_syntax::ast::{
    Arith, ArithPiece, ArrayElement, AssignValue, Command, CompoundKind, ListItem, Param,
    ParamExpansion, ParamOp, Redirection, SimpleCommand, Subscript, TestExpr, Word, WordPart,
};

pub enum Node<'a> {
    Command(&'a SimpleCommand),
    Redirections(&'a [Redirection]),
}

type Visit<'f, 'a> = &'f mut dyn FnMut(Node<'a>) -> ControlFlow<String>;

pub fn walk_items<'a>(
    items: &'a [ListItem],
    visit: &mut dyn FnMut(Node<'a>) -> ControlFlow<String>,
) -> ControlFlow<String> {
    items.iter().try_for_each(|item| {
        item.pipeline
            .commands
            .iter()
            .try_for_each(|command| command_node(command, visit))
    })
}

pub fn command_node<'a>(command: &'a Command, visit: Visit<'_, 'a>) -> ControlFlow<String> {
    match command {
        Command::Simple(simple) => {
            visit(Node::Command(simple))?;
            for assignment in &simple.assignments {
                if let Some(index) = &assignment.index {
                    word(index, visit)?;
                }
                match &assignment.value {
                    AssignValue::Scalar(value) => word(value, visit)?,
                    AssignValue::Array(elements) => elements_of(elements, visit)?,
                }
            }
            simple.words.iter().try_for_each(|w| word(w, visit))?;
            redirections(&simple.redirections, visit)
        }
        Command::Function(def) => compound(&def.body, visit),
        Command::Compound(c) => compound(c, visit),
    }
}

fn compound<'a>(c: &'a shell_syntax::ast::Compound, visit: Visit<'_, 'a>) -> ControlFlow<String> {
    match &c.kind {
        CompoundKind::Brace(items) | CompoundKind::Subshell(items) => walk_items(items, visit)?,
        CompoundKind::If {
            branches,
            otherwise,
        } => {
            for branch in branches {
                walk_items(&branch.cond, visit)?;
                walk_items(&branch.body, visit)?;
            }
            if let Some(body) = otherwise {
                walk_items(body, visit)?;
            }
        }
        CompoundKind::Loop { cond, body, .. } => {
            walk_items(cond, visit)?;
            walk_items(body, visit)?;
        }
        CompoundKind::For { words, body, .. } | CompoundKind::Select { words, body, .. } => {
            if let Some(words) = words {
                words.iter().try_for_each(|w| word(w, visit))?;
            }
            walk_items(body, visit)?;
        }
        CompoundKind::ArithFor {
            init,
            cond,
            step,
            body,
            ..
        } => {
            for expr in [init, cond, step].into_iter().flatten() {
                arith(expr, visit)?;
            }
            walk_items(body, visit)?;
        }
        CompoundKind::Case { word: w, arms } => {
            word(w, visit)?;
            for arm in arms {
                arm.patterns.iter().try_for_each(|p| word(p, visit))?;
                walk_items(&arm.body, visit)?;
            }
        }
        CompoundKind::Arith(expr) => arith(expr, visit)?,
        CompoundKind::Test(expr) => test(expr, visit)?,
        CompoundKind::Coproc { name, body } => {
            name.iter().try_for_each(|w| word(w, visit))?;
            body.commands
                .iter()
                .try_for_each(|command| command_node(command, visit))?;
        }
    }
    redirections(&c.redirections, visit)
}

fn redirections<'a>(redirs: &'a [Redirection], visit: Visit<'_, 'a>) -> ControlFlow<String> {
    if !redirs.is_empty() {
        visit(Node::Redirections(redirs))?;
    }
    redirs.iter().try_for_each(|r| {
        let index = r.named.as_ref().and_then(|named| named.index.as_ref());
        index.into_iter().try_for_each(|w| word(w, visit))?;
        word(&r.target, visit)
    })
}

fn test<'a>(expr: &'a TestExpr, visit: Visit<'_, 'a>) -> ControlFlow<String> {
    match expr {
        TestExpr::Unary(_, w) | TestExpr::NonEmpty(w) => word(w, visit),
        TestExpr::Binary(_, a, b)
        | TestExpr::Match {
            subject: a,
            pattern: b,
            ..
        }
        | TestExpr::Regex {
            subject: a,
            pattern: b,
        } => {
            word(a, visit)?;
            word(b, visit)
        }
        TestExpr::Not(inner) => test(inner, visit),
        TestExpr::And(terms) | TestExpr::Or(terms) => terms.iter().try_for_each(|t| test(t, visit)),
    }
}

fn elements_of<'a>(elements: &'a [ArrayElement], visit: Visit<'_, 'a>) -> ControlFlow<String> {
    for element in elements {
        if let Some(key) = &element.key {
            word(key, visit)?;
        }
        word(&element.value, visit)?;
    }
    ControlFlow::Continue(())
}

fn word<'a>(w: &'a Word, visit: Visit<'_, 'a>) -> ControlFlow<String> {
    w.parts.iter().try_for_each(|part| part_node(part, visit))
}

fn part_node<'a>(part: &'a WordPart, visit: Visit<'_, 'a>) -> ControlFlow<String> {
    match part {
        WordPart::DoubleQuoted { parts, .. } => parts.iter().try_for_each(|p| part_node(p, visit)),
        WordPart::Param(p) => param(p, visit),
        WordPart::CommandSubst { body, .. } | WordPart::ProcessSubst { body, .. } => {
            walk_items(body, visit)
        }
        WordPart::Arith { expr, .. } => arith(expr, visit),
        WordPart::Array { elements, .. } => elements_of(elements, visit),
        WordPart::Literal { .. }
        | WordPart::Escaped { .. }
        | WordPart::SingleQuoted { .. }
        | WordPart::Tilde { .. } => ControlFlow::Continue(()),
    }
}

fn param<'a>(p: &'a ParamExpansion, visit: Visit<'_, 'a>) -> ControlFlow<String> {
    let param = match &p.param {
        Param::Indirect(inner) => &**inner,
        other => other,
    };
    if let Param::Element {
        index: Subscript::Key(key),
        ..
    } = param
    {
        word(key, visit)?;
    }
    match &p.op {
        ParamOp::Default { word: w, .. } => word(w, visit),
        ParamOp::TrimPrefix { pattern, .. } | ParamOp::TrimSuffix { pattern, .. } => {
            word(pattern, visit)
        }
        ParamOp::Case { pattern, .. } => pattern.iter().try_for_each(|p| word(p, visit)),
        ParamOp::Replace {
            pattern,
            replacement,
            ..
        } => {
            word(pattern, visit)?;
            word(replacement, visit)
        }
        ParamOp::Slice { offset, length } => {
            arith(offset, visit)?;
            length.iter().try_for_each(|l| arith(l, visit))
        }
        ParamOp::Get
        | ParamOp::Length
        | ParamOp::Keys
        | ParamOp::Prefixed { .. }
        | ParamOp::Transform(_)
        | ParamOp::Invalid
        | ParamOp::BadTransform => ControlFlow::Continue(()),
    }
}

fn arith<'a>(expr: &'a Arith, visit: Visit<'_, 'a>) -> ControlFlow<String> {
    match expr {
        Arith::Number(_) | Arith::Var(_) => ControlFlow::Continue(()),
        Arith::Element { index, .. } => word(&index.key, visit),
        Arith::Source(pieces) => pieces.iter().try_for_each(|piece| match piece {
            ArithPiece::Text(w) | ArithPiece::Subscript(w) => word(w, visit),
        }),
        Arith::Param(p) => param(p, visit),
        Arith::CommandSubst(body) => walk_items(body, visit),
        Arith::Expand(w) => word(w, visit),
        Arith::Unary(_, a) => arith(a, visit),
        Arith::Binary(first, rest) => {
            arith(first, visit)?;
            rest.iter()
                .try_for_each(|(_, operand)| arith(operand, visit))
        }
        Arith::Assign { target, value, .. } => {
            arith(target, visit)?;
            arith(value, visit)
        }
        Arith::Step { target, .. } => arith(target, visit),
        Arith::Ternary(arms, other) => {
            for (cond, yes) in arms {
                arith(cond, visit)?;
                arith(yes, visit)?;
            }
            arith(other, visit)
        }
    }
}
