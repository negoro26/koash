use std::fs;
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use nix::unistd::{AccessFlags, access, isatty};
use shell_syntax::ast::{BinaryTest, UnaryTest};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TestError {
    IntegerExpected(String),
    TooManyArguments,
    MissingArgument(String),
    UnknownOperator(String),
}

pub struct TestContext<'a> {
    pub cwd: &'a Path,
    pub var_is_set: &'a dyn Fn(&str) -> bool,
    pub is_reference: &'a dyn Fn(&str) -> bool,
    pub option_is_set: &'a dyn Fn(&str) -> bool,
}

fn resolve(ctx: &TestContext, operand: &str) -> Option<PathBuf> {
    (!operand.is_empty()).then(|| ctx.cwd.join(operand))
}

fn file_meta(ctx: &TestContext, operand: &str, follow: bool) -> Option<fs::Metadata> {
    let path = resolve(ctx, operand)?;
    if follow {
        fs::metadata(&path).ok()
    } else {
        fs::symlink_metadata(&path).ok()
    }
}

fn meta_is(ctx: &TestContext, operand: &str, pred: impl FnOnce(fs::Metadata) -> bool) -> bool {
    file_meta(ctx, operand, true).is_some_and(pred)
}

fn file_mtime(ctx: &TestContext, operand: &str) -> Option<SystemTime> {
    file_meta(ctx, operand, true)?.modified().ok()
}

fn accessible(ctx: &TestContext, operand: &str, flags: AccessFlags) -> bool {
    resolve(ctx, operand).is_some_and(|path| access(&path, flags).is_ok())
}

pub fn unary(op: UnaryTest, operand: &str, ctx: &TestContext) -> bool {
    let mode = |bits: u32| meta_is(ctx, operand, |m| m.mode() & bits != 0);
    let kind = |pred: fn(&fs::FileType) -> bool| meta_is(ctx, operand, |m| pred(&m.file_type()));
    match op {
        UnaryTest::Exists | UnaryTest::ExistsLegacy => file_meta(ctx, operand, true).is_some(),
        UnaryTest::Block => kind(FileTypeExt::is_block_device),
        UnaryTest::Char => kind(FileTypeExt::is_char_device),
        UnaryTest::Dir => kind(fs::FileType::is_dir),
        UnaryTest::File => kind(fs::FileType::is_file),
        UnaryTest::Fifo => kind(FileTypeExt::is_fifo),
        UnaryTest::Socket => kind(FileTypeExt::is_socket),
        UnaryTest::SetGid => mode(0o2000),
        UnaryTest::Sticky => mode(0o1000),
        UnaryTest::SetUid => mode(0o4000),
        UnaryTest::Symlink | UnaryTest::SymlinkL => {
            file_meta(ctx, operand, false).is_some_and(|m| m.is_symlink())
        }
        UnaryTest::Readable => accessible(ctx, operand, AccessFlags::R_OK),
        UnaryTest::Writable => accessible(ctx, operand, AccessFlags::W_OK),
        UnaryTest::Executable => accessible(ctx, operand, AccessFlags::X_OK),
        UnaryTest::NonEmptyFile => meta_is(ctx, operand, |m| m.len() > 0),
        UnaryTest::Terminal => operand
            .trim()
            .parse::<i32>()
            .is_ok_and(|fd| isatty(fd).unwrap_or(false)),
        UnaryTest::OwnedByGroup => {
            let gid = nix::unistd::getegid().as_raw();
            meta_is(ctx, operand, move |m| m.gid() == gid)
        }
        UnaryTest::OwnedByUser => {
            let uid = nix::unistd::geteuid().as_raw();
            meta_is(ctx, operand, move |m| m.uid() == uid)
        }
        UnaryTest::ModifiedSinceRead => file_meta(ctx, operand, true)
            .and_then(|m| m.accessed().ok().zip(m.modified().ok()))
            .is_some_and(|(read, modified)| read < modified),
        UnaryTest::Empty => operand.is_empty(),
        UnaryTest::NotEmpty => !operand.is_empty(),
        UnaryTest::OptionSet => (ctx.option_is_set)(operand),
        UnaryTest::Reference => (ctx.is_reference)(operand),
        UnaryTest::VarSet => (ctx.var_is_set)(operand),
    }
}

pub fn binary(op: BinaryTest, lhs: &str, rhs: &str, ctx: &TestContext) -> Result<bool, TestError> {
    let int = |text: &str| {
        text.trim()
            .parse::<i64>()
            .map_err(|_| TestError::IntegerExpected(text.to_string()))
    };
    let mtimes = || (file_mtime(ctx, lhs), file_mtime(ctx, rhs));
    Ok(match op {
        BinaryTest::StrEq | BinaryTest::StrEqDouble => lhs == rhs,
        BinaryTest::StrNe => lhs != rhs,
        BinaryTest::StrLt => lhs.as_bytes() < rhs.as_bytes(),
        BinaryTest::StrGt => lhs.as_bytes() > rhs.as_bytes(),
        BinaryTest::NewerThan => {
            let (left, right) = mtimes();
            left > right && left.is_some()
        }
        BinaryTest::OlderThan => {
            let (left, right) = mtimes();
            left < right && right.is_some()
        }
        BinaryTest::SameFile => {
            let id = |operand| file_meta(ctx, operand, true).map(|m| (m.dev(), m.ino()));
            let (left, right) = (id(lhs), id(rhs));
            left.is_some() && left == right
        }
        _ => {
            let order = int(lhs)?.cmp(&int(rhs)?);
            match op {
                BinaryTest::IntEq => order.is_eq(),
                BinaryTest::IntNe => order.is_ne(),
                BinaryTest::IntLt => order.is_lt(),
                BinaryTest::IntLe => order.is_le(),
                BinaryTest::IntGt => order.is_gt(),
                _ => order.is_ge(),
            }
        }
    })
}

