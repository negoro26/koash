use serde::{Serialize, Serializer};

use crate::status::Status;

macro_rules! codes {
    ($($variant:ident => $wire:literal,)*) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum Code {
            $($variant),*
        }

        impl Code {
            pub const fn as_str(self) -> &'static str {
                match self {
                    $(Self::$variant => $wire),*
                }
            }
        }
    };
}

codes! {
    Alias => "E_ALIAS",
    Args => "E_ARGS",
    Arith => "E_ARITH",
    Assign => "E_ASSIGN",
    BadAssign => "E_BAD_ASSIGN",
    BadFd => "E_BAD_FD",
    BadForVar => "E_BAD_FOR_VAR",
    BadSubst => "E_BAD_SUBST",
    Cat => "E_CAT",
    Cd => "E_CD",
    Cp => "E_CP",
    Cwd => "E_CWD",
    Decl => "E_DECL",
    Declare => "E_DECLARE",
    Dirstack => "E_DIRSTACK",
    ExpectedCommand => "E_EXPECTED_COMMAND",
    ExpectedPipeCmd => "E_EXPECTED_PIPE_CMD",
    ExpectedRedirTarget => "E_EXPECTED_REDIR_TARGET",
    Export => "E_EXPORT",
    Find => "E_FIND",
    Func => "E_FUNC",
    FuncBody => "E_FUNC_BODY",
    FuncName => "E_FUNC_NAME",
    Getcwd => "E_GETCWD",
    Getopts => "E_GETOPTS",
    GetoptsEnd => "E_GETOPTS_END",
    Glob => "E_GLOB",
    Grep => "E_GREP",
    GrepNomatch => "E_GREP_NOMATCH",
    GrepSilent => "E_GREP_SILENT",
    Hash => "E_HASH",
    HashMismatch => "E_HASH_MISMATCH",
    History => "E_HISTORY",
    InvalidAnchor => "E_INVALID_ANCHOR",
    Json => "E_JSON",
    Kill => "E_KILL",
    Killed => "E_KILLED",
    Local => "E_LOCAL",
    Ls => "E_LS",
    Mapfile => "E_MAPFILE",
    Mkdir => "E_MKDIR",
    Mv => "E_MV",
    Nesting => "E_NESTING",
    NotExecutable => "E_NOT_EXECUTABLE",
    NotFound => "E_NOT_FOUND",
    Param => "E_PARAM",
    PatchRead => "E_PATCH_READ",
    PatchWrite => "E_PATCH_WRITE",
    Pipe => "E_PIPE",
    Placement => "E_PLACEMENT",
    Printf => "printf",
    Procsubst => "E_PROCSUBST",
    Ps => "E_PS",
    Pwd => "E_PWD",
    RawMode => "E_RAW_MODE",
    Read => "E_READ",
    Readonly => "E_READONLY",
    ReadEof => "E_READ_EOF",
    ReadTimeout => "E_READ_TIMEOUT",
    Redir => "E_REDIR",
    Regex => "E_REGEX",
    Restore => "E_RESTORE",
    Rm => "E_RM",
    Rollback => "E_ROLLBACK",
    RpcMethod => "E_RPC_METHOD",
    RpcParams => "E_RPC_PARAMS",
    RpcParse => "E_RPC_PARSE",
    RpcRead => "E_RPC_READ",
    RpcSer => "E_RPC_SER",
    RpcThread => "E_RPC_THREAD",
    RpcWrite => "E_RPC_WRITE",
    SessionBusy => "E_SESSION_BUSY",
    SessionNotFound => "E_SESSION_NOT_FOUND",
    Shift => "E_SHIFT",
    ShiftRange => "E_SHIFT_RANGE",
    Signal => "E_SIGNAL",
    Snapshot => "E_SNAPSHOT",
    SocketAccept => "E_SOCKET_ACCEPT",
    SocketBind => "E_SOCKET_BIND",
    SocketThread => "E_SOCKET_THREAD",
    Spawn => "E_SPAWN",
    Stat => "E_STAT",
    State => "E_STATE",
    Stdin => "E_STDIN",
    Subscript => "E_SUBSCRIPT",
    Tee => "E_TEE",
    TermEvent => "E_TERM_EVENT",
    TermPoll => "E_TERM_POLL",
    TermWrite => "E_TERM_WRITE",
    Test => "E_TEST",
    TestSyntax => "E_TEST_SYNTAX",
    Thread => "E_THREAD",
    Tty => "E_TTY",
    TxNotFound => "E_TX_NOT_FOUND",
    TxOpaque => "E_TX_OPAQUE",
    Umask => "E_UMASK",
    Unbound => "E_UNBOUND",
    Unclosed => "E_UNCLOSED",
    UnclosedArith => "E_UNCLOSED_ARITH",
    UnclosedBacktick => "E_UNCLOSED_BACKTICK",
    UnclosedBrace => "E_UNCLOSED_BRACE",
    UnclosedDoubleQuote => "E_UNCLOSED_DOUBLE_QUOTE",
    UnclosedSingleQuote => "E_UNCLOSED_SINGLE_QUOTE",
    UnclosedSubst => "E_UNCLOSED_SUBST",
    UnexpectedEof => "E_UNEXPECTED_EOF",
    UnexpectedToken => "E_UNEXPECTED_TOKEN",
    Unsupported => "E_UNSUPPORTED",
    UnterminatedHeredoc => "E_UNTERMINATED_HEREDOC",
    GetoptsWarning => "W_GETOPTS",
    UnsupportedWarning => "W_UNSUPPORTED",
}

impl Code {
    pub const fn status(self) -> Status {
        match self {
            Self::Args | Self::Ls | Self::Grep | Self::GrepSilent => Status::USAGE,
            Self::Killed => Status::KILLED,
            Self::ReadTimeout => Status::READ_TIMEOUT,
            Self::GetoptsWarning | Self::UnsupportedWarning => Status::OK,
            _ => Status::FAILURE,
        }
    }

    pub const fn prints(self) -> bool {
        !matches!(
            self,
            Self::ReadEof
                | Self::ReadTimeout
                | Self::ShiftRange
                | Self::GetoptsEnd
                | Self::GrepNomatch
                | Self::GrepSilent
        )
    }
}

impl std::fmt::Display for Code {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl Serialize for Code {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}
