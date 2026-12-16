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
    pub option_is_set: &'a dyn Fn(&str) -> bool,
}

fn resolve(ctx: &TestContext, operand: &str) -> Option<PathBuf> {
    if operand.is_empty() {
        return None;
    }
    let path = Path::new(operand);
    if path.is_absolute() {
        Some(path.to_path_buf())
    } else {
        Some(ctx.cwd.join(path))
    }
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

fn parse_int(text: &str) -> Option<i64> {
    text.trim().parse::<i64>().ok()
}

fn accessible(ctx: &TestContext, operand: &str, flags: AccessFlags) -> bool {
    resolve(ctx, operand).is_some_and(|path| access(&path, flags).is_ok())
}

pub fn unary(op: UnaryTest, operand: &str, ctx: &TestContext) -> bool {
    match op {
        UnaryTest::Exists | UnaryTest::ExistsLegacy => file_meta(ctx, operand, true).is_some(),
        UnaryTest::Block => meta_is(ctx, operand, |m| m.file_type().is_block_device()),
        UnaryTest::Char => meta_is(ctx, operand, |m| m.file_type().is_char_device()),
        UnaryTest::Dir => meta_is(ctx, operand, |m| m.is_dir()),
        UnaryTest::File => meta_is(ctx, operand, |m| m.is_file()),
        UnaryTest::SetGid => meta_is(ctx, operand, |m| m.mode() & 0o2000 != 0),
        UnaryTest::Symlink | UnaryTest::SymlinkL => {
            file_meta(ctx, operand, false).is_some_and(|m| m.is_symlink())
        }
        UnaryTest::Sticky => meta_is(ctx, operand, |m| m.mode() & 0o1000 != 0),
        UnaryTest::Fifo => meta_is(ctx, operand, |m| m.file_type().is_fifo()),
        UnaryTest::Readable => accessible(ctx, operand, AccessFlags::R_OK),
        UnaryTest::NonEmptyFile => meta_is(ctx, operand, |m| m.len() > 0),
        UnaryTest::Terminal => operand
            .trim()
            .parse::<i32>()
            .ok()
            .is_some_and(|fd| isatty(fd).unwrap_or(false)),
        UnaryTest::SetUid => meta_is(ctx, operand, |m| m.mode() & 0o4000 != 0),
        UnaryTest::Writable => accessible(ctx, operand, AccessFlags::W_OK),
        UnaryTest::Executable => accessible(ctx, operand, AccessFlags::X_OK),
        UnaryTest::OwnedByGroup => {
            let gid = nix::unistd::getegid().as_raw();
            meta_is(ctx, operand, move |m| m.gid() == gid)
        }
        UnaryTest::OwnedByUser => {
            let uid = nix::unistd::geteuid().as_raw();
            meta_is(ctx, operand, move |m| m.uid() == uid)
        }
        UnaryTest::Socket => meta_is(ctx, operand, |m| m.file_type().is_socket()),
        UnaryTest::ModifiedSinceRead => file_meta(ctx, operand, true)
            .and_then(|m| m.accessed().ok().zip(m.modified().ok()))
            .is_some_and(|(read, modified)| read < modified),
        UnaryTest::Empty => operand.is_empty(),
        UnaryTest::NotEmpty => !operand.is_empty(),
        UnaryTest::OptionSet => (ctx.option_is_set)(operand),
        UnaryTest::VarSet => (ctx.var_is_set)(operand),
    }
}

pub fn binary(op: BinaryTest, lhs: &str, rhs: &str, ctx: &TestContext) -> Result<bool, TestError> {
    match op {
        BinaryTest::StrEq | BinaryTest::StrEqDouble => Ok(lhs == rhs),
        BinaryTest::StrNe => Ok(lhs != rhs),
        BinaryTest::StrLt => Ok(lhs.as_bytes() < rhs.as_bytes()),
        BinaryTest::StrGt => Ok(lhs.as_bytes() > rhs.as_bytes()),
        BinaryTest::IntEq
        | BinaryTest::IntNe
        | BinaryTest::IntLt
        | BinaryTest::IntLe
        | BinaryTest::IntGt
        | BinaryTest::IntGe => {
            let left = parse_int(lhs).ok_or_else(|| TestError::IntegerExpected(lhs.to_string()))?;
            let right =
                parse_int(rhs).ok_or_else(|| TestError::IntegerExpected(rhs.to_string()))?;
            Ok(match op {
                BinaryTest::IntEq => left == right,
                BinaryTest::IntNe => left != right,
                BinaryTest::IntLt => left < right,
                BinaryTest::IntLe => left <= right,
                BinaryTest::IntGt => left > right,
                BinaryTest::IntGe => left >= right,
                _ => false,
            })
        }
        BinaryTest::NewerThan => Ok(match (file_mtime(ctx, lhs), file_mtime(ctx, rhs)) {
            (Some(left), Some(right)) => left > right,
            (Some(_), None) => true,
            _ => false,
        }),
        BinaryTest::OlderThan => Ok(match (file_mtime(ctx, lhs), file_mtime(ctx, rhs)) {
            (Some(left), Some(right)) => left < right,
            (None, Some(_)) => true,
            _ => false,
        }),
        BinaryTest::SameFile => Ok(
            match (file_meta(ctx, lhs, true), file_meta(ctx, rhs, true)) {
                (Some(left), Some(right)) => left.dev() == right.dev() && left.ino() == right.ino(),
                _ => false,
            },
        ),
    }
}

pub fn run_test(args: &[String], ctx: &TestContext) -> Result<bool, TestError> {
    match args.len() {
        0 => Ok(false),
        1 => Ok(!args[0].is_empty()),
        2 => {
            if args[0] == "!" {
                Ok(args[1].is_empty())
            } else if let Some(op) = UnaryTest::parse(&args[0]) {
                Ok(unary(op, &args[1], ctx))
            } else {
                Err(TestError::UnknownOperator(args[0].clone()))
            }
        }
        3 => {
            if args[0] == "!" {
                run_test(&args[1..], ctx).map(|value| !value)
            } else if args[0] == "(" && args[2] == ")" {
                run_test(&args[1..2], ctx)
            } else if args[1] == "-a" {
                Ok(!args[0].is_empty() && !args[2].is_empty())
            } else if args[1] == "-o" {
                Ok(!args[0].is_empty() || !args[2].is_empty())
            } else if let Some(op) = BinaryTest::parse(&args[1]) {
                binary(op, &args[0], &args[2], ctx)
            } else {
                Err(TestError::UnknownOperator(args[1].clone()))
            }
        }
        4 => {
            if args[0] == "!" {
                run_test(&args[1..], ctx).map(|value| !value)
            } else if args[0] == "(" && args[3] == ")" {
                run_test(&args[1..3], ctx)
            } else {
                Parser::new(args).run(ctx)
            }
        }
        _ => Parser::new(args).run(ctx),
    }
}

struct Parser<'a> {
    tokens: &'a [String],
    pos: usize,
}

