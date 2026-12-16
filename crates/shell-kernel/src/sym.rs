use std::path::Path;

use crate::{brace, pathname};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Raw,
    Value,
    Quoted,
    Break,
    Anchor,
}

#[derive(Clone, Copy, Debug)]
pub struct Sym {
    pub ch: char,
    pub kind: Kind,
}

pub fn brace_expand(syms: &[Sym]) -> Vec<Vec<Sym>> {
    brace::expand(syms)
}

pub fn has_glob_meta(syms: &[Sym]) -> bool {
    pathname::has_meta(syms)
}

pub fn pathname_expand(syms: &[Sym], cwd: &Path) -> Vec<String> {
    pathname::expand(syms, cwd)
}
