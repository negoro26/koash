use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

use crate::value::{Code, SeenSecrets, Status, StructuredDiagnostic, TaintLevel};
use serde::{Deserialize, Serialize};
use shell_syntax::Span;
use shell_syntax::ast::Command;

use crate::policy::confine::Confinement;
use crate::policy::landlock::SandboxPolicy;
use crate::state::io::Fds;
use crate::state::options::Options;
use crate::state::session::{Flow, Function, Functions, JobNote, Session};
use crate::state::traps::{DEBUG, ERR, RETURN, Traps};
use crate::state::vars::{Computable, FrameKind, Identity, Vars, VarsSnapshot};
use crate::stored_path;

mod function_text {
    use super::*;
    use serde::de::Error;
    use serde::{Deserializer, Serializer};

    const EXPORT: &str = "export -f ";
    const SEAL: &str = "readonly -f ";

    pub fn serialize<S: Serializer>(
        functions: &Arc<Functions>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        let mut text = String::new();
        for (name, function) in &**functions {
            text.push_str(&function.text());
            text.push('\n');
            if function.exported {
                text.push_str(&format!("{EXPORT}{name}\n"));
            }
            if function.readonly {
                text.push_str(&format!("{SEAL}{name}\n"));
            }
        }
        serializer.serialize_str(&text)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Arc<Functions>, D::Error> {
        let program =
            shell_syntax::parse(&String::deserialize(deserializer)?).map_err(D::Error::custom)?;
        let source: Arc<str> = Arc::from(program.source.as_str());
        let mut functions = Functions::new();
        for item in program.items {
            let written = item.pipeline.span.slice(&source);
            if let Some(name) = written.strip_prefix(EXPORT)
                && let Some(function) = functions.get_mut(name)
            {
                Arc::make_mut(function).exported = true;
            }
            if let Some(name) = written.strip_prefix(SEAL)
                && let Some(function) = functions.get_mut(name)
            {
                Arc::make_mut(function).readonly = true;
            }
            for command in item.pipeline.commands {
                if let Command::Function(def) = command {
                    let function = Function {
                        def: Arc::new(def),
                        source: Arc::clone(&source),
                        file: None,
                        exported: false,
                        readonly: false,
                    };
                    functions.insert(function.def.name.clone(), Arc::new(function));
                }
            }
        }
        Ok(Arc::new(functions))
    }
}

mod limit_keys {
    use super::*;
    use serde::de::Error;
    use serde::{Deserializer, Serializer};

