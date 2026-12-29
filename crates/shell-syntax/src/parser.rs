use crate::ast::{
    AssignValue, Assignment, CaseArm, CaseEnd, Command, Compound, CompoundKind, CondBranch,
    FdVariable, FunctionDef, FunctionName, ListItem, ListOp, Name, Pipeline, Program, RedirectKind,
    Redirection, SimpleCommand, Timing, Word, WordPart,
};
use crate::code::Code;
use crate::lexer::{AssignHead, NextWordRole, PResult, SyntaxError, Token, TokenKind};
use crate::reserved::{self, Role};
use crate::span::Span;
use crate::word::{Mode, merge_literals, plain_text};

pub(crate) const NO_STOP: &[&str] = &[];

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
            Coords::Map(map) => Coords::Map(map.get(start..=end).unwrap_or_default().to_vec()),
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
struct Opener {
    word: &'static str,
    start: usize,
    end: usize,
}

pub struct Parser<'a> {
    pub(crate) src: &'a str,
    pub(crate) root: &'a str,
    pub(crate) bytes: &'a [u8],
    pub(crate) pos: usize,
    pub(crate) coords: Coords,
    pub(crate) ahead: Option<Token>,
    pub(crate) next_role: NextWordRole,
    pub(crate) resume: Option<usize>,
    pub(crate) heredocs: Vec<(usize, usize)>,
    pub(crate) depth: usize,
    pub(crate) dangling: bool,
    pub(crate) in_test: bool,
    pub(crate) leads: bool,
    pub(crate) expanded: bool,
    pub(crate) misread_number: bool,
    pub(crate) in_subst: bool,
    pub(crate) complete: bool,
    pub(crate) cut_short: Vec<(usize, String)>,
    pub(crate) last_end: usize,
}

impl<'a> Parser<'a> {
    pub(crate) fn new(src: &'a str) -> Self {
        Self {
            src,
            root: src,
            bytes: src.as_bytes(),
            pos: 0,
            coords: Coords::Offset(0),
            ahead: None,
            next_role: NextWordRole::Plain,
            resume: None,
            heredocs: Vec::new(),
            depth: 0,
            dangling: false,
            in_test: false,
            leads: false,
            expanded: false,
            misread_number: false,
            in_subst: false,
            complete: false,
            cut_short: Vec::new(),
            last_end: 0,
        }
    }

    pub fn parse(src: &'a str) -> Result<Program, SyntaxError> {
        Self::new(src).parse_program().map_err(|e| *e)
    }