pub fn run_test(args: &[String], ctx: &TestContext) -> Result<bool, TestError> {
    let unknown = |op: &String| TestError::UnknownOperator(op.clone());
    match args {
        [] => Ok(false),
        [arg] => Ok(!arg.is_empty()),
        [bang, arg] if bang == "!" => Ok(arg.is_empty()),
        [op, arg] => UnaryTest::parse(op)
            .map(|op| unary(op, arg, ctx))
            .ok_or_else(|| unknown(op)),
        [bang, rest @ ..] if bang == "!" && rest.len() < 4 => run_test(rest, ctx).map(|v| !v),
        [open, inner @ .., close] if open == "(" && close == ")" && inner.len() < 3 => {
            run_test(inner, ctx)
        }
        [lhs, op, rhs] if op == "-a" => Ok(!lhs.is_empty() && !rhs.is_empty()),
        [lhs, op, rhs] if op == "-o" => Ok(!lhs.is_empty() || !rhs.is_empty()),
        [lhs, op, rhs] => BinaryTest::parse(op)
            .ok_or_else(|| unknown(op))
            .and_then(|op| binary(op, lhs, rhs, ctx)),
        _ => Parser {
            tokens: args,
            pos: 0,
        }
        .run(ctx),
    }
}

struct Parser<'a> {
    tokens: &'a [String],
    pos: usize,
}

impl Parser<'_> {
    fn run(&mut self, ctx: &TestContext) -> Result<bool, TestError> {
        let value = self.or_expr(ctx)?;
        match self.peek() {
            None => Ok(value),
            Some(_) => Err(TestError::TooManyArguments),
        }
    }

    fn peek(&self) -> Option<&str> {
        self.tokens.get(self.pos).map(String::as_str)
    }

    fn eat(&mut self, missing: &str) -> Result<String, TestError> {
        let token = self.tokens.get(self.pos);
        self.pos += 1;
        token
            .cloned()
            .ok_or_else(|| TestError::MissingArgument(missing.to_string()))
    }

    fn expect_more(&self, after: &str) -> Result<(), TestError> {
        match self.peek() {
            Some(_) => Ok(()),
            None => Err(TestError::MissingArgument(after.to_string())),
        }
    }

    fn close_paren(&mut self) -> Result<(), TestError> {
        if self.peek() != Some(")") {
            return Err(TestError::MissingArgument(")".to_string()));
        }
        self.pos += 1;
        Ok(())
    }

    fn or_expr(&mut self, ctx: &TestContext) -> Result<bool, TestError> {
        let mut value = self.and_expr(ctx)?;
        while self.peek() == Some("-o") {
            self.pos += 1;
            self.expect_more("-o")?;
            value |= self.and_expr(ctx)?;
        }
        Ok(value)
    }

    fn and_expr(&mut self, ctx: &TestContext) -> Result<bool, TestError> {
        let mut value = self.not_expr(ctx)?;
        while self.peek() == Some("-a") {
            self.pos += 1;
            self.expect_more("-a")?;
            value &= self.not_expr(ctx)?;
        }
        Ok(value)
    }

    fn not_expr(&mut self, ctx: &TestContext) -> Result<bool, TestError> {
        if self.peek() != Some("!") {
            return self.primary(ctx);
        }
        self.pos += 1;
        self.expect_more("!")?;
        Ok(!self.not_expr(ctx)?)
    }

    fn primary(&mut self, ctx: &TestContext) -> Result<bool, TestError> {
        if self.peek() == Some("(") {
            self.pos += 1;
            self.expect_more(")")?;
            let value = self.or_expr(ctx)?;
            self.close_paren()?;
            return Ok(value);
        }
        let token = self.eat("")?;
        if let Some(op) = UnaryTest::parse(&token) {
            let operand = self.eat(op.as_str())?;
            return Ok(unary(op, &operand, ctx));
        }
        if let Some(op) = BinaryTest::parse(&token) {
            let lhs = self.eat(op.as_str())?;
            let rhs = self.eat(op.as_str())?;
            return binary(op, &lhs, &rhs, ctx);
        }
        if let Some(op) = self.peek().and_then(BinaryTest::parse) {
            self.pos += 1;
            let rhs = self.eat(op.as_str())?;
            return binary(op, &token, &rhs, ctx);
        }
        Ok(!token.is_empty())
    }
}

#[cfg(test)]
#[path = "../../tests/unit/sys/test_eval.rs"]
mod tests;
