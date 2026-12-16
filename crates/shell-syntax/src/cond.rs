use crate::ast::{BinaryTest, CompoundKind, RedirectKind, TestExpr, UnaryTest, Word};
use crate::lexer::{PResult, Tok, TokenKind};
use crate::parser::{Op, Parser};
use crate::word::plain_text;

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
                self.eof_err(
                    "E_UNEXPECTED_EOF",
                    "unterminated `[[`: expected `]]`",
                    open_start,
                    open_start + 2,
                    Some("add `]]` to close the `[[`"),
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
                let rhs = p.test_and()?;
                lhs = TestExpr::Or(Box::new(lhs), Box::new(rhs));
            }
            Ok(lhs)
        })
    }

    fn test_and(&mut self) -> PResult<TestExpr> {
        let mut lhs = self.test_not()?;
        while self.look()?.op == Op::AndIf {
            self.bump();
            let rhs = self.test_not()?;
            lhs = TestExpr::And(Box::new(lhs), Box::new(rhs));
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
                "E_TEST_SYNTAX",
                "expected an expression before `]]`",
                look.start,
                look.end,
                Some("put a test between `[[` and `]]`"),
            )),
            _ => Err(self.unexpected(look, "a test expression")),
        }
    }

    fn take_operand(&mut self) -> PResult<Word> {
        let look = self.look()?;
        if self.front_is_word("]]") {
            return Err(self.err(
                "E_TEST_SYNTAX",
                "expected an operand before `]]`",
                look.start,
                look.end,
                Some("give the operator a right-hand side"),
            ));
        }
        self.take_word("a test operand")
    }

    fn front_relation(&self) -> Option<Relation> {
        match self.ahead.front()? {
            Tok {
                kind: TokenKind::Word(word),
                ..
            } => match plain_text(word)? {
                "=" | "==" => Some(Relation::Match { negated: false }),
                "!=" => Some(Relation::Match { negated: true }),
                "=~" => Some(Relation::Regex),
                text => BinaryTest::parse(text).map(Relation::Binary),
            },
            Tok {
                kind:
                    TokenKind::Redirect {
                        kind: RedirectKind::Read,
                        ..
                    },
                ..
            } => Some(Relation::Binary(BinaryTest::StrLt)),
            Tok {
                kind:
                    TokenKind::Redirect {
                        kind: RedirectKind::Write,
                        ..
                    },
                ..
            } => Some(Relation::Binary(BinaryTest::StrGt)),
            _ => None,
        }
    }

    fn test_after_word(&mut self, word: Word) -> PResult<TestExpr> {
        let next = self.look()?;
        if let Some(relation) = self.front_relation() {
            self.bump();
            return match relation {
                Relation::Match { negated } => {
                    let pattern = self.take_operand()?;
                    Ok(TestExpr::Match {
                        negated,
                        subject: word,
                        pattern,
                    })
                }
                Relation::Regex => {
                    let pattern = self.lex_regex_word()?;
                    Ok(TestExpr::Regex {
                        subject: word,
                        pattern,
                    })
                }
                Relation::Binary(op) => {
                    let rhs = self.take_operand()?;
                    Ok(TestExpr::Binary(op, word, rhs))
                }
            };
        }
        if let Some(op) = plain_text(&word).and_then(UnaryTest::parse)
            && next.op == Op::Word
            && !self.front_is_word("]]")
        {
            let operand = self.take_word("a test operand")?;
            return Ok(TestExpr::Unary(op, operand));
        }
        Ok(TestExpr::NonEmpty(word))
    }
}
