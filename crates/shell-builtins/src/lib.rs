pub mod builtins;
mod fuse;

pub use builtins::{BUILTINS, Builtins, REGISTRY, dry_run_read_refusal, lookup};

macro_rules! builtin {
    (@reads_input $hook:path) => {
        fn reads_input(&self, args: &[String]) -> bool {
            $hook(args)
        }
    };
    (@streams_stdin $hook:path) => {
        fn streams_stdin(&self, args: &[String], wants_text: bool) -> bool {
            $hook(args, wants_text)
        }
    };
    (@relays_stdin $hook:path) => {
        fn relays_stdin(&self, args: &[String]) -> bool {
            $hook(args)
        }
    };
    (@raw_option $hook:path) => {
        fn raw_option(&self, session: &shell_core::Session, args: &[String]) -> Option<&'static str> {
            $hook(session, args)
        }
    };
    (@read_bound $hook:path) => {
        fn read_bound(&self, args: &[String]) -> Option<shell_core::exec::ReadBound> {
            $hook(args)
        }
    };
    (@output_files $hook:path) => {
        fn output_files(
            &self,
            session: &mut shell_core::Session,
            args: &[String],
            wants_text: bool,
        ) -> Option<Vec<std::fs::File>> {
            $hook(session, args, wants_text)
        }
    };
    (@text_writes $hook:path) => {
        fn text_writes(&self, args: &[String]) -> Option<Vec<String>> {
            $hook(args)
        }
    };
    (@system_text $hook:path) => {
        fn system_text(&self, args: &[String]) -> bool {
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

        impl shell_core::exec::Builtin for $struct {
            fn signature(&self) -> &'static shell_core::exec::Signature {
                $sig
            }

            fn run(
                &self,
                session: &mut shell_core::Session,
                args: &[String],
                input: shell_core::value::Value,
            ) -> shell_core::exec::Run {
                $run(session, args, input)
            }

            $($crate::builtin!(@$hook $path);)*
        }
    };
}
pub(crate) use builtin;

macro_rules! simple {
    ($struct:ident, $sig:expr, $run:path) => {
        pub(super) struct $struct;

        impl shell_core::exec::Builtin for $struct {
            fn signature(&self) -> &'static shell_core::exec::Signature {
                $sig
            }

            fn run(
                &self,
                session: &mut shell_core::Session,
                args: &[String],
                _input: shell_core::value::Value,
            ) -> shell_core::exec::Run {
                $run(session, args)
            }
        }
    };
}
pub(crate) use simple;

macro_rules! alone {
    ($struct:ident, $sig:expr, $run_alone:path) => {
        pub(super) struct $struct;

        impl shell_core::exec::Builtin for $struct {
            fn signature(&self) -> &'static shell_core::exec::Signature {
                $sig
            }

            fn run(
                &self,
                _session: &mut shell_core::Session,
                _args: &[String],
                _input: shell_core::value::Value,
            ) -> shell_core::exec::Run {
                Err($crate::builtins::common::sole_stage_only($sig))
            }

            fn run_alone(
                &self,
                session: &mut shell_core::Session,
                args: &[String],
                sink: &shell_core::exec::Sink,
                _registry: &'static dyn shell_core::exec::Registry,
            ) -> shell_core::value::Status {
                $run_alone(session, args, sink)
            }
        }
    };
    ($struct:ident, $sig:expr, $run_alone:path, registry) => {
        pub(super) struct $struct;

        impl shell_core::exec::Builtin for $struct {
            fn signature(&self) -> &'static shell_core::exec::Signature {
                $sig
            }

            fn run(
                &self,
                _session: &mut shell_core::Session,
                _args: &[String],
                _input: shell_core::value::Value,
            ) -> shell_core::exec::Run {
                Err($crate::builtins::common::sole_stage_only($sig))
            }

            fn run_alone(
                &self,
                session: &mut shell_core::Session,
                args: &[String],
                sink: &shell_core::exec::Sink,
                registry: &'static dyn shell_core::exec::Registry,
            ) -> shell_core::value::Status {
                $run_alone(session, args, sink, registry)
            }
        }
    };
}
pub(crate) use alone;
