pub mod args;
mod arith;
pub mod builtin;
pub mod builtins;
mod compound;
mod cond;
mod detach;
pub mod diagnostics;
mod expand;
pub mod pipeline;
mod redirect;
pub mod sink;
pub mod subkernel;
mod traps;
pub mod walk;
pub mod wiring;

pub use builtin::{Builtin, Flag, InputMode, Placement, Signature, TxPolicy, flag_spellings};
pub use builtins::{REGISTRY, catalog, lookup};
pub use detach::STATE_FD;
pub use expand::{PatternOp, expand_words_without_effects, pattern_op};
pub use pipeline::{Ctx, Flow, KILLED_STATUS, NETWORK_COMMANDS, run_program};
pub use redirect::writes_file;
pub use shell_kernel::Chunk;
pub use sink::Sink;
pub use traps::finish;

pub const INTERPRETER_BUILTINS: [&str; 1] = ["exec"];
