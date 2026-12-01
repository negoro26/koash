pub mod alias;
pub mod ast;
pub mod lexer;
pub mod parser;
pub mod span;

pub use alias::expand_aliases;
pub use ast::{
    Assignment, BracketToken, Command, ListItem, ListOp, ParamOp, Pipeline, Program, RedirectKind,
    Redirection, SimpleCommand, Word, WordPart,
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
