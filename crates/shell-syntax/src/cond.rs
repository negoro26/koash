use crate::ast::{BinaryTest, CompoundKind, RedirectKind, TestExpr, UnaryTest, Word};
use crate::code::Code;
use crate::lexer::{PResult, Skip, TokenKind};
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
        let op = self.look()?;
        if !self.eat_word("]]") {
            return Err(if op == Op::Eof {
                self.err(
                    true,
                    Code::UnexpectedEof,
                    "unterminated `[[`: expected `]]`",
                    (open_start, open_start + 2),
                    "add `]]` to close the `[[`",
                )
            } else {
                self.unexpected("`]]`")
            });
        }
        self.in_test = false;
        Ok(CompoundKind::Test(expr))
    }

    fn test_or(&mut self) -> PResult<TestExpr> {
        self.guarded(|p| {
            let first = p.test_and()?;
            if p.look()? != Op::OrIf {
                return Ok(first);
            }
            let mut terms = vec![first];
            while p.look()? == Op::OrIf {
                p.bump();
                terms.push(p.test_and()?);
            }
            Ok(TestExpr::Or(terms))
        })
    }

    fn test_and(&mut self) -> PResult<TestExpr> {
        let first = self.test_not()?;
        if self.look()? != Op::AndIf {
            return Ok(first);
        }
        let mut terms = vec![first];
        while self.look()? == Op::AndIf {
            self.bump();
            terms.push(self.test_not()?);
        }
        Ok(TestExpr::And(terms))
    }

    fn test_not(&mut self) -> PResult<TestExpr> {
        self.lead();
        self.look()?;
        if self.eat_word("!") {
            let inner = self.guarded(|p| p.test_not())?;
            return Ok(TestExpr::Not(Box::new(inner)));
        }
        self.test_primary()
    }

    fn test_primary(&mut self) -> PResult<TestExpr> {
        match self.look()? {
            Op::LParen => {
                self.bump();
                let inner = self.test_or()?;
                self.expect_close("`)`")?;
                Ok(inner)
            }
            Op::Word if !self.front_is_word("]]") => {
                let word = self.take_word("a test operand")?;
                self.test_after_word(word)
            }
            Op::Word => Err(self.err(
                false,
                Code::TestSyntax,
                "expected an expression before `]]`",
                self.front(),
                "put a test between `[[` and `]]`",
            )),
            _ => Err(self.unexpected("a test expression")),
        }
    }

    fn take_operand(&mut self) -> PResult<Word> {
        self.look()?;
        if self.front_is_word("]]") {
            return Err(self.err(
                false,
                Code::TestSyntax,
                "expected an operand before `]]`",
                self.front(),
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
            TokenKind::Redirect { kind, .. } => match kind {
                RedirectKind::Read => Some(Relation::Binary(BinaryTest::StrLt)),
                RedirectKind::Write => Some(Relation::Binary(BinaryTest::StrGt)),
                _ => None,
            },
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
                    self.blanks(Skip::Newlines);
                    let start = self.pos;
                    let pattern = self.word(Mode::Regex)?;
                    if pattern.parts.is_empty() {
                        return Err(self.err(
                            self.byte().is_none(),
                            Code::TestSyntax,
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
            && next == Op::Word
            && !self.front_is_word("]]")
        {
            return Ok(TestExpr::Unary(op, self.take_word("a test operand")?));
        }
        Ok(TestExpr::NonEmpty(word))
    }
}