impl<'a> Parser<'a> {
    fn new(tokens: &'a [String]) -> Self {
        Self { tokens, pos: 0 }
    }

    fn run(&mut self, ctx: &TestContext) -> Result<bool, TestError> {
        let value = self.or_expr(ctx)?;
        if self.peek().is_none() {
            Ok(value)
        } else {
            Err(TestError::TooManyArguments)
        }
    }

    fn peek(&self) -> Option<&str> {
        self.tokens.get(self.pos).map(String::as_str)
    }

    fn eat(&mut self) -> Option<String> {
        let token = self.tokens.get(self.pos)?;
        self.pos += 1;
        Some(token.clone())
    }

    fn or_expr(&mut self, ctx: &TestContext) -> Result<bool, TestError> {
        let mut value = self.and_expr(ctx)?;
        while self.peek() == Some("-o") {
            self.pos += 1;
            if self.peek().is_none() {
                return Err(TestError::MissingArgument("-o".to_string()));
            }
            let rhs = self.and_expr(ctx)?;
            value = value || rhs;
        }
        Ok(value)
    }

    fn and_expr(&mut self, ctx: &TestContext) -> Result<bool, TestError> {
        let mut value = self.not_expr(ctx)?;
        while self.peek() == Some("-a") {
            self.pos += 1;
            if self.peek().is_none() {
                return Err(TestError::MissingArgument("-a".to_string()));
            }
            let rhs = self.not_expr(ctx)?;
            value = value && rhs;
        }
        Ok(value)
    }

