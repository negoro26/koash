use crate::ast::{BinaryTest, CompoundKind, RedirectKind, TestExpr, UnaryTest, Word};
use crate::lexer::{PResult, TokenKind};
use crate::parser::{Op, Parser};
use crate::word::{Mode, plain_text};

enum Relation {
    Match { negated: bool },
    Regex,
    Binary(BinaryTest),
}

impl<'a> Parser<'a> {
    pub(crate) fn parse_test(&mut self, open_start: usize) -> PResult<CompoundKind> {
        self.in_test = true;
        let expr = self.test_or()?;
        let look = self.look()?;
        if !self.front_is_word("]]") {
            return Err(if look.op == Op::Eof {
                self.err(
                    true,
                    "E_UNEXPECTED_EOF",
                    "unterminated `[[`: expected `]]`",
                    (open_start, open_start + 2),
                    "add `]]` to close the `[[`",
                )
            } else {
                self.unexpected(look, "`]]`")
            });
        }
        self.bump();
        self.in_test = false;
        Ok(CompoundKind::Test(expr))
    }

    fn test_or(&mut self) -> PResult<TestExpr> {
        self.guarded(|p| {
            let mut lhs = p.test_and()?;
            while p.look()?.op == Op::OrIf {
                p.bump();
                lhs = TestExpr::Or(Box::new(lhs), Box::new(p.test_and()?));
            }
            Ok(lhs)
        })
    }

    fn test_and(&mut self) -> PResult<TestExpr> {
        let mut lhs = self.test_not()?;
        while self.look()?.op == Op::AndIf {
            self.bump();
            lhs = TestExpr::And(Box::new(lhs), Box::new(self.test_not()?));
        }
        Ok(lhs)
    }

    fn test_not(&mut self) -> PResult<TestExpr> {
        if self.look()?.op == Op::Word && self.front_is_word("!") {
            self.bump();
            let inner = self.guarded(|p| p.test_not())?;
            return Ok(TestExpr::Not(Box::new(inner)));
        }
        self.test_primary()
    }

    fn test_primary(&mut self) -> PResult<TestExpr> {
        let look = self.look()?;
        match look.op {
            Op::LParen => {
                self.bump();
                let inner = self.test_or()?;
                let close = self.look()?;
                if close.op != Op::RParen {
                    return Err(self.unexpected(close, "`)`"));
                }
                self.bump();
                Ok(inner)
            }
            Op::Word if !self.front_is_word("]]") => {
                let word = self.take_word("a test operand")?;
                self.test_after_word(word)
            }
            Op::Word => Err(self.err(
                false,
                "E_TEST_SYNTAX",
                "expected an expression before `]]`",
                (look.start, look.end),
                "put a test between `[[` and `]]`",
            )),
            _ => Err(self.unexpected(look, "a test expression")),
        }
    }

    fn take_operand(&mut self) -> PResult<Word> {
        let look = self.look()?;
        if self.front_is_word("]]") {
            return Err(self.err(
                false,
                "E_TEST_SYNTAX",
                "expected an operand before `]]`",
                (look.start, look.end),
                "give the operator a right-hand side",
            ));
        }
        self.take_word("a test operand")
    }

    fn front_relation(&self) -> Option<Relation> {
        match &self.ahead.as_ref()?.kind {
            TokenKind::Word(word) => match plain_text(word)? {
                "=" | "==" => Some(Relation::Match { negated: false }),
                "!=" => Some(Relation::Match { negated: true }),
                "=~" => Some(Relation::Regex),
                text => BinaryTest::parse(text).map(Relation::Binary),
            },
            TokenKind::Redirect {
                kind: RedirectKind::Read,
                ..
            } => Some(Relation::Binary(BinaryTest::StrLt)),
            TokenKind::Redirect {
                kind: RedirectKind::Write,
                ..
            } => Some(Relation::Binary(BinaryTest::StrGt)),
            _ => None,
        }
    }

    fn test_after_word(&mut self, word: Word) -> PResult<TestExpr> {
        let next = self.look()?;
        if let Some(relation) = self.front_relation() {
            self.bump();
            return Ok(match relation {
                Relation::Match { negated } => TestExpr::Match {
                    negated,
                    subject: word,
                    pattern: self.take_operand()?,
                },
                Relation::Regex => {
                    self.blanks(true, false);
                    let start = self.pos;
                    let pattern = self.word(Mode::Regex)?;
                    if pattern.parts.is_empty() {
                        return Err(self.err(
                            false,
                            "E_TEST_SYNTAX",
                            "expected a regular expression after `=~`",
                            (start, start),
                            "",
                        ));
                    }
                    TestExpr::Regex {
                        subject: word,
                        pattern,
                    }
                }
                Relation::Binary(op) => TestExpr::Binary(op, word, self.take_operand()?),
            });
        }
        if let Some(op) = plain_text(&word).and_then(UnaryTest::parse)
            && next.op == Op::Word
            && !self.front_is_word("]]")
        {
            return Ok(TestExpr::Unary(op, self.take_word("a test operand")?));
        }
        Ok(TestExpr::NonEmpty(word))
    }
}