    pub fn serialize<S: Serializer>(
        limits: &BTreeMap<i32, u64>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        serializer.collect_map(
            limits
                .iter()
                .map(|(resource, soft)| (resource.to_string(), soft)),
        )
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<BTreeMap<i32, u64>, D::Error> {
        BTreeMap::<String, u64>::deserialize(deserializer)?
            .into_iter()
            .map(|(resource, soft)| {
                resource
                    .parse::<i32>()
                    .map(|resource| (resource, soft))
                    .map_err(D::Error::custom)
            })
            .collect()
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct SessionState {
    cwd: crate::state::cwd::Cwd,
    #[serde(with = "stored_path::list")]
    dir_stack: Vec<std::path::PathBuf>,
    aliases: BTreeMap<String, String>,
    options: Options,
    last_status: Status,
    umask: Option<u32>,
    #[serde(with = "limit_keys")]
    soft_limits: BTreeMap<i32, u64>,
    #[serde(with = "limit_keys")]
    hard_limits: BTreeMap<i32, u64>,
    #[serde(with = "function_text")]
    functions: Arc<Functions>,
    ignored_on_entry: HashSet<String>,
    announced: bool,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    traced: BTreeMap<String, String>,
    #[serde(skip_serializing_if = "is_zero")]
    trace_depth: u32,
    trace_shown: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    functions_name_pid: bool,
    #[serde(skip_serializing_if = "is_zero")]
    condition_depth: u32,
    #[serde(skip_serializing_if = "is_zero")]
    missing_handlers: u32,
}

fn is_zero(depth: &u32) -> bool {
    *depth == 0
}

/// What the parent has already reported about the command that a detached shell runs, so that
/// the shell does not report it again.
#[derive(Clone, Copy, Default)]
pub(crate) struct Shown {
    /// the DEBUG and ERR traps
    pub announced: bool,
    /// the `set -x` line
    pub traced: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionSnapshot {
    #[serde(flatten)]
    state: SessionState,
    vars: VarsSnapshot,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sandbox: Option<SandboxPolicy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    identity: Option<Identity>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    jobs: Vec<JobNote>,
}

impl SessionSnapshot {
    pub fn write_to(&self, writer: impl std::io::Write) -> Result<(), StructuredDiagnostic> {
        serde_json::to_writer(writer, self)
            .map_err(|e| StructuredDiagnostic::new(Code::State, e.to_string(), None, None))
    }

    pub fn read_from(mut reader: impl std::io::Read) -> Result<Self, StructuredDiagnostic> {
        let mut text = String::new();
        reader
            .read_to_string(&mut text)
            .map_err(|e| StructuredDiagnostic::new(Code::State, e.to_string(), None, None))?;
        serde_json::from_str(&text)
            .map_err(|e| StructuredDiagnostic::new(Code::State, e.to_string(), None, None))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ForkImage {
    pub(crate) snapshot: SessionSnapshot,
    pub(crate) traps: BTreeMap<String, String>,
    pub(crate) taint: TaintLevel,
    pub(crate) seen_secrets: SeenSecrets,
    #[serde(with = "stored_path")]
    pub(crate) origin: std::path::PathBuf,
    pub(crate) ledger_next_id: usize,
    pub(crate) isolated: bool,
}

impl ForkImage {
    pub fn origin(&self) -> &std::path::Path {
        &self.origin
    }
}

struct Saved {
    state: SessionState,
    positional: Vec<String>,
    traps: Traps,
    fds: Fds,
    exit_request: Option<Status>,
    owns_process: bool,
    shell: u32,
    jobs_from: usize,
    last_background: Option<i32>,
    command: Span,
    computable: Computable,
    level: i32,
}

impl Session {
    pub(crate) fn state(&self) -> SessionState {
        SessionState {
            cwd: self.cwd.clone(),
            dir_stack: self.dir_stack.clone(),
            aliases: self.aliases.clone(),
            options: self.options,
            last_status: self.last_status,
            umask: Some(self.umask),
            soft_limits: self.soft_limits.clone(),
            hard_limits: self.hard_limits.clone(),
            functions: Arc::clone(&self.functions),
            ignored_on_entry: self.ignored_on_entry.clone(),
            announced: self.announced,
            traced: self
                .traced()
                .map(|(name, action)| (name.clone(), action.clone()))
                .collect(),
            trace_depth: self.trace_depth,
            trace_shown: self.trace_shown,
            functions_name_pid: self.functions_name_pid,
            condition_depth: self.condition_depth,
            missing_handlers: self.missing_handlers,
        }
    }

    pub(crate) fn set_state(&mut self, state: SessionState) {
        self.cwd = state.cwd;
        self.dir_stack = state.dir_stack;
        self.aliases = state.aliases;
        self.options = state.options;
        self.vars.set_export_all(self.options.allexport);
        self.last_status = state.last_status;
        if let Some(mask) = state.umask.filter(|mask| *mask != self.umask) {
            self.set_umask(mask);
        }
        self.soft_limits = state.soft_limits;
        self.hard_limits = state.hard_limits;
        self.apply_own_limits();
        self.functions = state.functions;
        self.ignored_on_entry = state.ignored_on_entry;
        self.announced = state.announced;
        self.trace_depth = state.trace_depth;
        self.trace_shown = state.trace_shown;
        self.functions_name_pid = state.functions_name_pid;
        self.condition_depth = state.condition_depth;
        self.missing_handlers = state.missing_handlers;
        for (name, action) in state.traced {
            self.traps.insert(&name, action);
        }
    }

    fn traced(&self) -> impl Iterator<Item = (&String, &String)> {
        let traced = |name: &str| match name {
            ERR => self.options.errtrace,
            DEBUG | RETURN => self.options.functrace,
            _ => false,
        };
        self.traps.iter().filter(move |(name, _)| traced(name))
    }

    /// Enters a subshell for good: nothing of the outer shell runs in this process any more.
    pub(crate) fn become_subshell(&mut self) {
        let _ = self.enter_scope();
        self.owns_process = true;
    }

    fn enter_scope(&mut self) -> Saved {
        let ignored = self.traps.iter().filter(|(_, action)| action.is_empty());
        let kept: BTreeMap<_, _> = ignored
            .chain(self.traced())
            .map(|(name, action)| (name.clone(), action.clone()))
            .collect();
        let traps = std::mem::replace(&mut self.traps, kept.into());
        let saved = Saved {
            state: self.state(),
            positional: self.vars.positional().to_vec(),
            traps,
            fds: self.fds.clone(),
            exit_request: self.exit_request.take(),
            owns_process: std::mem::replace(&mut self.owns_process, false),
            shell: self.shell,
            jobs_from: self.jobs_from,
            last_background: self.vars.last_background(),
            command: self.command,
            computable: self.vars.enter_subshell(),
            level: self.vars.level(),
        };
        self.options.unbound_status = Status::FAILURE;
        self.shells += 1;
        self.shell = self.shells;
        self.shell_chain.push(self.shell);
        self.vars.push_frame(FrameKind::Isolated);
        self.vars.shift_level(1);
        saved
    }

    fn leave_scope(&mut self, saved: Saved, status: Status) {
        self.vars.pop_frame();
        self.vars.set_level(saved.level);
        self.vars.set_positional(saved.positional);
        self.set_state(saved.state);
        self.traps = saved.traps;
        self.fds = saved.fds;
        self.exit_request = saved.exit_request;
        self.owns_process = saved.owns_process;
        self.shell = saved.shell;
        self.shell_chain.pop();
        self.rearm_traps();
        self.jobs_from = saved.jobs_from;
        self.vars.set_last_background(saved.last_background);
        self.command = saved.command;
        self.vars.leave_subshell(saved.computable);
        self.flow = Flow::Next;
        self.last_status = status;
    }

    pub fn scoped(&mut self, body: impl FnOnce(&mut Session) -> Status) -> Status {
        let saved = self.enter_scope();
        let status = body(self);
        self.leave_scope(saved, status);
        status
    }

    pub fn snapshot(&self) -> SessionSnapshot {
        SessionSnapshot {
            state: self.state(),
            vars: self.vars.snapshot(),
            sandbox: None,
            identity: None,
            jobs: Vec::new(),
        }
    }

    pub fn handoff(&self) -> SessionSnapshot {
        SessionSnapshot {
            sandbox: Some(self.sandbox().clone()),
            identity: Some(self.vars.identity()),
            ..self.snapshot()
        }
    }

    /// The state for a detached shell whose command the caller has already reported in part.
    pub(crate) fn handoff_shown(&self, shown: Shown) -> SessionSnapshot {
        let mut snapshot = self.handoff();
        snapshot.state.announced = shown.announced;
        snapshot.state.trace_shown = shown.traced;
        snapshot
    }

    pub(crate) fn handoff_with_jobs(&self) -> SessionSnapshot {
        SessionSnapshot {
            jobs: self.job_notes(),
            ..self.handoff()
        }
    }

    pub fn adopt_handoff(
        &mut self,
        mut snapshot: SessionSnapshot,
    ) -> Result<(), StructuredDiagnostic> {
        let Some(sandbox) = snapshot.sandbox.take() else {
            self.seal_deny_all();
            return Err(StructuredDiagnostic::new(
                Code::State,
                "state handoff carries no sandbox policy",
                None,
                None,
            ));
        };
        let ceiling = match Confinement::pin(&sandbox, &snapshot.state.cwd) {
            Ok(ceiling) => ceiling,
            Err(diag) => {
                self.seal_deny_all();
                return Err(diag);
            }
        };
        self.set_ceiling(ceiling);
        if let Err(refusal) = self.admit_policy(None, |_, _| None) {
            self.seal_deny_all();
            return Err(refusal.into_diag());
        }
        self.inherit_jobs(std::mem::take(&mut snapshot.jobs));
        let identity = snapshot.identity.take();
        self.adopt(snapshot);
        if let Some(identity) = identity {
            self.vars.set_identity(identity);
        }
        Ok(())
    }

    pub fn adopt(&mut self, snapshot: SessionSnapshot) {
        self.vars = Vars::from_snapshot(snapshot.vars);
        self.set_state(snapshot.state);
    }

    pub fn restore(snapshot: SessionSnapshot) -> Self {
        let mut session = Self::blank(snapshot.state.cwd.to_path_buf(), Vars::new());
        session.adopt(snapshot);
        session
    }
}
