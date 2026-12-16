#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Opens,
    Delimiter,
    Context,
    Unsupported,
}

#[derive(Debug, Clone, Copy)]
pub struct Reserved {
    pub word: &'static str,
    pub role: Role,
    pub command_follows: bool,
}

const fn entry(word: &'static str, role: Role, command_follows: bool) -> Reserved {
    Reserved {
        word,
        role,
        command_follows,
    }
}

pub const RESERVED: &[Reserved] = &[
    entry("!", Role::Opens, true),
    entry("[[", Role::Opens, false),
    entry("]]", Role::Context, false),
    entry("{", Role::Opens, true),
    entry("}", Role::Delimiter, false),
    entry("case", Role::Opens, false),
    entry("coproc", Role::Unsupported, false),
    entry("do", Role::Delimiter, true),
    entry("done", Role::Delimiter, false),
    entry("elif", Role::Delimiter, true),
    entry("else", Role::Delimiter, true),
    entry("esac", Role::Delimiter, false),
    entry("fi", Role::Delimiter, false),
    entry("for", Role::Opens, false),
    entry("function", Role::Opens, false),
    entry("if", Role::Opens, true),
    entry("in", Role::Context, false),
    entry("then", Role::Delimiter, true),
    entry("until", Role::Opens, true),
    entry("while", Role::Opens, true),
];

pub fn lookup(word: &str) -> Option<&'static Reserved> {
    RESERVED.iter().find(|r| r.word == word)
}

pub fn command_follows(word: &str) -> bool {
    lookup(word).is_some_and(|r| r.command_follows)
}
