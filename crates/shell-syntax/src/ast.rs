use std::borrow::Borrow;
use std::fmt;

use crate::span::Span;

macro_rules! text_newtype {
    ($name:ident) => {
        impl $name {
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl Borrow<str> for $name {
            fn borrow(&self) -> &str {
                &self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }
    };
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Name(Box<str>);

impl Name {
    pub fn parse(text: &str) -> Option<Self> {
        let mut chars = text.chars();
        let first = chars.next()?;
        let valid = (first == '_' || first.is_ascii_alphabetic())
            && chars.all(|c| c == '_' || c.is_ascii_alphanumeric());
        valid.then(|| Self(text.into()))
    }
}

text_newtype!(Name);

impl TryFrom<String> for Name {
    type Error = String;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        Self::parse(&text).ok_or(text)
    }
}

impl From<Name> for String {
    fn from(name: Name) -> Self {
        name.0.into()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FunctionName(Box<str>);

impl FunctionName {
    pub fn parse(text: &str) -> Option<Self> {
        let valid = !text.is_empty()
            && !text.contains('=')
            && !text
                .chars()
                .any(|c| c.is_whitespace() || "|&;<>()$`\\\"'".contains(c));
        valid.then(|| Self(text.into()))
    }
}

text_newtype!(FunctionName);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Program {
    pub items: Vec<ListItem>,
    pub warnings: Vec<String>,
    pub source: String,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListItem {
    pub pipeline: Pipeline,
    pub op: Option<ListOp>,
    pub span: Span,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListOp {
    Seq,
    And,
    Or,
    Background,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Timing {
    Bash,
    Posix,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pipeline {
    pub commands: Vec<Command>,
    pub negated: bool,
    pub timed: Option<Timing>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    Simple(SimpleCommand),
    Compound(Compound),
    Function(FunctionDef),
}

impl Command {
    pub fn span(&self) -> Span {
        match self {
            Command::Simple(c) => c.span,
            Command::Compound(c) => c.span,
            Command::Function(f) => f.span,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SimpleCommand {
    pub assignments: Vec<Assignment>,
    pub words: Vec<Word>,
    pub redirections: Vec<Redirection>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Assignment {
    pub name: Name,
    pub index: Option<Word>,
    pub value: AssignValue,
    pub append: bool,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AssignValue {
    Scalar(Word),
    Array(Vec<ArrayElement>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArrayElement {
    pub key: Option<Word>,
    pub value: Word,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Compound {
    pub kind: CompoundKind,
    pub redirections: Vec<Redirection>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompoundKind {
    Brace(Vec<ListItem>),
    Subshell(Vec<ListItem>),
    If {
        branches: Vec<CondBranch>,
        otherwise: Option<Vec<ListItem>>,
    },
    Loop {
        until: bool,
        cond: Vec<ListItem>,
        body: Vec<ListItem>,
    },
    For {
        var: Name,
        words: Option<Vec<Word>>,
        body: Vec<ListItem>,
    },
    Select {
        var: Name,
        words: Option<Vec<Word>>,
        body: Vec<ListItem>,
    },
    ArithFor {
        header: Span,
        init: Option<Arith>,
        cond: Option<Arith>,
        step: Option<Arith>,
        body: Vec<ListItem>,
    },
    Case {
        word: Word,
        arms: Vec<CaseArm>,
    },
    Arith(Arith),
    Test(TestExpr),
    Coproc {
        name: Option<Word>,
        body: Box<Pipeline>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CondBranch {
    pub cond: Vec<ListItem>,
    pub body: Vec<ListItem>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaseArm {
    pub patterns: Vec<Word>,
    pub body: Vec<ListItem>,
    pub end: CaseEnd,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaseEnd {
    Break,
    FallThrough,
    TestNext,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FunctionDef {
    pub name: FunctionName,
    pub body: Box<Compound>,
    pub span: Span,
    pub heredocs: Option<Span>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Word {
    pub parts: Vec<WordPart>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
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
    Param(Box<ParamExpansion>),
    Tilde {
        user: Option<String>,
        span: Span,
    },
    CommandSubst {
        body: Vec<ListItem>,
        span: Span,
    },
    Arith {
        expr: Arith,
        span: Span,
    },
    ProcessSubst {
        output: bool,
        body: Vec<ListItem>,
        span: Span,
    },
    Array {
        elements: Vec<ArrayElement>,
        span: Span,
    },
}

impl WordPart {
    pub fn span(&self) -> Span {
        match self {
            WordPart::Literal { span, .. }
            | WordPart::Escaped { span, .. }
            | WordPart::SingleQuoted { span, .. }
            | WordPart::DoubleQuoted { span, .. }
            | WordPart::Tilde { span, .. }
            | WordPart::CommandSubst { span, .. }
            | WordPart::Arith { span, .. }
            | WordPart::ProcessSubst { span, .. }
            | WordPart::Array { span, .. } => *span,
            WordPart::Param(p) => p.span,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParamExpansion {
    pub param: Param,
    pub op: ParamOp,
    pub braced: bool,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Param {
    Named(Name),
    Element { name: Name, index: Subscript },
    Positional(u32),
    Special(Special),
    Indirect(Box<Param>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Subscript {
    All,
    Joined,
    Key(Word),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Special {
    All,
    Joined,
    Count,
    Status,
    Flags,
    ShellPid,
    LastBackground,
    ShellName,
    CurrentCommand,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParamOp {
    Get,
    Length,
    Keys,
    Prefixed {
        joined: bool,
    },
    Default {
        kind: DefaultKind,
        null_too: bool,
        word: Word,
    },
    TrimPrefix {
        longest: bool,
        pattern: Word,
    },
    TrimSuffix {
        longest: bool,
        pattern: Word,
    },
    Replace {
        mode: ReplaceMode,
        pattern: Word,
        replacement: Word,
    },
    Slice {
        offset: Arith,
        length: Option<Arith>,
    },
    Case {
        upper: bool,
        all: bool,
        pattern: Option<Word>,
    },
    Transform(Transform),
    BadTransform,
    Invalid,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transform {
    Quote,
    Upper,
    Capital,
    Lower,
    Escape,
    Prompt,
    Assign,
    Attributes,
    Pairs,
    Words,
}

impl Transform {
    pub fn parse(letter: u8) -> Option<Self> {
        Some(match letter {
            b'Q' => Self::Quote,
            b'U' => Self::Upper,
            b'u' => Self::Capital,
            b'L' => Self::Lower,
            b'E' => Self::Escape,
            b'P' => Self::Prompt,
            b'A' => Self::Assign,
            b'a' => Self::Attributes,
            b'K' => Self::Pairs,
            b'k' => Self::Words,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DefaultKind {
    Use,
    Assign,
    Error,
    Alternative,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReplaceMode {
    First,
    All,
    Prefix,
    Suffix,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Index {
    pub key: Word,
    pub number: Option<Box<Arith>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArithPiece {
    Text(Word),
    Subscript(Word),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Arith {
    Number(i64),
    Var(Name),
    Element {
        name: Name,
        index: Index,
    },
    Param(Box<ParamExpansion>),
    CommandSubst(Vec<ListItem>),
    Expand(Word),
    Source(Vec<ArithPiece>),
    Unary(UnaryOp, Box<Arith>),
    Binary(Box<Arith>, Vec<(BinaryOp, Arith)>),
    Assign {
        op: Option<BinaryOp>,
        target: Box<Arith>,
        value: Box<Arith>,
    },
    Step {
        increment: bool,
        prefix: bool,
        target: Box<Arith>,
    },
    Ternary(Vec<(Arith, Arith)>, Box<Arith>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnaryOp {
    Plus,
    Minus,
    Not,
    BitNot,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinaryOp {
    Comma,
    Or,
    And,
    BitOr,
    BitXor,
    BitAnd,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    Shl,
    Shr,
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Pow,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TestExpr {
    Unary(UnaryTest, Word),
    Binary(BinaryTest, Word, Word),
    Match {
        negated: bool,
        subject: Word,
        pattern: Word,
    },
    Regex {
        subject: Word,
        pattern: Word,
    },
    NonEmpty(Word),
    Not(Box<TestExpr>),
    And(Vec<TestExpr>),
    Or(Vec<TestExpr>),
}

impl Arith {
    pub(crate) fn then(self, op: BinaryOp, operand: Arith) -> Arith {
        match self {
            Arith::Binary(first, mut rest) => {
                rest.push((op, operand));
                Arith::Binary(first, rest)
            }
            first => {
                let mut rest = Vec::with_capacity(2);
                rest.push((op, operand));
                Arith::Binary(Box::new(first), rest)
            }
        }
    }
}

macro_rules! test_ops {
    ($name:ident { $($variant:ident = $spelling:literal),* $(,)? }) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum $name {
            $($variant),*
        }

        impl $name {
            pub fn parse(text: &str) -> Option<Self> {
                match text {
                    $($spelling => Some(Self::$variant),)*
                    _ => None,
                }
            }

            pub fn as_str(self) -> &'static str {
                match self {
                    $(Self::$variant => $spelling),*
                }
            }
        }
    };
}

test_ops!(UnaryTest {
    Exists = "-e",
    ExistsLegacy = "-a",
    Block = "-b",
    Char = "-c",
    Dir = "-d",
    File = "-f",
    SetGid = "-g",
    Symlink = "-h",
    SymlinkL = "-L",
    Sticky = "-k",
    Fifo = "-p",
    Readable = "-r",
    NonEmptyFile = "-s",
    Terminal = "-t",
    SetUid = "-u",
    Writable = "-w",
    Executable = "-x",
    OwnedByGroup = "-G",
    OwnedByUser = "-O",
    Socket = "-S",
    ModifiedSinceRead = "-N",
    Empty = "-z",
    NotEmpty = "-n",
    OptionSet = "-o",
    VarSet = "-v",
    Reference = "-R",
});

test_ops!(BinaryTest {
    StrEq = "=",
    StrEqDouble = "==",
    StrNe = "!=",
    StrLt = "<",
    StrGt = ">",
    IntEq = "-eq",
    IntNe = "-ne",
    IntLt = "-lt",
    IntLe = "-le",
    IntGt = "-gt",
    IntGe = "-ge",
    NewerThan = "-nt",
    OlderThan = "-ot",
    SameFile = "-ef",
});

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Redirection {
    pub fd: Option<u32>,
    pub named: Option<FdVariable>,
    pub kind: RedirectKind,
    pub target: Word,
    pub span: Span,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RedirectKind {
    Read,
    Write,
    Append,
    Clobber,
    ReadWrite,
    DupRead,
    DupWrite,
    WriteBoth,
    AppendBoth,
    HereDoc,
    HereString,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FdVariable {
    pub name: Name,
    pub index: Option<Word>,
}

impl Redirection {
    pub fn touches(&self, fd: u32) -> bool {
        self.named.is_none() && self.fd.unwrap_or_else(|| self.kind.default_fd()) == fd
    }
}

impl RedirectKind {
    pub fn default_fd(self) -> u32 {
        match self {
            Self::Read | Self::ReadWrite | Self::DupRead | Self::HereDoc | Self::HereString => 0,
            Self::Write
            | Self::Append
            | Self::Clobber
            | Self::DupWrite
            | Self::WriteBoth
            | Self::AppendBoth => 1,
        }
    }
}
