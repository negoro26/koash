use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use shell_syntax::ast::{Command, Name};
use shell_value::StructuredDiagnostic;

use crate::io::Fds;
use crate::session::{Flow, Function, Options, Session};
use crate::vars::{FrameKind, VarsSnapshot};

struct Saved {
    positional: Vec<String>,
    functions: Arc<BTreeMap<Name, Function>>,
    cwd: PathBuf,
    dir_stack: Vec<PathBuf>,
    aliases: BTreeMap<String, String>,
    traps: BTreeMap<String, String>,
    fds: Fds,
    options: Options,
    exit_request: Option<i32>,
    owns_process: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChildState {
    vars: VarsSnapshot,
    functions: String,
    cwd: PathBuf,
    dir_stack: Vec<PathBuf>,
    aliases: BTreeMap<String, String>,
    options: Options,
    last_status: i32,
    last_background: Option<i32>,
}

impl ChildState {
    pub fn write_to(&self, writer: impl std::io::Write) -> Result<(), StructuredDiagnostic> {
        serde_json::to_writer(writer, self)
            .map_err(|e| StructuredDiagnostic::new("E_STATE", e.to_string(), None, None))
    }

    pub fn read_from(reader: impl std::io::Read) -> Result<Self, StructuredDiagnostic> {
        serde_json::from_reader(std::io::BufReader::new(reader))
            .map_err(|e| StructuredDiagnostic::new("E_STATE", e.to_string(), None, None))
    }
}

impl Session {
    fn enter_scope(&mut self) -> Saved {
        let saved = Saved {
            positional: self.vars.positional().to_vec(),
            functions: Arc::clone(&self.functions),
            cwd: self.cwd.clone(),
            dir_stack: self.dir_stack.clone(),
            aliases: self.aliases.clone(),
            traps: std::mem::take(&mut self.traps),
            fds: self.fds.clone(),
            options: self.options(),
            exit_request: self.exit_request.take(),
            owns_process: std::mem::replace(&mut self.owns_process, false),
        };
        self.vars.push_frame(FrameKind::Isolated);
        saved
    }

    fn leave_scope(&mut self, saved: Saved, status: i32) {
        self.vars.pop_frame();
        self.vars.set_positional(saved.positional);
        self.functions = saved.functions;
        self.cwd = saved.cwd;
        self.dir_stack = saved.dir_stack;
        self.aliases = saved.aliases;
        self.traps = saved.traps;
        self.fds = saved.fds;
        self.set_options(saved.options);
        self.exit_request = saved.exit_request;
        self.owns_process = saved.owns_process;
        self.flow = Flow::Next;
        self.last_status = status;
    }

    pub fn scoped(&mut self, body: impl FnOnce(&mut Session) -> i32) -> i32 {
        let saved = self.enter_scope();
        let status = body(self);
        self.leave_scope(saved, status);
        status
    }

    pub fn child_state(&self) -> ChildState {
        let mut functions = String::new();
        for function in self.functions.values() {
            functions.push_str(function.text());
            functions.push('\n');
        }
        ChildState {
            vars: self.vars.snapshot(),
            functions,
            cwd: self.cwd.clone(),
            dir_stack: self.dir_stack.clone(),
            aliases: self.aliases.clone(),
            options: self.options(),
            last_status: self.last_status,
            last_background: self.vars.last_background(),
        }
    }

    pub fn adopt_state(&mut self, state: ChildState) -> Result<(), StructuredDiagnostic> {
        let definitions = shell_syntax::parse(&state.functions)?;
        let source: Arc<str> = Arc::from(definitions.source.as_str());
        for item in &definitions.items {
            for command in &item.pipeline.commands {
                if let Command::Function(def) = command {
                    self.define_function(
                        def.name.clone(),
                        Function {
                            def: Arc::new(def.clone()),
                            source: Arc::clone(&source),
                        },
                    );
                }
            }
        }
        self.vars = crate::vars::Vars::from_snapshot(state.vars);
        if let Some(pid) = state.last_background {
            self.vars.set_last_background(pid);
        }
        self.cwd = state.cwd;
        self.dir_stack = state.dir_stack;
        self.aliases = state.aliases;
        self.set_options(state.options);
        self.last_status = state.last_status;
        Ok(())
    }
}
