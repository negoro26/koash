use serde::{Deserialize, Serialize};

use crate::span::Span;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Program {
    pub items: Vec<ListItem>,
    pub source: String,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListItem {
    pub pipeline: Pipeline,
    pub op: Option<ListOp>,
    pub span: Span,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ListOp {
    Seq,
    And,
    Or,
    Background,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pipeline {
    pub commands: Vec<Command>,
    pub pipe_both: Vec<bool>,
    pub negated: bool,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum BracketToken {
    Word(Word),
    And,
    Or,
    Not,
    Lt,
    Gt,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Command {
    Simple(SimpleCommand),
    If {
        branches: Vec<(Program, Program)>,
        else_branch: Option<Program>,
        redirections: Vec<Redirection>,
        span: Span,
    },
    For {
        var: String,
        words: Option<Vec<Word>>,
        body: Program,
        redirections: Vec<Redirection>,
        span: Span,
    },
    While {
        until: bool,
        cond: Program,
        body: Program,
        redirections: Vec<Redirection>,
        span: Span,
    },
    Group {
        body: Program,
        redirections: Vec<Redirection>,
        span: Span,
    },
    DoubleBracket {
        tokens: Vec<BracketToken>,
        span: Span,
    },
    FuncDef {
        name: String,
        body: Box<Command>,
        span: Span,
    },
    PosixFallback {
        raw: String,
        span: Span,
    },
}

impl Command {
    pub fn span(&self) -> Span {
        match self {
            Command::Simple(c) => c.span,
            Command::If { span, .. }
            | Command::For { span, .. }
            | Command::While { span, .. }
            | Command::Group { span, .. }
            | Command::DoubleBracket { span, .. }
            | Command::FuncDef { span, .. }
            | Command::PosixFallback { span, .. } => *span,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SimpleCommand {
    pub assignments: Vec<Assignment>,
    pub words: Vec<Word>,
    pub redirections: Vec<Redirection>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Assignment {
    pub name: String,
    pub value: Word,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Word {
    pub parts: Vec<WordPart>,
    pub span: Span,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ParamOp {
    Len,
    Default { colon: bool },
    Alt { colon: bool },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum WordPart {
    Literal {
        text: String,
        span: Span,
    },
    Escaped {
        ch: char,
        span: Span,
    },
    SingleQuoted {
        text: String,
        span: Span,
    },
    DoubleQuoted {
        parts: Vec<WordPart>,
        span: Span,
    },
    Var {
        name: String,
        span: Span,
    },
    ParamExp {
        name: String,
        op: ParamOp,
        word: Option<String>,
        span: Span,
    },
    Arith {
        expr: String,
        span: Span,
    },
    CmdSubst {
        src: String,
        span: Span,
    },
    Tilde {
        span: Span,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Redirection {
    pub kind: RedirectKind,
    pub target: Option<Word>,
    pub span: Span,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RedirectKind {
    Stdin,
    StdoutTrunc,
    StdoutAppend,
    StderrTrunc,
    StderrAppend,
    StderrToStdout,
    StdoutAndStderrTrunc,
}