    pub(crate) fn child<'b>(&self, text: &'b str, coords: Coords) -> Parser<'b>
    where
        'a: 'b,
    {
        let mut child = Parser::new(text);
        child.root = self.root;
        child.coords = coords;
        child.depth = self.depth;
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
        at_eof: bool,
        code: Code,
        message: impl Into<String>,
        (start, end): (usize, usize),
        hint: &str,
    ) -> Box<SyntaxError> {
        Box::new(SyntaxError {
            code,
            message: message.into(),
            span: self.sp(start, end),
            hint: (!hint.is_empty()).then(|| hint.to_string()),
            at_eof,
            effects: None,
            delimiter: None,
        })
    }

    pub(crate) fn guarded<T>(&mut self, f: impl FnOnce(&mut Self) -> PResult<T>) -> PResult<T> {
        if self.depth >= MAX_DEPTH {
            return Err(self.err(
                false,
                Code::Nesting,
                "constructs are nested too deeply",
                (self.pos, self.pos),
                "split the nested construct into separate commands or functions",
            ));
        }
        self.depth += 1;
        let out = f(self);
        self.depth -= 1;
        out
    }

    pub(crate) fn nested<T>(&mut self, f: impl FnOnce(&mut Self) -> PResult<T>) -> PResult<T> {
        let saved = self.ahead.take();
        let in_test = std::mem::replace(&mut self.in_test, false);
        let out = self.guarded(f);
        self.ahead = saved;
        self.in_test = in_test;
        out
    }

    pub(crate) fn front(&self) -> (usize, usize) {
        let tok = self.ahead.as_ref();
        tok.map_or((self.pos, self.pos), |t| (t.start, t.end))
    }

    pub(crate) fn front_op(&self) -> Op {
        self.ahead.as_ref().map_or(Op::Eof, |t| op_of(&t.kind))
    }

    pub(crate) fn lead(&mut self) {
        self.leads = self.ahead.is_none();
    }

    pub(crate) fn look(&mut self) -> PResult<Op> {
        if self.ahead.is_none() {
            self.ahead = Some(self.lex()?);
        }
        Ok(self.front_op())
    }

    pub(crate) fn bump(&mut self) -> Token {
        let tok = self
            .ahead
            .take()
            .unwrap_or_else(|| self.token(TokenKind::Eof, self.pos, self.pos));
        self.last_end = tok.end;
        tok
    }

    fn front_text(&self) -> Option<&str> {
        match &self.ahead {
            Some(Token {
                kind: TokenKind::Word(word),
                ..
            }) => plain_text(word),
            _ => None,
        }
    }

    pub(crate) fn front_is_word(&self, text: &str) -> bool {
        self.front_text() == Some(text)
    }

    pub(crate) fn eat_word(&mut self, text: &str) -> bool {
        let hit = self.front_is_word(text);
        if hit {
            self.bump();
        }
        hit
    }

    pub(crate) fn take_word(&mut self, what: &str) -> PResult<Word> {
        self.look()?;
        match self.ahead.take() {
            Some(Token {
                kind: TokenKind::Word(mut word),
                end,
                ..
            }) => {
                self.last_end = end;
                self.finish_word(&mut word, false)?;
                Ok(word)
            }
            tok => {
                self.ahead = tok;
                Err(self.unexpected(what))
            }
        }
    }

    pub(crate) fn unexpected(&self, expected: &str) -> Box<SyntaxError> {
        let (op, at) = (self.front_op(), self.front());
        if op == Op::Eof {
            let message = format!("unexpected end of input, expected {expected}");
            return self.err(true, Code::UnexpectedEof, message, at, "");
        }
        let text = match op {
            Op::Newline => "newline",
            _ => self.slice(at.0, at.1),
        };
        let message = format!("unexpected `{text}`");
        let hint = format!("expected {expected}");
        self.err(false, Code::UnexpectedToken, message, at, &hint)
    }

    fn unterminated(&self, opener: Opener, closer: &str) -> Box<SyntaxError> {
        self.err(
            true,
            Code::UnexpectedEof,
            format!("unterminated `{}`: expected `{closer}`", opener.word),
            (opener.start, opener.end),
            &format!("add `{closer}` to close the `{}`", opener.word),
        )
    }

    pub(crate) fn skip_newlines(&mut self) -> PResult<()> {
        while self.look()? == Op::Newline {
            self.bump();
        }
        Ok(())
    }

    pub(crate) fn parse_program(&mut self) -> PResult<Program> {
        let items = self.parse_items(NO_STOP)?;
        if self.look()? != Op::Eof {
            return Err(self.unexpected("a command"));
        }
        let span = match (items.first(), items.last()) {
            (Some(first), Some(last)) => first.span.merge(last.span),
            _ => Span::empty(0),
        };
        Ok(Program {
            items,
            warnings: self.cut_short_warnings(),
            source: self.src.to_string(),
            span,
        })
    }

    fn at_stop(&mut self, stop: &[&str]) -> PResult<bool> {
        Ok(match self.look()? {
            Op::Eof => true,
            Op::RParen => stop.contains(&")"),
            Op::CaseEnd => stop.contains(&";;"),
            Op::Word => stop.iter().any(|w| self.front_is_word(w)),
            _ => false,
        })
    }

    pub(crate) fn parse_items(&mut self, stop: &[&str]) -> PResult<Vec<ListItem>> {
        self.guarded(|p| {
            let mut items = Vec::with_capacity(1);
            loop {
                p.lead();
                p.skip_newlines()?;
                if p.at_stop(stop)? {
                    return Ok(items);
                }
                items.push(p.parse_item(stop)?);
                send_chain_to_background(&mut items);
            }
        })
    }

    fn parse_item(&mut self, stop: &[&str]) -> PResult<ListItem> {
        let pipeline = self.parse_pipeline()?;
        let op = match self.look()? {
            Op::Semi | Op::Newline => Some(ListOp::Seq),
            Op::AndIf => Some(ListOp::And),
            Op::OrIf => Some(ListOp::Or),
            Op::Amp => Some(ListOp::Background),
            _ if self.at_stop(stop)? => None,
            _ => return Err(self.unexpected("`;`, `&`, `&&`, `||` or a newline")),
        };
        let mut span = pipeline.span;
        if let Some(op) = op {
            let tok = self.bump();
            span = span.merge(self.sp(tok.start, tok.end));
            if op != ListOp::Seq && op != ListOp::Background {
                self.lead();
                self.skip_newlines()?;
                if self.at_stop(stop)? {
                    let sym = if op == ListOp::And { "&&" } else { "||" };
                    return Err(self.err(
                        self.front_op() == Op::Eof,
                        Code::ExpectedCommand,
                        format!("expected a command after `{sym}`"),
                        self.front(),
                        &format!("provide a command on the right-hand side of `{sym}`"),
                    ));
                }
            }
        }
        Ok(ListItem { pipeline, op, span })
    }

    fn parse_pipeline(&mut self) -> PResult<Pipeline> {
        let mut negated = false;
        let mut timed = None;
        let mut bang: Option<(usize, usize)> = None;
        while self.look()? == Op::Word && (self.front_is_word("!") || self.front_is_word("time")) {
            let tok = self.bump();
            let mut end = tok.end;
            self.lead();
            if self.slice(tok.start, tok.end) == "!" {
                negated = !negated;
            } else if timed.is_none() {
                timed = Some(Timing::Bash);
                if self.look()? == Op::Word && self.front_is_word("-p") {
                    timed = Some(Timing::Posix);
                    end = self.bump().end;
                    self.lead();
                }
            }
            bang = Some((bang.map_or(tok.start, |b| b.0), end));
        }
        if let Some((start, end)) = bang
            && matches!(
                self.look()?,
                Op::Eof | Op::Semi | Op::Newline | Op::RParen | Op::Amp
            )
        {
            return Ok(Pipeline {
                commands: Vec::new(),
                negated,
                timed,
                span: self.sp(start, end),
            });
        }
        let first = self.parse_command(false)?;
        let mut span = first.span();
        if let Some((start, _)) = bang {
            span = span.merge(self.sp(start, start));
        }
        let mut commands = vec![first];
        while matches!(self.look()?, Op::Pipe | Op::PipeAmp) {
            let pipe = self.bump();
            if pipe.kind == TokenKind::PipeAmp
                && let Some(left) = commands.last_mut()
            {
                self.add_stderr_dup(left, (pipe.start, pipe.end));
            }
            self.lead();
            self.skip_newlines()?;
            if matches!(
                self.look()?,
                Op::Eof
                    | Op::Semi
                    | Op::AndIf
                    | Op::OrIf
                    | Op::Amp
                    | Op::Pipe
                    | Op::PipeAmp
                    | Op::RParen
            ) {
                return Err(self.err(
                    self.front_op() == Op::Eof,
                    Code::ExpectedPipeCmd,
                    "expected a command after `|`",
                    (pipe.start, pipe.end),
                    "provide a command on the right-hand side of `|`",
                ));
            }
            let command = self.parse_command(true)?;
            span = span.merge(command.span());
            commands.push(command);
        }
        Ok(Pipeline {
            commands,
            negated,
            timed,
            span,
        })
    }

    fn literal_word(&self, text: &str, (start, end): (usize, usize)) -> Word {
        let span = self.sp(start, end);
        let part = WordPart::Literal {
            text: text.to_string(),
            span,
        };
        Word {
            parts: vec![part],
            span,
        }
    }

    fn add_stderr_dup(&self, command: &mut Command, at: (usize, usize)) {
        let target = self.literal_word("1", at);
        let redirect = Redirection {
            fd: Some(2),
            named: None,
            kind: RedirectKind::DupWrite,
            span: target.span,
            target,
        };
        match command {
            Command::Simple(c) => push_exact(&mut c.redirections, redirect),
            Command::Compound(c) => push_exact(&mut c.redirections, redirect),
            Command::Function(f) => push_exact(&mut f.body.redirections, redirect),
        }
    }

    fn parse_command(&mut self, piped: bool) -> PResult<Command> {
        match self.look()? {
            Op::Word => {
                match self.front_text().and_then(reserved::lookup) {
                    Some(r) if (r.role, r.word) == (Role::Opens, "function") => {
                        return self.parse_function_keyword();
                    }
                    Some(r) if r.role == Role::Opens && r.word != "!" => {
                        return self.parse_keyword(r.word).map(Command::Compound);
                    }
                    Some(r) if r.role != Role::Context => return Err(self.reserved_error(r)),
                    _ => {}
                }
                if self.front_is_word("select") && self.ahead_of(|p| p.select_loop(piped))? {
                    return self.parse_keyword("select").map(Command::Compound);
                }
                self.parse_simple()
            }
            Op::Redirect => self.parse_simple(),
            Op::LParen => self.parse_paren_command().map(Command::Compound),
            Op::Eof => Err(self.err(
                true,
                Code::ExpectedCommand,
                "expected a command",
                self.front(),
                "",
            )),
            _ => Err(self.unexpected("a command")),
        }
    }

    fn ahead_of<T>(&mut self, look: impl FnOnce(&mut Self) -> PResult<T>) -> PResult<T> {
        let (ahead, pos, last_end, resume, dangling) = (
            self.ahead.take(),
            self.pos,
            self.last_end,
            self.resume.take(),
            self.dangling,
        );
        let out = look(self);
        self.ahead = ahead;
        self.pos = pos;
        self.last_end = last_end;
        self.resume = resume;
        self.dangling = dangling;
        out
    }

    fn select_loop(&mut self, piped: bool) -> PResult<bool> {
        self.skip_newlines()?;
        self.look()?;
        let named = matches!(
            &self.ahead,
            Some(Token {
                kind: TokenKind::Word(word),
                ..
            }) if plain_text(word).is_some_and(|text| Name::parse(text).is_some())
        );
        if !named {
            return Ok(false);
        }
        self.bump();
        let ended = self.look()? == Op::Semi;
        if ended {
            self.bump();
        }
        self.skip_newlines()?;
        Ok(!ended && self.front_is_word("in") || !piped && self.front_is_word("do"))
    }

    fn names_coproc(&mut self) -> PResult<bool> {
        if self.look()? != Op::Word || self.front_text().is_some_and(opens_compound) {
            return Ok(false);
        }
        self.bump();
        Ok(self.look()? == Op::LParen || self.front_text().is_some_and(opens_compound))
    }

    fn parse_coproc(&mut self) -> PResult<CompoundKind> {
        self.lead();
        let name = if self.ahead_of(Self::names_coproc)? {
            Some(self.take_word("a coprocess name")?)
        } else {
            None
        };
        let command = self.guarded(|p| p.parse_command(false))?;
        let span = command.span();
        Ok(CompoundKind::Coproc {
            name,
            body: Box::new(Pipeline {
                commands: vec![command],
                negated: false,
                timed: None,
                span,
            }),
        })
    }

    fn reserved_error(&self, reserved: &reserved::Reserved) -> Box<SyntaxError> {
        let (word, at) = (reserved.word, self.front());
        let hint = match word {
            "then" => "`then` belongs after an `if` or `elif` condition",
            "elif" | "else" | "fi" => "`fi` closes an `if`; check that the `if` is open",
            "do" | "done" => "`do` and `done` belong to a `for`, `while` or `until` loop",
            "esac" => "`esac` closes a `case`; check that the `case` is open",
            "}" => "`}` closes a `{` group; check that the group is open",
            _ => "",
        };
        self.err(
            false,
            Code::UnexpectedToken,
            format!("unexpected `{word}`"),
            at,
            hint,
        )
    }

    fn parse_keyword(&mut self, word: &'static str) -> PResult<Compound> {
        let tok = self.bump();
        let opener = Opener {
            word,
            start: tok.start,
            end: tok.end,
        };
        let kind = match word {
            "if" => self.parse_if(opener)?,
            "while" | "until" => {
                let cond = self.nonempty(&["do"], opener, "done")?;
                let body = self.do_body(opener)?;
                CompoundKind::Loop {
                    until: word == "until",
                    cond,
                    body,
                }
            }
            "for" | "select" => self.parse_for(opener)?,
            "coproc" => self.parse_coproc()?,
            "case" => self.parse_case(opener)?,
            "{" => {
                let items = self.nonempty(&["}"], opener, "}")?;
                self.expect_kw("}", opener)?;
                CompoundKind::Brace(items)
            }
            _ => self.parse_test(opener.start)?,
        };
        self.finish_compound(opener.start, kind)
    }

    fn finish_compound(&mut self, start: usize, kind: CompoundKind) -> PResult<Compound> {
        let mut redirections = Vec::new();
        while self.look()? == Op::Redirect {
            push_exact(&mut redirections, self.parse_redirection()?);
        }
        Ok(Compound {
            kind,
            redirections,
            span: self.sp(start, self.last_end),
        })
    }

    fn expect_kw(&mut self, kw: &str, opener: Opener) -> PResult<()> {
        let op = self.look()?;
        if self.eat_word(kw) {
            Ok(())
        } else if op == Op::Eof {
            Err(self.unterminated(opener, kw))
        } else {
            Err(self.unexpected(&format!("`{kw}`")))
        }
    }

    pub(crate) fn expect_close(&mut self, what: &str) -> PResult<()> {
        if self.look()? != Op::RParen {
            return Err(self.unexpected(what));
        }
        self.bump();
        Ok(())
    }

    fn nonempty(&mut self, stop: &[&str], opener: Opener, closer: &str) -> PResult<Vec<ListItem>> {
        let items = self.parse_items(stop)?;
        if !items.is_empty() {
            return Ok(items);
        }
        if self.look()? == Op::Eof {
            return Err(self.unterminated(opener, closer));
        }
        Err(self.err(
            false,
            Code::ExpectedCommand,
            format!("expected a command inside `{}`", opener.word),
            self.front(),
            "a block needs at least one command; use `:` for an empty one",
        ))
    }

    fn do_body(&mut self, opener: Opener) -> PResult<Vec<ListItem>> {
        self.expect_kw("do", opener)?;
        let body = self.nonempty(&["done"], opener, "done")?;
        self.expect_kw("done", opener)?;
        Ok(body)
    }

    fn parse_if(&mut self, opener: Opener) -> PResult<CompoundKind> {
        let mut branches = Vec::new();
        let mut otherwise = None;
        loop {
            let cond = self.nonempty(&["then"], opener, "fi")?;
            self.expect_kw("then", opener)?;
            let body = self.nonempty(&["elif", "else", "fi"], opener, "fi")?;
            branches.push(CondBranch { cond, body });
            if self.eat_word("elif") {
                continue;
            }
            if self.eat_word("else") {
                otherwise = Some(self.nonempty(&["fi"], opener, "fi")?);
            }
            self.expect_kw("fi", opener)?;
            return Ok(CompoundKind::If {
                branches,
                otherwise,
            });
        }
    }

    fn parse_for(&mut self, opener: Opener) -> PResult<CompoundKind> {
        let op = self.look()?;
        let at = self.front();
        let menu = opener.word == "select";
        if !menu && op == Op::LParen && self.byte_at(at.0 + 1) == Some(b'(') {
            return self.parse_arith_for(opener, at.0);
        }
        let word = self.take_word("a loop variable name")?;
        let Some(var) = plain_text(&word).and_then(Name::parse) else {
            return Err(self.err(
                false,
                Code::BadForVar,
                "`for` needs a variable name",
                at,
                "use letters, digits and underscores, not starting with a digit",
            ));
        };
        self.skip_newlines()?;
        let mut words = None;
        if self.eat_word("in") {
            let mut list = Vec::new();
            while self.look()? == Op::Word {
                list.push(self.take_word("a word")?);
            }
            words = Some(list);
        }
        let body = self.for_body(opener)?;
        Ok(if menu {
            CompoundKind::Select { var, words, body }
        } else {
            CompoundKind::For { var, words, body }
        })
    }

    fn for_body(&mut self, opener: Opener) -> PResult<Vec<ListItem>> {
        if self.look()? == Op::Semi {
            self.bump();
        }
        self.skip_newlines()?;
        self.do_body(opener)
    }

    fn parse_arith_for(&mut self, opener: Opener, paren: usize) -> PResult<CompoundKind> {
        self.jump(paren + 2);
        let init = self.arith_clause()?;
        self.expect_arith_byte(b';')?;
        let cond = self.arith_clause()?;
        self.expect_arith_byte(b';')?;
        let step = self.arith_clause()?;
        self.arith_close("the `for` header")?;
        self.last_end = self.pos;
        let header = self.sp(paren + 2, self.pos - 2);
        let body = self.for_body(opener)?;
        Ok(CompoundKind::ArithFor {
            header,
            init,
            cond,
            step,
            body,
        })
    }

    pub(crate) fn jump(&mut self, pos: usize) {
        self.ahead = None;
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
            if self.eat_word("esac") {
                return Ok(CompoundKind::Case { word, arms });
            }
            if self.look()? == Op::Eof {
                return Err(self.unterminated(opener, "esac"));
            }
            if self.look()? == Op::LParen {
                self.bump();
            }
            let mut patterns = vec![self.take_word("a case pattern")?];
            while self.look()? == Op::Pipe {
                self.bump();
                patterns.push(self.take_word("a case pattern")?);
            }
            self.expect_close("`)` after the case pattern")?;
            let body = self.parse_items(&["esac", ";;"])?;
            let end = match self.look()? {
                Op::CaseEnd => match self.bump().kind {
                    TokenKind::CaseEnd(end) => end,
                    _ => CaseEnd::Break,
                },
                Op::Eof => return Err(self.unterminated(opener, "esac")),
                _ => CaseEnd::Break,
            };
            arms.push(CaseArm {
                patterns,
                body,
                end,
            });
        }
    }

    fn parse_paren_command(&mut self) -> PResult<Compound> {
        self.look()?;
        let (start, end) = self.front();
        if self.byte_at(start + 1) == Some(b'(') && self.arith_closes(start + 2) {
            self.jump(start + 2);
            let expr = self.arith_group("the arithmetic command")?;
            self.last_end = self.pos;
            return self.finish_compound(start, CompoundKind::Arith(expr));
        }
        let opener = Opener {
            word: "(",
            start,
            end,
        };
        self.bump();
        let items = self.nonempty(&[")"], opener, ")")?;
        self.expect_close("`)`")?;
        self.finish_compound(start, CompoundKind::Subshell(items))
    }

    fn parse_function_keyword(&mut self) -> PResult<Command> {
        let keyword = self.bump();
        self.lead();
        self.look()?;
        let at = self.front();
        let word = self.take_word("a function name")?;
        let name = self.function_name(&word, at)?;
        if self.look()? == Op::LParen {
            self.bump();
            self.expect_close("`)`")?;
        }
        self.finish_function(keyword.start, name)
    }

    fn function_name(&self, word: &Word, at: (usize, usize)) -> PResult<FunctionName> {
        let Some(name) = plain_text(word)
            .filter(|text| reserved::lookup(text).is_none())
            .and_then(FunctionName::parse)
        else {
            return Err(self.err(
                false,
                Code::FuncName,
                format!("`{}` is not a valid function name", self.slice(at.0, at.1)),
                at,
                "function names are unquoted words without `=`, expansions or shell metacharacters",
            ));
        };
        Ok(name)
    }

    fn finish_function(&mut self, start: usize, name: FunctionName) -> PResult<Command> {
        let before = self.heredocs.len();
        self.skip_newlines()?;
        let op = self.look()?;
        let body = match (op, self.front_text().and_then(reserved::lookup)) {
            (Op::LParen, _) => self.parse_paren_command()?,
            (Op::Word, Some(r)) if opens_compound(r.word) => self.parse_keyword(r.word)?,
            _ => {
                return Err(self.err(
                    op == Op::Eof,
                    Code::FuncBody,
                    "a function body must be a compound command",
                    self.front(),
                    "wrap the body in `{ ...; }`",
                ));
            }
        };
        let own = &self.heredocs[before..];
        let heredocs = own
            .iter()
            .find(|(body, _)| *body > self.last_end)
            .zip(own.last())
            .map(|((from, _), (_, to))| self.sp(*from, *to));
        Ok(Command::Function(FunctionDef {
            name,
            body: Box::new(body),
            span: self.sp(start, self.last_end),
            heredocs,
        }))
    }

    fn parse_simple(&mut self) -> PResult<Command> {
        self.look()?;
        let start = self.front().0;
        let mut assignments = Vec::new();
        let mut words: Vec<Word> = Vec::new();
        let mut redirections = Vec::new();
        let mut declaration = false;
        loop {
            match self.look()? {
                Op::Word => {
                    let Token {
                        kind: TokenKind::Word(mut word),
                        head,
                        start: tok_start,
                        end: tok_end,
                        ..
                    } = self.bump()
                    else {
                        break;
                    };
                    if words.is_empty()
                        && let Some(head) = head
                    {
                        assignments.push(self.build_assignment(
                            word,
                            *head,
                            (tok_start, tok_end),
                        )?);
                        continue;
                    }
                    self.finish_word(&mut word, declaration)?;
                    words.push(word);
                    if words.len() == 1 {
                        let first = words.first().and_then(plain_text);
                        declaration = first.is_some_and(|t| DECLARATION_UTILITIES.contains(&t));
                        if assignments.is_empty()
                            && redirections.is_empty()
                            && self.look()? == Op::LParen
                        {
                            let name = self.function_name(&words[0], (tok_start, tok_end))?;
                            self.bump();
                            self.expect_close("`)` after `(` in a function definition")?;
                            return self.finish_function(tok_start, name);
                        }
                    }
                }
                Op::Redirect => {
                    if expects_where_operator(&words)
                        && let Some(op) = self.where_operator()
                    {
                        words.push(op);
                        continue;
                    }
                    push_exact(&mut redirections, self.parse_redirection()?);
                }
                _ => break,
            }
        }
        if assignments.is_empty() && words.is_empty() && redirections.is_empty() {
            return Err(self.unexpected("a command"));
        }
        Ok(Command::Simple(SimpleCommand {
            assignments,
            words,
            redirections,
            span: self.sp(start, self.last_end),
        }))
    }

    pub(crate) fn finish_word(&self, word: &mut Word, allowed: bool) -> PResult<()> {
        merge_literals(&mut word.parts);
        let array = word
            .parts
            .iter()
            .find(|p| matches!(p, WordPart::Array { .. }));
        let (Some(WordPart::Array { span, .. }), false) = (array, allowed) else {
            return Ok(());
        };
        Err(Box::new(SyntaxError {
            code: Code::UnexpectedToken,
            message:
                "unexpected `(`: an array literal is only allowed in an assignment or declaration"
                    .to_string(),
            span: *span,
            hint: Some("assign the array first, then use the variable".to_string()),
            at_eof: false,
            effects: None,
            delimiter: None,
        }))
    }

    fn build_assignment(
        &mut self,
        mut word: Word,
        head: AssignHead,
        (start, end): (usize, usize),
    ) -> PResult<Assignment> {
        let mut parts = word.parts.split_off(head.head_parts.min(word.parts.len()));
        let value = match parts.as_mut_slice() {
            [WordPart::Array { elements, .. }] => AssignValue::Array(std::mem::take(elements)),
            _ => {
                let span = self.sp(head.value_start, end);
                let mut value = Word { parts, span };
                self.finish_word(&mut value, false)?;
                AssignValue::Scalar(value)
            }
        };
        Ok(Assignment {
            name: head.name,
            index: head.index,
            value,
            append: head.append,
            span: self.sp(start, end),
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
            return Err(self.unexpected("a redirection"));
        };
        let named = self.fd_variable(op.start, op.end)?;
        if self.look()? != Op::Word {
            return Err(self.err(
                self.front_op() == Op::Eof,
                Code::ExpectedRedirTarget,
                "expected a target after the redirection operator",
                (op.start, op.end.max(self.front().1)),
                "provide a file path, a descriptor number or a word",
            ));
        }
        let (tstart, tend) = self.front();
        let target = self.take_word("a redirection target")?;
        let span = self.sp(op.start, self.last_end);
        let (kind, target) = match kind {
            RedirectKind::HereDoc => {
                let (start, end, quoted) =
                    self.heredoc_range(&target, (tstart, tend), strip_tabs)?;
                (kind, self.heredoc_body(start, end, quoted, strip_tabs)?)
            }
            RedirectKind::DupWrite
                if fd.is_none()
                    && named.is_none()
                    && plain_text(&target)
                        .is_some_and(|t| t != "-" && !t.bytes().all(|b| b.is_ascii_digit())) =>
            {
                (RedirectKind::WriteBoth, target)
            }
            _ => (kind, target),
        };
        Ok(Redirection {
            fd,
            named,
            kind,
            target,
            span,
        })
    }

    fn fd_variable(&self, start: usize, end: usize) -> PResult<Option<FdVariable>> {
        let Some((place, _)) = self
            .slice(start, end)
            .strip_prefix('{')
            .and_then(|text| text.split_once('}'))
        else {
            return Ok(None);
        };
        let (name, subscript) = match place.split_once('[') {
            Some((name, rest)) => (name, rest.strip_suffix(']')),
            None => (place, None),
        };
        let index = subscript
            .map(|text| {
                let at = start + 1 + name.len() + 1;
                self.child(text, self.coords.sub(at, at + text.len()))
                    .word(Mode::Subscript)
            })
            .transpose()?;
        Ok(Name::parse(name).map(|name| FdVariable { name, index }))
    }

    fn where_operator(&mut self) -> Option<Word> {
        let comparison = self.ahead.take_if(|tok| {
            matches!(
                tok.kind,
                TokenKind::Redirect {
                    fd: None,
                    kind: RedirectKind::Read | RedirectKind::Write | RedirectKind::Append,
                    strip_tabs: false,
                }
            )
        })?;
        let (start, mut end) = (comparison.start, comparison.end);
        if self.byte_at(end) == Some(b'=') {
            end += 1;
            self.pos = end;
        }
        self.last_end = end;
        Some(self.literal_word(self.slice(start, end), (start, end)))
    }
}

