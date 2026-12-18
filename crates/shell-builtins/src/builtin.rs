use std::io::{self, BufRead, BufReader, Read};

use shell_kernel::Session;
use shell_value::{Column, Status, StructuredDiagnostic, Value};

use crate::sink::Sink;

pub type Run = Result<Value, StructuredDiagnostic>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputMode {
    None,
    Lines,
    Table,
    Bytes,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Placement {
    Any,
    SoleStage,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TxPolicy {
    Track,
    Skip,
}

#[derive(Debug, Clone, Copy)]
pub struct Flag {
    pub short: Option<char>,
    pub long: &'static str,
    pub value: bool,
    pub help: &'static str,
    pub single_dash: bool,
    pub numeric: bool,
}

impl Flag {
    const fn new(short: Option<char>, long: &'static str, value: bool, help: &'static str) -> Self {
        Self {
            short,
            long,
            value,
            help,
            single_dash: false,
            numeric: false,
        }
    }

    pub const fn switch(short: char, long: &'static str, help: &'static str) -> Self {
        Self::new(Some(short), long, false, help)
    }

    pub const fn long_switch(long: &'static str, help: &'static str) -> Self {
        Self::new(None, long, false, help)
    }

    pub const fn short_switch(short: char, help: &'static str) -> Self {
        Self::new(Some(short), "", false, help)
    }

    pub const fn valued(short: char, long: &'static str, help: &'static str) -> Self {
        Self::new(Some(short), long, true, help)
    }

    pub const fn long_valued(long: &'static str, help: &'static str) -> Self {
        Self::new(None, long, true, help)
    }

    pub const fn predicate(long: &'static str, help: &'static str) -> Self {
        let mut flag = Self::new(None, long, true, help);
        flag.single_dash = true;
        flag
    }

    pub const fn with_short(mut self, short: char) -> Self {
        self.short = Some(short);
        self
    }

    pub const fn numeric(mut self) -> Self {
        self.numeric = true;
        self
    }

    pub fn is(&self, key: &str) -> bool {
        let mut chars = key.chars();
        match (chars.next(), chars.next()) {
            (Some(c), None) if self.short == Some(c) => true,
            _ => !self.long.is_empty() && self.long == key,
        }
    }

    pub fn spellings(&self) -> impl Iterator<Item = String> {
        let short = self.short.map(|c| format!("-{c}"));
        let long = (!self.long.is_empty()).then(|| {
            if self.single_dash {
                format!("-{}", self.long)
            } else {
                format!("--{}", self.long)
            }
        });
        short.into_iter().chain(long)
    }
}

pub fn flag_spellings(flags: &[Flag]) -> Vec<String> {
    flags.iter().flat_map(Flag::spellings).collect()
}

macro_rules! builtin {
    (@reads_input $hook:path) => {
        fn reads_input(&self, args: &[String]) -> bool {
            $hook(args)
        }
    };
    (@read_bound $hook:path) => {
        fn read_bound(&self, args: &[String]) -> Option<$crate::builtin::ReadBound> {
            $hook(args)
        }
    };
    (@text_writes $hook:path) => {
        fn text_writes(&self, args: &[String]) -> Option<Vec<String>> {
            $hook(args)
        }
    };
    (@unsupported_option $hook:path) => {
        fn unsupported_option(&self, args: &[String]) -> Option<String> {
            $hook(self.signature(), args)
        }
    };
    ($struct:ident, $sig:expr, $run:path $(, $hook:ident = $path:path)*) => {
        pub(super) struct $struct;

        impl $crate::builtin::Builtin for $struct {
            fn signature(&self) -> &'static $crate::builtin::Signature {
                $sig
            }

            fn run(
                &self,
                session: &mut shell_kernel::Session,
                args: &[String],
                input: shell_value::Value,
            ) -> $crate::builtin::Run {
                $run(session, args, input)
            }

            $($crate::builtin::builtin!(@$hook $path);)*
        }
    };
}
pub(crate) use builtin;

macro_rules! simple {
    ($struct:ident, $sig:expr, $run:path) => {
        pub(super) struct $struct;

        impl $crate::builtin::Builtin for $struct {
            fn signature(&self) -> &'static $crate::builtin::Signature {
                $sig
            }

            fn run(
                &self,
                session: &mut shell_kernel::Session,
                args: &[String],
                _input: shell_value::Value,
            ) -> $crate::builtin::Run {
                $run(session, args)
            }
        }
    };
}
pub(crate) use simple;

macro_rules! alone {
    ($struct:ident, $sig:expr, $run_alone:path) => {
        pub(super) struct $struct;

        impl $crate::builtin::Builtin for $struct {
            fn signature(&self) -> &'static $crate::builtin::Signature {
                $sig
            }

            fn run(
                &self,
                _session: &mut shell_kernel::Session,
                _args: &[String],
                _input: shell_value::Value,
            ) -> $crate::builtin::Run {
                Err($crate::builtins::common::sole_stage_only($sig))
            }

            fn run_alone(
                &self,
                session: &mut shell_kernel::Session,
                args: &[String],
                sink: &$crate::sink::Sink,
            ) -> shell_value::Status {
                $run_alone(session, args, sink)
            }
        }
    };
}
pub(crate) use alone;

#[derive(Debug)]
pub struct Signature {
    pub name: &'static str,
    pub aliases: &'static [&'static str],
    pub description: &'static str,
    pub flags: &'static [Flag],
    pub columns: &'static [Column],
    pub input: InputMode,
    pub placement: Placement,
    pub tx: TxPolicy,
    pub strict_options: bool,
    pub takes_arguments: bool,
    pub write_error: Status,
}

impl Signature {
    pub const BASE: Self = Self {
        name: "",
        aliases: &[],
        description: "",
        flags: &[],
        columns: &[],
        input: InputMode::None,
        placement: Placement::Any,
        tx: TxPolicy::Track,
        strict_options: false,
        takes_arguments: true,
        write_error: Status::FAILURE,
    };

    pub fn column_names(&self) -> impl Iterator<Item = &'static str> {
        self.columns.iter().map(Column::name)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadBound {
    Bytes(u64),
    Lines(u64),
}

impl ReadBound {
    pub(crate) fn read(self, reader: impl Read) -> io::Result<Vec<u8>> {
        let mut bytes = Vec::new();
        match self {
            Self::Bytes(n) => {
                reader.take(n).read_to_end(&mut bytes)?;
            }
            Self::Lines(n) => {
                let mut buf = BufReader::new(reader);
                for _ in 0..n {
                    if buf.read_until(b'\n', &mut bytes)? == 0 {
                        break;
                    }
                }
            }
        }
        Ok(bytes)
    }
}

pub trait Builtin: Sync {
    fn signature(&self) -> &'static Signature;

    fn reads_input(&self, _args: &[String]) -> bool {
        self.signature().input != InputMode::None
    }

    fn read_bound(&self, _args: &[String]) -> Option<ReadBound> {
        None
    }

    fn text_writes(&self, _args: &[String]) -> Option<Vec<String>> {
        None
    }

    fn unsupported_option(&self, args: &[String]) -> Option<String> {
        crate::args::Args::unknown_option(self.signature(), args)
    }

    fn run(
        &self,
        session: &mut Session,
        args: &[String],
        input: Value,
    ) -> Result<Value, StructuredDiagnostic>;

    fn run_alone(&self, _session: &mut Session, _args: &[String], _sink: &Sink) -> Status {
        Status::USAGE
    }
}
