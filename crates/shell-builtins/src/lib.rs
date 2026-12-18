pub mod args;
mod arith;
pub mod builtin;
pub mod builtins;
mod compound;
mod cond;
mod detach;
pub mod diagnostics;
mod expand;
mod fuse;
pub mod pipeline;
mod procsubst;
mod quote;
mod redirect;
pub mod sink;
mod timing;
mod traps;
pub mod walk;
pub mod wiring;

pub use builtin::{Builtin, Flag, InputMode, Placement, Signature, TxPolicy, flag_spellings};
pub use builtins::{
    REGISTRY, catalog, dry_run_read_refusal, lookup, runs_system_program_on_text, would_defer,
};
pub use detach::STATE_FD;
pub use expand::expand_words_without_effects;
pub use pipeline::{Ctx, Flow, NETWORK_COMMANDS, run_program};
pub use redirect::writes_file;
pub use shell_kernel::Chunk;
pub use sink::{Base, Sink};
pub use traps::finish;

pub const INTERPRETER_BUILTINS: [&str; 1] = ["exec"];
