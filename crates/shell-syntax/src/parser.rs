use std::collections::VecDeque;

use crate::ast::{
    AssignValue, Assignment, CaseArm, CaseEnd, Command, Compound, CompoundKind, CondBranch,
    FunctionDef, ListItem, ListOp, Name, Pipeline, Program, RedirectKind, Redirection,
    SimpleCommand, Word, WordPart,
};
use crate::lexer::{AssignHead, PResult, SyntaxError, Tok, TokenKind};
use crate::reserved::{self, Role};
use crate::span::Span;
use crate::word::{merge_literals, plain_text};

const MAX_DEPTH: usize = 64;

const DECLARATION_UTILITIES: &[&str] = &["declare", "typeset", "local", "export", "readonly"];

const COMPOUND_OPENERS: &[&str] = &["if", "while", "until", "for", "case", "{", "[["];

#[derive(Debug, Clone)]
pub(crate) enum Coords {
    Offset(usize),
    Map(Vec<usize>),
}

impl Coords {
    pub(crate) fn at(&self, raw: usize) -> usize {
        match self {
            Coords::Offset(offset) => raw + offset,
            Coords::Map(map) => map.get(raw).or(map.last()).copied().unwrap_or(0),
        }
    }

    pub(crate) fn sub(&self, start: usize, end: usize) -> Coords {
        match self {
            Coords::Offset(offset) => Coords::Offset(offset + start),
            Coords::Map(map) => Coords::Map(
                map.get(start..=end)
                    .map(<[usize]>::to_vec)
                    .unwrap_or_default(),
            ),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Op {
    Word,
    Newline,
    Eof,
    Pipe,
    PipeAmp,
    AndIf,
    OrIf,
    Semi,
    Amp,
    LParen,
    RParen,
    CaseEnd,
    Redirect,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Peek {
    pub op: Op,
    pub start: usize,
    pub end: usize,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Stop {
    words: &'static [&'static str],
    rparen: bool,
    case_end: bool,
}

impl Stop {
    pub(crate) const NONE: Stop = Stop {
        words: &[],
        rparen: false,
        case_end: false,
    };
    pub(crate) const RPAREN: Stop = Stop {
        words: &[],
        rparen: true,
        case_end: false,
    };

    const fn words(words: &'static [&'static str]) -> Stop {
        Stop {
            words,
            rparen: false,
            case_end: false,
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct Opener {
    word: &'static str,
    start: usize,
    end: usize,
}

pub struct Parser<'a> {
    pub(crate) src: &'a str,
    pub(crate) bytes: &'a [u8],
    pub(crate) pos: usize,
    pub(crate) coords: Coords,
    pub(crate) ahead: VecDeque<Tok>,
    pub(crate) resume: Option<usize>,
    pub(crate) depth: usize,
    pub(crate) incomplete: bool,
    pub(crate) dangling: bool,
    pub(crate) lenient: bool,
    pub(crate) in_test: bool,
    pub(crate) last_end: usize,
}

impl<'a> Parser<'a> {
    pub(crate) fn new(src: &'a str) -> Self {
        Self {
            src,
            bytes: src.as_bytes(),
            pos: 0,
            coords: Coords::Offset(0),
            ahead: VecDeque::new(),
            resume: None,
            depth: 0,
            incomplete: false,
            dangling: false,
            lenient: false,
            in_test: false,
            last_end: 0,
        }
    }

    pub fn parse(src: &'a str) -> Result<Program, SyntaxError> {
        Self::new(src).parse_program().map_err(|e| *e)
    }

    pub(crate) fn child<'b>(&self, text: &'b str, coords: Coords) -> Parser<'b> {
        let mut child = Parser::new(text);
        child.coords = coords;
        child.depth = self.depth;
        child.lenient = self.lenient;
        child
    }

    pub(crate) fn byte(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    pub(crate) fn byte_at(&self, at: usize) -> Option<u8> {
        self.bytes.get(at).copied()
    }

    pub(crate) fn slice(&self, start: usize, end: usize) -> &'a str {
        self.src.get(start..end).unwrap_or("")
    }

    pub(crate) fn char_at(&self, at: usize) -> Option<char> {
        self.src.get(at..).and_then(|rest| rest.chars().next())
    }

    pub(crate) fn sp(&self, start: usize, end: usize) -> Span {
        Span::new(self.coords.at(start), self.coords.at(end.max(start)))
    }

    pub(crate) fn err(
        &self,
        code: &str,
        message: impl Into<String>,
        start: usize,
        end: usize,
        hint: Option<&str>,
    ) -> Box<SyntaxError> {
        Box::new(SyntaxError::new(
            code,
            message,
            self.sp(start, end),
            hint.map(str::to_string),
        ))
    }

    pub(crate) fn eof_err(
        &mut self,
        code: &str,
        message: impl Into<String>,
        start: usize,
        end: usize,
        hint: Option<&str>,
    ) -> Box<SyntaxError> {
        self.incomplete = true;
        self.err(code, message, start, end, hint)
    }

    pub(crate) fn guarded<T>(&mut self, f: impl FnOnce(&mut Self) -> PResult<T>) -> PResult<T> {
        if self.depth >= MAX_DEPTH {
            return Err(self.err(
                "E_NESTING",
                "constructs are nested too deeply",
                self.pos,
                self.pos,
                Some("split the nested construct into separate commands or functions"),
            ));
        }
        self.depth += 1;
        let out = f(self);
        self.depth -= 1;
        out
    }

    pub(crate) fn nested<T>(&mut self, f: impl FnOnce(&mut Self) -> PResult<T>) -> PResult<T> {
        let saved = std::mem::take(&mut self.ahead);
        let in_test = std::mem::replace(&mut self.in_test, false);
        let out = self.guarded(f);
        self.ahead = saved;
        self.in_test = in_test;
        out
    }

    pub(crate) fn look(&mut self) -> PResult<Peek> {
        if self.ahead.is_empty() {
            let tok = self.lex()?;
            self.ahead.push_back(tok);
        }
        let Some(tok) = self.ahead.front() else {
            return Ok(Peek {
                op: Op::Eof,
                start: self.pos,
                end: self.pos,
            });
        };
        let op = op_of(&tok.kind);
        Ok(Peek {
            op,
            start: tok.start,
            end: tok.end,
        })
    }

    pub(crate) fn bump(&mut self) -> Tok {
        match self.ahead.pop_front() {
            Some(tok) => {
                self.last_end = tok.end;
                tok
            }
            None => Tok::plain(TokenKind::Eof, self.pos, self.pos),
        }
    }

    pub(crate) fn front_is_word(&self, text: &str) -> bool {
        matches!(
            self.ahead.front(),
            Some(Tok { kind: TokenKind::Word(word), .. }) if plain_text(word) == Some(text)
        )
    }

    fn front_keyword(&self) -> Option<&'static reserved::Reserved> {
        match self.ahead.front() {
            Some(Tok {
                kind: TokenKind::Word(word),
                ..
            }) => plain_text(word).and_then(reserved::lookup),
            _ => None,
        }
    }

    pub(crate) fn take_word(&mut self, what: &str) -> PResult<Word> {
        let look = self.look()?;
        if look.op != Op::Word {
            return Err(self.unexpected(look, what));
        }
        match self.bump().kind {
            TokenKind::Word(mut word) => {
                merge_literals(&mut word.parts);
                self.check_arrays(&word, false)?;
                Ok(word)
            }
            _ => Err(self.unexpected(look, what)),
        }
    }

    pub(crate) fn unexpected(&mut self, look: Peek, expected: &str) -> Box<SyntaxError> {
        if look.op == Op::Eof {
            return self.eof_err(
                "E_UNEXPECTED_EOF",
                format!("unexpected end of input, expected {expected}"),
                look.start,
                look.end,
                None,
            );
        }
        let text = if look.op == Op::Newline {
            "newline"
        } else {
            self.slice(look.start, look.end)
        };
        let message = format!("unexpected `{text}`");
        self.err(
            "E_UNEXPECTED_TOKEN",
            message,
            look.start,
            look.end,
            Some(&format!("expected {expected}")),
        )
    }

    fn unterminated(&mut self, opener: Opener, closer: &str) -> Box<SyntaxError> {
        self.eof_err(
            "E_UNEXPECTED_EOF",
            format!("unterminated `{}`: expected `{closer}`", opener.word),
            opener.start,
            opener.end,
            Some(&format!("add `{closer}` to close the `{}`", opener.word)),
        )
    }

    pub(crate) fn skip_newlines(&mut self) -> PResult<()> {
        while self.look()?.op == Op::Newline {
            self.bump();
        }
        Ok(())
    }

    pub(crate) fn parse_program(&mut self) -> PResult<Program> {
        let items = self.parse_items(Stop::NONE)?;
        let look = self.look()?;
        if look.op != Op::Eof {
            return Err(self.unexpected(look, "a command"));
        }
        let span = match (items.first(), items.last()) {
            (Some(first), Some(last)) => first.span.merge(last.span),
            _ => Span::empty(0),
        };
        Ok(Program {
            items,
            source: self.src.to_string(),
            span,
        })
    }

    fn at_stop(&mut self, stop: Stop) -> PResult<bool> {
        let look = self.look()?;
        Ok(match look.op {
            Op::Eof => true,
            Op::RParen => stop.rparen,
            Op::CaseEnd => stop.case_end,
            Op::Word => stop.words.iter().any(|w| self.front_is_word(w)),
            _ => false,
        })
    }

    pub(crate) fn parse_items(&mut self, stop: Stop) -> PResult<Vec<ListItem>> {
        self.guarded(|p| {
            let mut items = Vec::new();
            loop {
                p.skip_newlines()?;
                if p.at_stop(stop)? {
                    return Ok(items);
                }
                items.push(p.parse_item(stop)?);
            }
        })
    }

    fn parse_item(&mut self, stop: Stop) -> PResult<ListItem> {
        let pipeline = self.parse_pipeline()?;
        let look = self.look()?;
        let op = match look.op {
            Op::Semi | Op::Newline => Some(ListOp::Seq),
            Op::AndIf => Some(ListOp::And),
            Op::OrIf => Some(ListOp::Or),
            Op::Amp => Some(ListOp::Background),
            _ => {
                if self.at_stop(stop)? {
                    None
                } else {
                    return Err(self.unexpected(look, "`;`, `&`, `&&`, `||` or a newline"));
                }
            }
        };
        let mut span = pipeline.span;
        if let Some(op) = op {
            self.bump();
            span = span.merge(self.sp(look.start, look.end));
            if matches!(op, ListOp::And | ListOp::Or) {
                self.skip_newlines()?;
                if self.at_stop(stop)? {
                    return Err(self.missing_after_list_op(op));
                }
            }
        }
        Ok(ListItem { pipeline, op, span })
    }

    fn missing_after_list_op(&mut self, op: ListOp) -> Box<SyntaxError> {
        let look = self.peek_now();
        let sym = if op == ListOp::And { "&&" } else { "||" };
        let message = format!("expected a command after `{sym}`");
        let hint = format!("provide a command on the right-hand side of `{sym}`");
        if look.op == Op::Eof {
            self.eof_err(
                "E_EXPECTED_COMMAND",
                message,
                look.start,
                look.end,
                Some(&hint),
            )
        } else {
            self.err(
                "E_EXPECTED_COMMAND",
                message,
                look.start,
                look.end,
                Some(&hint),
            )
        }
    }

    fn peek_now(&self) -> Peek {
        match self.ahead.front() {
            Some(tok) => Peek {
                op: op_of(&tok.kind),
                start: tok.start,
                end: tok.end,
            },
            None => Peek {
                op: Op::Eof,
                start: self.pos,
                end: self.pos,
            },
        }
    }

    fn parse_pipeline(&mut self) -> PResult<Pipeline> {
        let mut negated = false;
        let mut bang: Option<(usize, usize)> = None;
        while self.look()?.op == Op::Word && self.front_is_word("!") {
            let tok = self.bump();
            negated = !negated;
            bang = Some(bang.map_or((tok.start, tok.end), |(s, _)| (s, tok.end)));
        }
        if let Some((start, end)) = bang
            && matches!(
                self.look()?.op,
                Op::Eof | Op::Semi | Op::Newline | Op::RParen
            )
        {
            return Err(self.err(
                "E_EXPECTED_COMMAND",
                "expected a command after `!`",
                start,
                end,
                Some("provide a command to negate"),
            ));
        }
        let first = self.parse_command()?;
        let mut span = first.span();
        if let Some((start, _)) = bang {
            span = span.merge(self.sp(start, start));
        }
        let mut commands = vec![first];
        loop {
            let look = self.look()?;
            if !matches!(look.op, Op::Pipe | Op::PipeAmp) {
                break;
            }
            self.bump();
            if look.op == Op::PipeAmp
                && let Some(left) = commands.last_mut()
            {
                self.add_stderr_dup(left, look.start, look.end);
            }
            self.skip_newlines()?;
            let next = self.look()?;
            if matches!(
                next.op,
                Op::Eof
                    | Op::Semi
                    | Op::AndIf
                    | Op::OrIf
                    | Op::Amp
                    | Op::Pipe
                    | Op::PipeAmp
                    | Op::RParen
            ) {
                return Err(self.missing_pipe_command(look, next.op == Op::Eof));
            }
            let command = self.parse_command()?;
            span = span.merge(command.span());
            commands.push(command);
        }
        Ok(Pipeline {
            commands,
            negated,
            span,
        })
    }

    fn missing_pipe_command(&mut self, pipe: Peek, at_eof: bool) -> Box<SyntaxError> {
        let message = "expected a command after `|`";
        let hint = Some("provide a command on the right-hand side of `|`");
        if at_eof {
            self.eof_err("E_EXPECTED_PIPE_CMD", message, pipe.start, pipe.end, hint)
        } else {
            self.err("E_EXPECTED_PIPE_CMD", message, pipe.start, pipe.end, hint)
        }
    }

    fn add_stderr_dup(&self, command: &mut Command, start: usize, end: usize) {
        let span = self.sp(start, end);
        let redirect = Redirection {
            fd: Some(2),
            kind: RedirectKind::DupWrite,
            target: Word {
                parts: vec![WordPart::Literal {
                    text: "1".to_string(),
                    span,
                }],
                span,
            },
            span,
        };
        match command {
            Command::Simple(c) => c.redirections.push(redirect),
            Command::Compound(c) => c.redirections.push(redirect),
            Command::Function(f) => f.body.redirections.push(redirect),
            _ => {}
        }
    }

    fn parse_command(&mut self) -> PResult<Command> {
        let look = self.look()?;
        match look.op {
            Op::Word => {
                if let Some(reserved) = self.front_keyword() {
                    if reserved.role == Role::Opens && reserved.word != "!" {
                        return self.parse_keyword_command(reserved.word);
                    }
                    if reserved.role != Role::Context {
                        return Err(self.reserved_error(reserved, look));
                    }
                }
                self.parse_simple()
            }
            Op::Redirect => self.parse_simple(),
            Op::LParen => self.parse_paren_command(),
            Op::Eof => Err(self.err(
                "E_EXPECTED_COMMAND",
                "expected a command",
                look.start,
                look.end,
                None,
            )),
            _ => Err(self.unexpected(look, "a command")),
        }
    }

    fn reserved_error(&self, reserved: &reserved::Reserved, look: Peek) -> Box<SyntaxError> {
        if reserved.role == Role::Unsupported {
            return self.err(
                "E_UNSUPPORTED",
                format!("`{}` is not supported", reserved.word),
                look.start,
                look.end,
                Some(&format!(
                    "run it explicitly with `bash -c '{} ...'`",
                    reserved.word
                )),
            );
        }
        self.err(
            "E_UNEXPECTED_TOKEN",
            format!("unexpected `{}`", reserved.word),
            look.start,
            look.end,
            delimiter_hint(reserved.word),
        )
    }

    fn parse_keyword_command(&mut self, word: &'static str) -> PResult<Command> {
        let tok = self.bump();
        let opener = Opener {
            word,
            start: tok.start,
            end: tok.end,
        };
        let kind = match word {
            "if" => self.parse_if(opener)?,
            "while" => self.parse_loop(opener, false)?,
            "until" => self.parse_loop(opener, true)?,
            "for" => self.parse_for(opener)?,
            "case" => self.parse_case(opener)?,
            "{" => self.parse_brace(opener)?,
            "[[" => self.parse_test(opener.start)?,
            "function" => return self.parse_function_keyword(opener),
            _ => return Err(self.opener_error(opener)),
        };
        self.finish_compound(opener.start, kind)
    }

    fn opener_error(&self, opener: Opener) -> Box<SyntaxError> {
        self.err(
            "E_UNEXPECTED_TOKEN",
            format!("unexpected `{}`", opener.word),
            opener.start,
            opener.end,
            None,
        )
    }

    fn parse_brace(&mut self, opener: Opener) -> PResult<CompoundKind> {
        let items = self.nonempty(Stop::words(&["}"]), opener, "}")?;
        self.expect_kw("}", opener)?;
        Ok(CompoundKind::Brace(items))
    }

    fn finish_compound(&mut self, start: usize, kind: CompoundKind) -> PResult<Command> {
        let mut redirections = Vec::new();
        while self.look()?.op == Op::Redirect {
            redirections.push(self.parse_redirection()?);
        }
        Ok(Command::Compound(Compound {
            kind,
            redirections,
            span: self.sp(start, self.last_end),
        }))
    }

    fn expect_kw(&mut self, kw: &str, opener: Opener) -> PResult<Tok> {
        let look = self.look()?;
        if self.front_is_word(kw) {
            return Ok(self.bump());
        }
        if look.op == Op::Eof {
            Err(self.unterminated(opener, kw))
        } else {
            Err(self.unexpected(look, &format!("`{kw}`")))
        }
    }

    fn nonempty(&mut self, stop: Stop, opener: Opener, closer: &str) -> PResult<Vec<ListItem>> {
        let items = self.parse_items(stop)?;
        if items.is_empty() {
            let look = self.look()?;
            if look.op == Op::Eof {
                return Err(self.unterminated(opener, closer));
            }
            return Err(self.err(
                "E_EXPECTED_COMMAND",
                format!("expected a command inside `{}`", opener.word),
                look.start,
                look.end,
                Some("a block needs at least one command; use `:` for an empty one"),
            ));
        }
        Ok(items)
    }

    fn parse_if(&mut self, opener: Opener) -> PResult<CompoundKind> {
        let mut branches = Vec::new();
        let mut otherwise = None;
        loop {
            let cond = self.nonempty(Stop::words(&["then"]), opener, "fi")?;
            self.expect_kw("then", opener)?;
            let body = self.nonempty(Stop::words(&["elif", "else", "fi"]), opener, "fi")?;
            branches.push(CondBranch { cond, body });
            if self.front_is_word("elif") {
                self.bump();
                continue;
            }
            if self.front_is_word("else") {
                self.bump();
                otherwise = Some(self.nonempty(Stop::words(&["fi"]), opener, "fi")?);
            }
            self.expect_kw("fi", opener)?;
            return Ok(CompoundKind::If {
                branches,
                otherwise,
            });
        }
    }

    fn parse_loop(&mut self, opener: Opener, until: bool) -> PResult<CompoundKind> {
        let cond = self.nonempty(Stop::words(&["do"]), opener, "done")?;
        self.expect_kw("do", opener)?;
        let body = self.nonempty(Stop::words(&["done"]), opener, "done")?;
        self.expect_kw("done", opener)?;
        Ok(CompoundKind::Loop { until, cond, body })
    }

    fn parse_for(&mut self, opener: Opener) -> PResult<CompoundKind> {
        let look = self.look()?;
        if look.op == Op::LParen && self.byte_at(look.start + 1) == Some(b'(') {
            return self.parse_arith_for(opener, look.start);
        }
        let name_look = look;
        let word = self.take_word("a loop variable name")?;
        let Some(var) = plain_text(&word).and_then(Name::parse) else {
            return Err(self.err(
                "E_BAD_FOR_VAR",
                "`for` needs a variable name",
                name_look.start,
                name_look.end,
                Some("use letters, digits and underscores, not starting with a digit"),
            ));
        };
        self.skip_newlines()?;
        let words = if self.front_is_word("in") {
            self.bump();
            let mut words = Vec::new();
            while self.look()?.op == Op::Word {
                words.push(self.take_word("a word")?);
            }
            Some(words)
        } else {
            None
        };
        self.finish_for_body(opener, |body| CompoundKind::For { var, words, body })
    }

    fn finish_for_body(
        &mut self,
        opener: Opener,
        build: impl FnOnce(Vec<ListItem>) -> CompoundKind,
    ) -> PResult<CompoundKind> {
        if self.look()?.op == Op::Semi {
            self.bump();
        }
        self.skip_newlines()?;
        self.expect_kw("do", opener)?;
        let body = self.nonempty(Stop::words(&["done"]), opener, "done")?;
        self.expect_kw("done", opener)?;
        Ok(build(body))
    }

    fn parse_arith_for(&mut self, opener: Opener, paren: usize) -> PResult<CompoundKind> {
        self.jump(paren + 2);
        let init = self.arith_clause()?;
        self.expect_arith_byte(b';')?;
        let cond = self.arith_clause()?;
        self.expect_arith_byte(b';')?;
        let step = self.arith_clause()?;
        self.arith_blanks();
        if !self.eat(b"))") {
            return Err(self.arith_error("expected `))` to close the `for` header"));
        }
        self.last_end = self.pos;
        self.finish_for_body(opener, |body| CompoundKind::ArithFor {
            init,
            cond,
            step,
            body,
        })
    }

    pub(crate) fn jump(&mut self, pos: usize) {
        self.ahead.clear();
        self.pos = pos;
        self.last_end = pos;
    }

    fn parse_case(&mut self, opener: Opener) -> PResult<CompoundKind> {
        let word = self.take_word("a word after `case`")?;
        self.skip_newlines()?;
        self.expect_kw("in", opener)?;
        let mut arms = Vec::new();
        loop {
            self.skip_newlines()?;
            if self.front_is_word("esac") {
                self.bump();
                break;
            }
            let look = self.look()?;
            if look.op == Op::Eof {
                return Err(self.unterminated(opener, "esac"));
            }
            if look.op == Op::LParen {
                self.bump();
            }
            let mut patterns = vec![self.take_word("a case pattern")?];
            while self.look()?.op == Op::Pipe {
                self.bump();
                patterns.push(self.take_word("a case pattern")?);
            }
            let look = self.look()?;
            if look.op != Op::RParen {
                return Err(self.unexpected(look, "`)` after the case pattern"));
            }
            self.bump();
            let body = self.parse_items(Stop {
                words: &["esac"],
                rparen: false,
                case_end: true,
            })?;
            let look = self.look()?;
            let end = if look.op == Op::CaseEnd {
                match self.bump().kind {
                    TokenKind::CaseEnd(end) => end,
                    _ => CaseEnd::Break,
                }
            } else if look.op == Op::Eof {
                return Err(self.unterminated(opener, "esac"));
            } else {
                CaseEnd::Break
            };
            arms.push(CaseArm {
                patterns,
                body,
                end,
            });
        }
        Ok(CompoundKind::Case { word, arms })
    }

    fn parse_paren_command(&mut self) -> PResult<Command> {
        let look = self.look()?;
        let start = look.start;
        if self.byte_at(start + 1) == Some(b'(') && self.arith_closes(start + 2) {
            self.jump(start + 2);
            let expr = self.arith_or_zero()?;
            self.arith_blanks();
            if !self.eat(b"))") {
                return Err(self.arith_error("expected `))` to close the arithmetic command"));
            }
            self.last_end = self.pos;
            return self.finish_compound(start, CompoundKind::Arith(expr));
        }
        let opener = Opener {
            word: "(",
            start,
            end: look.end,
        };
        self.bump();
        let items = self.nonempty(Stop::RPAREN, opener, ")")?;
        let close = self.look()?;
        if close.op != Op::RParen {
            return Err(self.unexpected(close, "`)`"));
        }
        self.bump();
        self.finish_compound(start, CompoundKind::Subshell(items))
    }

    fn parse_function_keyword(&mut self, opener: Opener) -> PResult<Command> {
        let look = self.look()?;
        let name_word = self.take_word("a function name")?;
        let name = self.function_name(&name_word, look)?;
        if self.look()?.op == Op::LParen {
            self.bump();
            let close = self.look()?;
            if close.op != Op::RParen {
                return Err(self.unexpected(close, "`)`"));
            }
            self.bump();
        }
        self.finish_function(opener.start, name)
    }

    fn function_name(&mut self, word: &Word, look: Peek) -> PResult<Name> {
        plain_text(word).and_then(Name::parse).ok_or_else(|| {
            self.err(
                "E_FUNC_NAME",
                format!("`{}` is not a valid function name", self.slice(look.start, look.end)),
                look.start,
                look.end,
                Some("function names use letters, digits and underscores and do not start with a digit"),
            )
        })
    }

    fn parse_function_def(&mut self, name_word: &Word, look: Peek) -> PResult<Command> {
        let name = self.function_name(name_word, look)?;
        self.bump();
        let close = self.look()?;
        if close.op != Op::RParen {
            return Err(self.unexpected(close, "`)` after `(` in a function definition"));
        }
        self.bump();
        self.finish_function(look.start, name)
    }

    fn finish_function(&mut self, start: usize, name: Name) -> PResult<Command> {
        self.skip_newlines()?;
        let look = self.look()?;
        let starts_compound = match look.op {
            Op::LParen => true,
            Op::Word => self
                .front_keyword()
                .is_some_and(|r| COMPOUND_OPENERS.contains(&r.word)),
            _ => false,
        };
        if !starts_compound {
            let message = "a function body must be a compound command";
            let hint = "wrap the body in `{ ...; }`";
            return Err(if look.op == Op::Eof {
                self.eof_err("E_FUNC_BODY", message, look.start, look.end, Some(hint))
            } else {
                self.err("E_FUNC_BODY", message, look.start, look.end, Some(hint))
            });
        }
        let Command::Compound(body) = self.parse_command()? else {
            return Err(self.err(
                "E_FUNC_BODY",
                "a function body must be a compound command",
                start,
                self.last_end,
                None,
            ));
        };
        Ok(Command::Function(FunctionDef {
            name,
            body: Box::new(body),
            span: self.sp(start, self.last_end),
        }))
    }

    fn parse_simple(&mut self) -> PResult<Command> {
        let start = self.look()?.start;
        let mut assignments = Vec::new();
        let mut words: Vec<Word> = Vec::new();
        let mut redirections = Vec::new();
        let mut declaration = false;
        loop {
            let look = self.look()?;
            match look.op {
                Op::Word => {
                    let Tok {
                        kind,
                        start: tok_start,
                        end: tok_end,
                        head,
                    } = self.bump();
                    let TokenKind::Word(mut word) = kind else {
                        break;
                    };
                    if words.is_empty()
                        && let Some(head) = head
                    {
                        assignments.push(self.build_assignment(word, head, tok_start, tok_end)?);
                        continue;
                    }
                    merge_literals(&mut word.parts);
                    self.check_arrays(&word, declaration)?;
                    words.push(word);
                    if words.len() == 1 {
                        declaration = words
                            .first()
                            .and_then(plain_text)
                            .is_some_and(|t| DECLARATION_UTILITIES.contains(&t));
                        if Self::is_sigil_cmd(&words) {
                            let or_is_source = !Self::is_py_sigil(&words);
                            if let Some(source) = self.take_sigil_source(or_is_source)? {
                                words.push(source);
                            }
                        } else if assignments.is_empty() && redirections.is_empty() {
                            let next = self.look()?;
                            if next.op == Op::LParen
                                && let Some(name_word) = words.first()
                            {
                                let name_word = name_word.clone();
                                let name_look = Peek {
                                    op: Op::Word,
                                    start: tok_start,
                                    end: tok_end,
                                };
                                return self.parse_function_def(&name_word, name_look);
                            }
                        }
                    }
                }
                Op::Redirect => {
                    if Self::is_where_cmd(&words)
                        && words.len() == 2
                        && let Some(op) = self.where_operator()?
                    {
                        words.push(op);
                        continue;
                    }
                    redirections.push(self.parse_redirection()?);
                }
                _ => break,
            }
        }
        if assignments.is_empty() && words.is_empty() && redirections.is_empty() {
            let look = self.look()?;
            return Err(self.unexpected(look, "a command"));
        }
        Ok(Command::Simple(SimpleCommand {
            assignments,
            words,
            redirections,
            span: self.sp(start, self.last_end),
        }))
    }

    pub(crate) fn check_arrays(&self, word: &Word, allowed: bool) -> PResult<()> {
        if allowed {
            return Ok(());
        }
        match word
            .parts
            .iter()
            .find(|p| matches!(p, WordPart::Array { .. }))
        {
            Some(WordPart::Array { span, .. }) => Err(Box::new(SyntaxError::new(
                "E_UNEXPECTED_TOKEN",
                "unexpected `(`: an array literal is only allowed in an assignment or declaration",
                *span,
                Some("assign the array first, then use the variable".to_string()),
            ))),
            _ => Ok(()),
        }
    }

    fn build_assignment(
        &mut self,
        mut word: Word,
        head: AssignHead,
        tok_start: usize,
        tok_end: usize,
    ) -> PResult<Assignment> {
        let mut value_parts = word.parts.split_off(head.head_parts.min(word.parts.len()));
        let value = if let [WordPart::Array { .. }] = value_parts.as_slice() {
            match value_parts.pop() {
                Some(WordPart::Array { elements, .. }) => AssignValue::Array(elements),
                _ => AssignValue::Scalar(Word {
                    parts: Vec::new(),
                    span: self.sp(head.value_start, tok_end),
                }),
            }
        } else {
            merge_literals(&mut value_parts);
            let value = Word {
                parts: value_parts,
                span: self.sp(head.value_start, tok_end),
            };
            self.check_arrays(&value, false)?;
            AssignValue::Scalar(value)
        };
        Ok(Assignment {
            name: head.name,
            index: head.index,
            value,
            append: head.append,
            span: self.sp(tok_start, tok_end),
        })
    }

    pub(crate) fn parse_redirection(&mut self) -> PResult<Redirection> {
        let op = self.bump();
        let TokenKind::Redirect {
            fd,
            kind,
            strip_tabs,
        } = op.kind
        else {
            return Err(self.err(
                "E_UNEXPECTED_TOKEN",
                "expected a redirection",
                op.start,
                op.end,
                None,
            ));
        };
        let look = self.look()?;
        if look.op != Op::Word {
            return Err(self.err(
                "E_EXPECTED_REDIR_TARGET",
                "expected a target after the redirection operator",
                op.start,
                op.end.max(look.end),
                Some("provide a file path, a descriptor number or a word"),
            ));
        }
        let target_tok = self.bump();
        let TokenKind::Word(mut target) = target_tok.kind else {
            return Err(self.unexpected(look, "a redirection target"));
        };
        merge_literals(&mut target.parts);
        self.check_arrays(&target, false)?;
        let span = self.sp(op.start, target_tok.end);
        let (kind, target) = match kind {
            RedirectKind::HereDoc => {
                let (delimiter, quoted) = self.heredoc_delimiter(target_tok.start, target_tok.end);
                let (body_start, body_end) =
                    self.locate_heredoc(&delimiter, strip_tabs, target_tok.start, target_tok.end)?;
                let body = self.heredoc_body(body_start, body_end, quoted, strip_tabs)?;
                (kind, body)
            }
            RedirectKind::DupWrite
                if fd.is_none()
                    && plain_text(&target)
                        .is_some_and(|t| t != "-" && !t.bytes().all(|b| b.is_ascii_digit())) =>
            {
                (RedirectKind::WriteBoth, target)
            }
            _ => (kind, target),
        };
        Ok(Redirection {
            fd,
            kind,
            target,
            span,
        })
    }

    fn where_operator(&mut self) -> PResult<Option<Word>> {
        let look = self.look()?;
        let comparison = matches!(
            self.ahead.front(),
            Some(Tok {
                kind: TokenKind::Redirect {
                    fd: None,
                    kind: RedirectKind::Read | RedirectKind::Write | RedirectKind::Append,
                    strip_tabs: false,
                },
                ..
            })
        );
        if !comparison {
            return Ok(None);
        }
        self.bump();
        let mut end = look.end;
        if self.byte_at(end) == Some(b'=') {
            end += 1;
            self.pos = end;
            self.last_end = end;
        }
        let span = self.sp(look.start, end);
        Ok(Some(Word {
            parts: vec![WordPart::Literal {
                text: self.slice(look.start, end).to_string(),
                span,
            }],
            span,
        }))
    }

    fn is_where_cmd(words: &[Word]) -> bool {
        words.first().and_then(plain_text) == Some("where")
    }

    pub fn is_sigil_cmd(words: &[Word]) -> bool {
        words
            .first()
            .and_then(plain_text)
            .is_some_and(|t| t.len() > 1 && t.starts_with('@'))
    }

    fn is_py_sigil(words: &[Word]) -> bool {
        words.first().and_then(plain_text) == Some("@py")
    }

    /// `||` belongs to a sigil command's source unless the language lacks it: after `@py` it still chains shell commands.
    fn take_sigil_source(&mut self, or_is_source: bool) -> PResult<Option<Word>> {
        let saved = std::mem::replace(&mut self.lenient, true);
        let out = self.collect_sigil_source(or_is_source);
        self.lenient = saved;
        out
    }

    fn collect_sigil_source(&mut self, or_is_source: bool) -> PResult<Option<Word>> {
        let mut toks: Vec<Tok> = Vec::new();
        let mut parens = 0usize;
        let end_tok = loop {
            let tok = match self.ahead.pop_front() {
                Some(tok) => tok,
                None => self.lex()?,
            };
            let is_end = match &tok.kind {
                TokenKind::OrIf => !or_is_source,
                TokenKind::LParen => {
                    parens += 1;
                    false
                }
                TokenKind::RParen if parens > 0 => {
                    parens -= 1;
                    false
                }
                TokenKind::RParen
                | TokenKind::Pipe
                | TokenKind::PipeAmp
                | TokenKind::Semi
                | TokenKind::AndIf
                | TokenKind::Amp
                | TokenKind::Newline
                | TokenKind::Eof
                | TokenKind::CaseEnd(_) => true,
                _ => false,
            };
            if is_end {
                break tok;
            }
            toks.push(tok);
        };
        let lone_word = match toks.as_slice() {
            [] => true,
            [first, rest @ ..] => {
                matches!(first.kind, TokenKind::Word(_))
                    && rest
                        .first()
                        .is_none_or(|t| !matches!(t.kind, TokenKind::Word(_) | TokenKind::LParen))
            }
        };
        let bounds = toks.first().zip(toks.last()).map(|(f, l)| (f.start, l.end));
        self.ahead.push_front(end_tok);
        let Some((start, end)) = bounds.filter(|_| !lone_word) else {
            for tok in toks.into_iter().rev() {
                self.ahead.push_front(tok);
            }
            return Ok(None);
        };
        self.last_end = end;
        let span = self.sp(start, end);
        Ok(Some(Word {
            parts: vec![WordPart::SingleQuoted {
                text: self.slice(start, end).to_string(),
                span,
            }],
            span,
        }))
    }
}

fn op_of(kind: &TokenKind) -> Op {
    match kind {
        TokenKind::Word(_) => Op::Word,
        TokenKind::Newline => Op::Newline,
        TokenKind::Eof => Op::Eof,
        TokenKind::Pipe => Op::Pipe,
        TokenKind::PipeAmp => Op::PipeAmp,
        TokenKind::AndIf => Op::AndIf,
        TokenKind::OrIf => Op::OrIf,
        TokenKind::Semi => Op::Semi,
        TokenKind::Amp => Op::Amp,
        TokenKind::LParen => Op::LParen,
        TokenKind::RParen => Op::RParen,
        TokenKind::CaseEnd(_) => Op::CaseEnd,
        TokenKind::Redirect { .. } => Op::Redirect,
    }
}

fn delimiter_hint(word: &str) -> Option<&'static str> {
    match word {
        "then" => Some("`then` belongs after an `if` or `elif` condition"),
        "elif" | "else" | "fi" => Some("`fi` closes an `if`; check that the `if` is open"),
        "do" | "done" => Some("`do` and `done` belong to a `for`, `while` or `until` loop"),
        "esac" => Some("`esac` closes a `case`; check that the `case` is open"),
        "}" => Some("`}` closes a `{` group; check that the group is open"),
        _ => None,
    }
}
