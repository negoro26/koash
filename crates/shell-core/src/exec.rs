pub mod args;
pub mod arith;
pub mod builtin;
mod compound;
pub mod cond;
mod coproc;
pub mod detach;
pub mod diagnostics;
pub mod expand;
mod formats;
pub mod pipeline;
pub mod quote;
pub mod redirect;
mod select;
pub mod sink;
mod spell;
pub mod stages;
mod timing;
mod transform;
pub mod traps;
pub mod walk;
pub mod wiring;
mod xtrace;

pub use builtin::{
    Builtin, EMPTY_REGISTRY, EmptyRegistry, Flag, FusedStage, InputMode, Placement, ReadBound,
    Registry, Run, Signature, TxPolicy, catalog, flag_spellings,
};
pub use detach::STATE_FD;
pub use expand::expand_words_without_effects;
pub use pipeline::{
    Ctx, Flow, NETWORK_COMMANDS, Stage, run_last_program, run_parsed, run_program, run_text,
};
pub use redirect::writes_file;
pub use sink::{Base, Sink, StreamOut, Terminal, TerminalRender, open_stdin_reader};
pub use traps::finish;

pub const INTERPRETER_BUILTINS: [&str; 1] = ["exec"];
