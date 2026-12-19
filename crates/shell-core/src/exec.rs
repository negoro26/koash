pub mod args;
pub mod arith;
pub mod builtin;
mod compound;
pub mod cond;
pub mod detach;
pub mod diagnostics;
pub mod expand;
mod fast_loop;
pub mod pipeline;
mod procsubst;
pub mod quote;
pub mod redirect;
pub mod sink;
mod timing;
pub mod traps;
pub mod walk;
pub mod wiring;

pub use builtin::{
    Builtin, EMPTY_REGISTRY, EmptyRegistry, Flag, FusedStage, InputMode, Placement, ReadBound,
    Registry, Run, Signature, TxPolicy, catalog, flag_spellings,
};
pub use detach::STATE_FD;
pub use expand::expand_words_without_effects;
pub use pipeline::{Ctx, Flow, NETWORK_COMMANDS, Stage, run_parsed, run_program, run_text};
pub use redirect::writes_file;
pub use sink::{Base, Sink, StreamOut, Terminal, TerminalRender, open_stdin_reader};
pub use traps::finish;

pub const INTERPRETER_BUILTINS: [&str; 1] = ["exec"];