fn opens_compound(word: &str) -> bool {
    COMPOUND_OPENERS.contains(&word)
}

fn expects_where_operator(words: &[Word]) -> bool {
    words.first().and_then(plain_text) == Some("where")
        && (words.len() == 2
            || (words.len() >= 6
                && words.len() % 4 == 2
                && matches!(plain_text(&words[words.len() - 2]), Some("and" | "or"))))
}

fn push_exact<T>(list: &mut Vec<T>, item: T) {
    if list.capacity() == 0 {
        list.reserve_exact(1);
    }
    list.push(item);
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

/// `a && b &` runs all of the chain in the background, so it becomes one command: a group.
fn send_chain_to_background(items: &mut Vec<ListItem>) {
    let Some((last, before)) = items.split_last() else {
        return;
    };
    if last.op != Some(ListOp::Background) {
        return;
    }
    let chained = |item: &&ListItem| matches!(item.op, Some(ListOp::And | ListOp::Or));
    let links = before.iter().rev().take_while(chained).count();
    if links == 0 {
        return;
    }
    let mut chain = items.split_off(items.len() - links - 1);
    let (Some(first), Some(last)) = (chain.first().map(|item| item.span), chain.last_mut()) else {
        return;
    };
    let whole = first.merge(last.span);
    let span = first.merge(last.pipeline.span);
    last.op = None;
    last.span = last.pipeline.span;
    items.push(ListItem {
        pipeline: Pipeline {
            commands: vec![Command::Compound(Compound {
                kind: CompoundKind::Brace(chain),
                redirections: Vec::new(),
                span,
            })],
            negated: false,
            timed: None,
            span,
        },
        op: Some(ListOp::Background),
        span: whole,
    });
}