    fn not_expr(&mut self, ctx: &TestContext) -> Result<bool, TestError> {
        if self.peek() == Some("!") {
            self.pos += 1;
            if self.peek().is_none() {
                return Err(TestError::MissingArgument("!".to_string()));
            }
            return Ok(!self.not_expr(ctx)?);
        }
        self.primary(ctx)
    }

    fn primary(&mut self, ctx: &TestContext) -> Result<bool, TestError> {
        if self.peek() == Some("(") {
            self.pos += 1;
            if self.peek().is_none() {
                return Err(TestError::MissingArgument(")".to_string()));
            }
            let value = self.or_expr(ctx)?;
            if self.peek() != Some(")") {
                return Err(TestError::MissingArgument(")".to_string()));
            }
            self.pos += 1;
            return Ok(value);
        }
        let Some(token) = self.eat() else {
            return Err(TestError::MissingArgument(String::new()));
        };
        self.term(ctx, token)
    }

    fn term(&mut self, ctx: &TestContext, token: String) -> Result<bool, TestError> {
        if let Some(op) = UnaryTest::parse(&token) {
            let operand = self
                .eat()
                .ok_or_else(|| TestError::MissingArgument(op.as_str().to_string()))?;
            return Ok(unary(op, &operand, ctx));
        }
        if let Some(op) = BinaryTest::parse(&token) {
            let lhs = self
                .eat()
                .ok_or_else(|| TestError::MissingArgument(op.as_str().to_string()))?;
            let rhs = self
                .eat()
                .ok_or_else(|| TestError::MissingArgument(op.as_str().to_string()))?;
            return binary(op, &lhs, &rhs, ctx);
        }
        if let Some(op) = self.peek().and_then(BinaryTest::parse) {
            self.pos += 1;
            let rhs = self
                .eat()
                .ok_or_else(|| TestError::MissingArgument(op.as_str().to_string()))?;
            return binary(op, &token, &rhs, ctx);
        }
        Ok(!token.is_empty())
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::os::unix::net::UnixListener;
    use std::path::{Path, PathBuf};
    use std::time::{Duration, SystemTime};

    use nix::sys::stat::Mode;
    use nix::unistd::mkfifo;
    use shell_syntax::ast::{BinaryTest, UnaryTest};

    use super::*;

    fn words(parts: &[&str]) -> Vec<String> {
        parts.iter().map(|part| (*part).to_string()).collect()
    }

    fn context(cwd: &Path) -> TestContext<'_> {
        fn var_is_set(name: &str) -> bool {
            name == "SET_VAR"
        }
        fn option_is_set(name: &str) -> bool {
            name == "set_option"
        }
        TestContext {
            cwd,
            var_is_set: &var_is_set,
            option_is_set: &option_is_set,
        }
    }

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("koa-testeval-{}-{}", std::process::id(), tag));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn unary_file_operators() {
        let dir = scratch("unary-files");
        let file = dir.join("file");
        fs::write(&file, b"data").unwrap();
        let empty = dir.join("empty");
        fs::write(&empty, b"").unwrap();
        let exec = dir.join("exec");
        fs::write(&exec, b"#!/bin/sh\n").unwrap();
        fs::set_permissions(&exec, fs::Permissions::from_mode(0o755)).unwrap();
        fs::create_dir(dir.join("sub")).unwrap();
        symlink(&file, dir.join("link")).unwrap();
        symlink(dir.join("nowhere"), dir.join("dangling")).unwrap();
        mkfifo(&dir.join("fifo"), Mode::S_IRWXU).unwrap();
        let _sock = UnixListener::bind(dir.join("sock")).unwrap();
        let ctx = context(&dir);

        assert!(unary(UnaryTest::Exists, "file", &ctx));
        assert!(unary(UnaryTest::ExistsLegacy, "file", &ctx));
        assert!(!unary(UnaryTest::Exists, "dangling", &ctx));
        assert!(!unary(UnaryTest::Exists, "missing", &ctx));
        assert!(!unary(UnaryTest::Exists, "", &ctx));
        let root_ctx = context(Path::new("/"));
        assert!(unary(UnaryTest::Exists, file.to_str().unwrap(), &root_ctx));
        assert!(unary(UnaryTest::File, "file", &ctx));
        assert!(!unary(UnaryTest::File, "sub", &ctx));
        assert!(!unary(UnaryTest::File, "dangling", &ctx));
        assert!(unary(UnaryTest::Dir, "sub", &ctx));
        assert!(!unary(UnaryTest::Dir, "file", &ctx));
        assert!(unary(UnaryTest::Symlink, "link", &ctx));
        assert!(unary(UnaryTest::SymlinkL, "dangling", &ctx));
        assert!(!unary(UnaryTest::Symlink, "file", &ctx));
        assert!(!unary(UnaryTest::Block, "file", &ctx));
        assert!(!unary(UnaryTest::Block, "/dev/null", &ctx));
        assert!(!unary(UnaryTest::Char, "file", &ctx));
        assert!(unary(UnaryTest::Char, "/dev/null", &ctx));
        assert!(unary(UnaryTest::Fifo, "fifo", &ctx));
        assert!(!unary(UnaryTest::Fifo, "file", &ctx));
        assert!(unary(UnaryTest::Socket, "sock", &ctx));
        assert!(!unary(UnaryTest::Socket, "file", &ctx));
        assert!(unary(UnaryTest::NonEmptyFile, "file", &ctx));
        assert!(!unary(UnaryTest::NonEmptyFile, "empty", &ctx));
        assert!(unary(UnaryTest::Readable, "file", &ctx));
        assert!(unary(UnaryTest::Writable, "file", &ctx));
        assert!(!unary(UnaryTest::Executable, "file", &ctx));
        assert!(unary(UnaryTest::Executable, "exec", &ctx));
        assert!(!unary(UnaryTest::Readable, "missing", &ctx));
        assert!(!unary(UnaryTest::Writable, "missing", &ctx));
        assert!(!unary(UnaryTest::Executable, "missing", &ctx));
        assert!(unary(UnaryTest::OwnedByUser, "file", &ctx));
        assert!(unary(UnaryTest::OwnedByGroup, "file", &ctx));

        fs::write(dir.join("setuid"), b"x").unwrap();
        fs::set_permissions(dir.join("setuid"), fs::Permissions::from_mode(0o4644)).unwrap();
        assert!(unary(UnaryTest::SetUid, "setuid", &ctx));
        assert!(!unary(UnaryTest::SetUid, "file", &ctx));
        fs::write(dir.join("setgid"), b"x").unwrap();
        fs::set_permissions(dir.join("setgid"), fs::Permissions::from_mode(0o2644)).unwrap();
        assert!(unary(UnaryTest::SetGid, "setgid", &ctx));
        fs::write(dir.join("sticky"), b"x").unwrap();
        fs::set_permissions(dir.join("sticky"), fs::Permissions::from_mode(0o1644)).unwrap();
        assert!(unary(UnaryTest::Sticky, "sticky", &ctx));
        assert!(!unary(UnaryTest::Sticky, "file", &ctx));

        fs::write(dir.join("future"), b"x").unwrap();
        let future = fs::File::open(dir.join("future")).unwrap();
        future
            .set_modified(SystemTime::now() + Duration::from_secs(3600))
            .unwrap();
        assert!(unary(UnaryTest::ModifiedSinceRead, "future", &ctx));
        fs::write(dir.join("past"), b"x").unwrap();
        let past = fs::File::open(dir.join("past")).unwrap();
        past.set_modified(SystemTime::now() - Duration::from_secs(3600))
            .unwrap();
        assert!(!unary(UnaryTest::ModifiedSinceRead, "past", &ctx));

        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn unary_string_and_context_operators() {
        let dir = scratch("unary-strings");
        let ctx = context(&dir);
        assert!(unary(UnaryTest::Empty, "", &ctx));
        assert!(!unary(UnaryTest::Empty, "x", &ctx));
        assert!(unary(UnaryTest::NotEmpty, "x", &ctx));
        assert!(!unary(UnaryTest::NotEmpty, "", &ctx));
        assert!(unary(UnaryTest::VarSet, "SET_VAR", &ctx));
        assert!(!unary(UnaryTest::VarSet, "OTHER", &ctx));
        assert!(unary(UnaryTest::OptionSet, "set_option", &ctx));
        assert!(!unary(UnaryTest::OptionSet, "nope", &ctx));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn unary_terminal_operator() {
        let dir = scratch("unary-terminal");
        let ctx = context(&dir);
        fs::write(dir.join("plain"), b"x").unwrap();
        let plain = fs::File::open(dir.join("plain")).unwrap();
        assert!(!unary(
            UnaryTest::Terminal,
            &plain.as_raw_fd().to_string(),
            &ctx
        ));
        assert!(!unary(UnaryTest::Terminal, "not-a-number", &ctx));
        assert!(!unary(UnaryTest::Terminal, "", &ctx));
        if let Ok(tty) = fs::File::open("/dev/tty") {
            assert!(unary(
                UnaryTest::Terminal,
                &tty.as_raw_fd().to_string(),
                &ctx
            ));
        }
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn binary_string_operators() {
        let dir = scratch("binary-strings");
        let ctx = context(&dir);
        assert!(binary(BinaryTest::StrEq, "a", "a", &ctx).unwrap());
        assert!(binary(BinaryTest::StrEqDouble, "a", "a", &ctx).unwrap());
        assert!(!binary(BinaryTest::StrEq, "a", "b", &ctx).unwrap());
        assert!(binary(BinaryTest::StrNe, "a", "b", &ctx).unwrap());
        assert!(!binary(BinaryTest::StrNe, "a", "a", &ctx).unwrap());
        assert!(binary(BinaryTest::StrLt, "abd", "abe", &ctx).unwrap());
        assert!(!binary(BinaryTest::StrLt, "abe", "abd", &ctx).unwrap());
        assert!(binary(BinaryTest::StrGt, "b", "a", &ctx).unwrap());
        assert!(!binary(BinaryTest::StrGt, "a", "b", &ctx).unwrap());
        assert!(binary(BinaryTest::StrLt, "Z", "a", &ctx).unwrap());
        assert!(!binary(BinaryTest::StrLt, "a", "Z", &ctx).unwrap());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn binary_integer_operators() {
        let dir = scratch("binary-ints");
        let ctx = context(&dir);
        assert!(binary(BinaryTest::IntEq, "5", "5", &ctx).unwrap());
        assert!(binary(BinaryTest::IntEq, " 5 ", "+5", &ctx).unwrap());
        assert!(binary(BinaryTest::IntNe, "5", "6", &ctx).unwrap());
        assert!(binary(BinaryTest::IntLt, "-3", "2", &ctx).unwrap());
        assert!(binary(BinaryTest::IntLe, "2", " 2", &ctx).unwrap());
        assert!(binary(BinaryTest::IntGt, "10", "9", &ctx).unwrap());
        assert!(binary(BinaryTest::IntGe, "9", "09", &ctx).unwrap());
        assert!(binary(BinaryTest::IntLt, "9", "10", &ctx).unwrap());
        assert!(!binary(BinaryTest::IntGe, "8", "9", &ctx).unwrap());
        assert_eq!(
            binary(BinaryTest::IntEq, "x", "1", &ctx),
            Err(TestError::IntegerExpected("x".to_string()))
        );
        assert_eq!(
            binary(BinaryTest::IntEq, "1", "y", &ctx),
            Err(TestError::IntegerExpected("y".to_string()))
        );
        assert_eq!(
            binary(BinaryTest::IntEq, "1 2", "1", &ctx),
            Err(TestError::IntegerExpected("1 2".to_string()))
        );
        assert_eq!(
            binary(BinaryTest::IntEq, "", "1", &ctx),
            Err(TestError::IntegerExpected(String::new()))
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn binary_mtime_operators() {
        let dir = scratch("binary-mtime");
        let ctx = context(&dir);
        fs::write(dir.join("older"), b"a").unwrap();
        fs::write(dir.join("newer"), b"b").unwrap();
        let now = SystemTime::now();
        let older = fs::File::open(dir.join("older")).unwrap();
        older.set_modified(now - Duration::from_secs(3600)).unwrap();
        let newer = fs::File::open(dir.join("newer")).unwrap();
        newer.set_modified(now).unwrap();
        assert!(binary(BinaryTest::NewerThan, "newer", "older", &ctx).unwrap());
        assert!(!binary(BinaryTest::NewerThan, "older", "newer", &ctx).unwrap());
        assert!(binary(BinaryTest::OlderThan, "older", "newer", &ctx).unwrap());
        assert!(!binary(BinaryTest::OlderThan, "newer", "older", &ctx).unwrap());
        assert!(binary(BinaryTest::NewerThan, "newer", "missing", &ctx).unwrap());
        assert!(!binary(BinaryTest::NewerThan, "missing", "newer", &ctx).unwrap());
        assert!(binary(BinaryTest::OlderThan, "missing", "newer", &ctx).unwrap());
        assert!(!binary(BinaryTest::OlderThan, "newer", "missing", &ctx).unwrap());
        assert!(!binary(BinaryTest::NewerThan, "missing", "gone", &ctx).unwrap());
        assert!(!binary(BinaryTest::OlderThan, "missing", "gone", &ctx).unwrap());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn binary_same_file_operator() {
        let dir = scratch("binary-ef");
        let ctx = context(&dir);
        fs::write(dir.join("a"), b"a").unwrap();
        fs::write(dir.join("b"), b"b").unwrap();
        fs::hard_link(dir.join("a"), dir.join("a-link")).unwrap();
        assert!(binary(BinaryTest::SameFile, "a", "a-link", &ctx).unwrap());
        assert!(binary(BinaryTest::SameFile, "a", "a", &ctx).unwrap());
        assert!(!binary(BinaryTest::SameFile, "a", "b", &ctx).unwrap());
        assert!(!binary(BinaryTest::SameFile, "a", "missing", &ctx).unwrap());
        assert!(!binary(BinaryTest::SameFile, "missing", "a", &ctx).unwrap());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn run_test_argument_counts() {
        let dir = scratch("run-counts");
        let ctx = context(&dir);
        fs::write(dir.join("file"), b"x").unwrap();

        assert!(!run_test(&[], &ctx).unwrap());
        assert!(!run_test(&words(&[""]), &ctx).unwrap());
        assert!(run_test(&words(&["x"]), &ctx).unwrap());
        assert!(run_test(&words(&["-n"]), &ctx).unwrap());
        assert!(run_test(&words(&["!"]), &ctx).unwrap());

        assert!(!run_test(&words(&["!", "x"]), &ctx).unwrap());
        assert!(run_test(&words(&["!", ""]), &ctx).unwrap());
        assert!(run_test(&words(&["-n", "x"]), &ctx).unwrap());
        assert!(run_test(&words(&["-z", ""]), &ctx).unwrap());
        assert!(run_test(&words(&["-f", "file"]), &ctx).unwrap());
        assert!(!run_test(&words(&["-f", "missing"]), &ctx).unwrap());
        assert_eq!(
            run_test(&words(&["x", "y"]), &ctx),
            Err(TestError::UnknownOperator("x".to_string()))
        );

        assert!(run_test(&words(&["x", "-a", "y"]), &ctx).unwrap());
        assert!(!run_test(&words(&["", "-a", "x"]), &ctx).unwrap());
        assert!(run_test(&words(&["x", "-o", ""]), &ctx).unwrap());
        assert!(!run_test(&words(&["", "-o", ""]), &ctx).unwrap());
        assert!(run_test(&words(&["5", "-eq", "5"]), &ctx).unwrap());
        assert_eq!(
            run_test(&words(&["5", "-eq", "x"]), &ctx),
            Err(TestError::IntegerExpected("x".to_string()))
        );

        assert!(run_test(&words(&["!", "-n", ""]), &ctx).unwrap());
        assert!(!run_test(&words(&["!", "5", "-eq", "5"]), &ctx).unwrap());
        assert_eq!(
            run_test(&words(&["!", "", "-eq", "x"]), &ctx),
            Err(TestError::IntegerExpected(String::new()))
        );
        assert!(run_test(&words(&["(", "x", ")"]), &ctx).unwrap());
        assert!(!run_test(&words(&["(", "", ")"]), &ctx).unwrap());
        assert!(run_test(&words(&["(", "-n", "x", ")"]), &ctx).unwrap());
        assert_eq!(
            run_test(&words(&["(", "a", "b", ")"]), &ctx),
            Err(TestError::UnknownOperator("a".to_string()))
        );

        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn run_test_precedence_and_parentheses() {
        let dir = scratch("run-precedence");
        let ctx = context(&dir);

        assert!(run_test(&words(&["t", "-o", "t", "-a", ""]), &ctx).unwrap());
        assert!(!run_test(&words(&["t", "-a", "", "-o", ""]), &ctx).unwrap());
        assert!(!run_test(&words(&["(", "t", "-o", "", ")", "-a", ""]), &ctx).unwrap());
        assert!(!run_test(&words(&["!", "", "-o", "t"]), &ctx).unwrap());
        assert!(run_test(&words(&["!", "t", "-a", ""]), &ctx).unwrap());
        assert!(run_test(&words(&["!", "", "-o", "t", "-a", "t"]), &ctx).unwrap());
        assert!(run_test(&words(&["t", "-a", "y", "-o", "z"]), &ctx).unwrap());
        assert!(run_test(&words(&["", "-a", "y", "-o", "z"]), &ctx).unwrap());
        assert!(run_test(&words(&["", "-a", "", "-o", "t"]), &ctx).unwrap());
        assert!(run_test(&words(&["!", "!", "t"]), &ctx).unwrap());
        assert!(!run_test(&words(&["!", "!", ""]), &ctx).unwrap());
        assert!(!run_test(&words(&["(", "(", "t", "-o", "", ")", "-a", "", ")"]), &ctx).unwrap());

        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn run_test_errors() {
        let dir = scratch("run-errors");
        let ctx = context(&dir);

        assert_eq!(
            run_test(&words(&["x", "y"]), &ctx),
            Err(TestError::UnknownOperator("x".to_string()))
        );
        assert_eq!(
            run_test(&words(&["x", "y", "z"]), &ctx),
            Err(TestError::UnknownOperator("y".to_string()))
        );
        assert_eq!(
            run_test(&words(&["1", "-eq", "x"]), &ctx),
            Err(TestError::IntegerExpected("x".to_string()))
        );
        assert_eq!(
            run_test(&words(&["a", "b", "c", "d"]), &ctx),
            Err(TestError::TooManyArguments)
        );
        assert_eq!(
            run_test(&words(&["t", "-o", "t", "-a", "f", "extra"]), &ctx),
            Err(TestError::TooManyArguments)
        );
        assert_eq!(
            run_test(&words(&["t", "-a", "y", "-o"]), &ctx),
            Err(TestError::MissingArgument("-o".to_string()))
        );
        assert_eq!(
            run_test(&words(&["t", "-a", "y", "-o", "-n"]), &ctx),
            Err(TestError::MissingArgument("-n".to_string()))
        );

        fs::remove_dir_all(&dir).unwrap();
    }
}
