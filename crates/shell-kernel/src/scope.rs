use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use shell_syntax::ast::{FunctionDef, Name};

use crate::io::Fds;
use crate::session::Session;
use crate::vars::FrameKind;

struct Saved {
    positional: Vec<String>,
    functions: Arc<BTreeMap<Name, Arc<FunctionDef>>>,
    cwd: PathBuf,
    dir_stack: Vec<PathBuf>,
    aliases: BTreeMap<String, String>,
    traps: BTreeMap<String, String>,
    fds: Fds,
    errexit: bool,
    pipefail: bool,
    noglob: bool,
    nounset: bool,
    unbound_status: i32,
    should_exit: Option<i32>,
}

impl Session {
    pub fn scoped(&mut self, body: impl FnOnce(&mut Session) -> i32) -> i32 {
        let saved = Saved {
            positional: self.vars.positional().to_vec(),
            functions: Arc::clone(&self.functions),
            cwd: self.cwd.clone(),
            dir_stack: self.dir_stack.clone(),
            aliases: self.aliases.clone(),
            traps: self.traps.clone(),
            fds: self.fds.clone(),
            errexit: self.errexit,
            pipefail: self.pipefail,
            noglob: self.noglob,
            nounset: self.nounset,
            unbound_status: self.unbound_status,
            should_exit: self.should_exit.take(),
        };
        self.vars.push_frame(FrameKind::Isolated);
        let status = body(self);
        self.vars.pop_frame();
        self.vars.set_positional(saved.positional);
        self.functions = saved.functions;
        self.cwd = saved.cwd;
        self.dir_stack = saved.dir_stack;
        self.aliases = saved.aliases;
        self.traps = saved.traps;
        self.fds = saved.fds;
        self.errexit = saved.errexit;
        self.pipefail = saved.pipefail;
        self.noglob = saved.noglob;
        self.nounset = saved.nounset;
        self.unbound_status = saved.unbound_status;
        self.should_exit = saved.should_exit;
        self.last_status = status;
        status
    }
}
