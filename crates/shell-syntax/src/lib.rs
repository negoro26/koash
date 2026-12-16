pub mod alias;
mod arith;
pub mod ast;
mod cond;
mod heredoc;
pub mod lexer;
pub mod parser;
pub mod reserved;
mod scan;
pub mod span;
mod word;

pub use alias::expand_aliases;
pub use arith::parse_arith;
pub use ast::{
    Assignment, Command, ListItem, ListOp, Pipeline, Program, RedirectKind, Redirection,
    SimpleCommand, Word, WordPart,
};
pub use lexer::{Lexer, SyntaxError, Token, TokenKind, line_continues};
pub use parser::Parser;
pub use span::Span;

pub fn parse(input: &str) -> Result<Program, SyntaxError> {
    Parser::parse(input)
}

pub fn tokenize(input: &str) -> Result<Vec<Token>, SyntaxError> {
    Lexer::new(input).tokenize_all()
}
