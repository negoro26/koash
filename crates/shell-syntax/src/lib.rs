pub mod alias;
mod arith;
pub mod ast;
mod code;
mod cond;
mod heredoc;
pub mod lexer;
pub mod parser;
pub mod reserved;
mod scan;
pub mod span;
mod status;
mod word;

pub use alias::expand_aliases;
pub use arith::{completed_operands, parse_expanded_arith};
pub use ast::{
    Assignment, Command, ListItem, ListOp, Pipeline, Program, RedirectKind, Redirection,
    SimpleCommand, Word, WordPart,
};
pub use code::Code;
pub use heredoc::{close_heredocs, continues};
pub use lexer::{SyntaxError, Token, TokenKind, needs_more_input};
pub use parser::Parser;
pub use scan::word_list;
pub use span::Span;
pub use status::Status;
pub use word::{ansi_decode, parse_prompt};

pub fn parse(input: &str) -> Result<Program, SyntaxError> {
    Parser::parse(input)
}

pub fn tokenize(input: &str) -> Result<Vec<Token>, SyntaxError> {
    Parser::tokenize(input)
}
