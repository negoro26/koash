use crate::value::{Code, StructuredDiagnostic};
use shell_syntax::SyntaxError;

#[cold]
pub(crate) fn diag(code: Code, message: impl Into<String>) -> StructuredDiagnostic {
    StructuredDiagnostic::new(code, message, None, None)
}

#[cold]
pub(crate) fn diag_cause(
    code: Code,
    what: &str,
    cause: impl std::fmt::Display,
) -> StructuredDiagnostic {
    diag(code, format!("{what}: {cause}"))
}

pub fn line_and_column(source: &str, offset: usize) -> (usize, usize) {
    let before = source.get(..offset).unwrap_or(source);
    let line = before.matches('\n').count() + 1;
    let column = before
        .rsplit_once('\n')
        .map_or(before, |(_, tail)| tail)
        .chars()
        .count()
        + 1;
    (line, column)
}

pub fn syntax_error_line(file: &str, source: &str, err: &SyntaxError) -> String {
    syntax_error_line_from(file, source, 1, err)
}

pub fn syntax_error_line_from(
    file: &str,
    source: &str,
    first_line: usize,
    err: &SyntaxError,
) -> String {
    let (line, column) = line_and_column(source, err.span.start);
    let line = line + first_line - 1;
    let mut text = format!("{file}:{line}:{column}: {} ({})", err.message, err.code);
    if let Some(hint) = &err.hint {
        text.push_str("\n  hint: ");
        text.push_str(hint);
    }
    text
}
