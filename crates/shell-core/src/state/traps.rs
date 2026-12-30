use std::collections::BTreeMap;
use std::ops::Deref;

use nix::sys::signal::Signal;

use crate::Session;
use crate::sys::job_signals::{
    Disposition, armed_signals, die_of, dispose, disposition, ends_script, pending_signals,
    take_ending,
};

pub const CHLD: &str = "CHLD";
pub const DEBUG: &str = "DEBUG";
pub const ERR: &str = "ERR";
pub const RETURN: &str = "RETURN";
pub const EXIT: &str = "EXIT";

const ENDINGS: [Signal; 4] = [
    Signal::SIGALRM,
    Signal::SIGHUP,
    Signal::SIGINT,
    Signal::SIGTERM,
];

#[derive(Debug, Clone, Default)]
pub struct Traps {
    actions: BTreeMap<String, String>,
    debug: bool,
    used: bool,
}

impl Traps {
    pub fn insert(&mut self, name: &str, action: String) {
        self.used |= !action.is_empty();
        if name == DEBUG {
            self.debug = !action.is_empty();
        }
        self.actions.insert(name.to_string(), action);
    }

    pub fn remove(&mut self, name: &str) -> Option<String> {
        self.debug &= name != DEBUG;
        self.actions.remove(name)
    }

    pub(crate) fn used(&self) -> bool {
        self.used
    }

    pub(crate) fn traces_commands(&self) -> bool {
        self.debug
    }
}

pub(crate) fn signal_name(sig: Signal) -> &'static str {
    sig.as_str().trim_start_matches("SIG")
}

fn catchable(name: &str) -> Option<Signal> {
    let sig = format!("SIG{name}").parse().ok()?;
    let left_alone = matches!(
        sig,
        Signal::SIGKILL
            | Signal::SIGSTOP
            | Signal::SIGCHLD
            | Signal::SIGPIPE
            | Signal::SIGSEGV
            | Signal::SIGBUS
            | Signal::SIGILL
            | Signal::SIGFPE
    );
    (!left_alone).then_some(sig)
}

impl Session {
    pub fn set_trap(&mut self, name: &str, action: Option<String>) {
        if name == CHLD {
            self.forget_ended_children();
        }
        match action {
            Some(action) => self.traps.insert(name, action),
            None => {
                self.traps.remove(name);
            }
        }
        if let Some(sig) = catchable(name) {
            self.arm(sig);
        }
        if name == EXIT {
            ENDINGS.into_iter().for_each(|sig| self.arm(sig));
        }
    }

    fn arm(&self, sig: Signal) {
        if self.interactive() {
            return;
        }
        match self.traps.get(signal_name(sig)) {
            Some(action) if action.is_empty() => dispose(sig, Disposition::Ignored),
            Some(_) => dispose(sig, Disposition::Queued),
            None if self.ends_with_trap(sig) => dispose(
                sig,
                if sig == Signal::SIGALRM {
                    Disposition::Late
                } else {
                    Disposition::Ending
                },
            ),
            None if self.shell() == 0 => self.release(sig),
            None => {}
        }
    }

    fn ends_with_trap(&self, sig: Signal) -> bool {
        ends_script(sig)
            && self
                .traps
                .get(EXIT)
                .is_some_and(|action| !action.is_empty())
            && (self.shell() == 0 || disposition(sig) == Disposition::Original)
    }

    fn release(&self, sig: Signal) {
        let ended = (disposition(sig) == Disposition::Ending)
            .then(take_ending)
            .flatten();
        dispose(sig, Disposition::Original);
        if let Some(ended) = ended {
            die_of(ended);
        }
    }

    pub(crate) fn arm_traps(&self) {
        for sig in self.traps.keys().filter_map(|name| catchable(name)) {
            self.arm(sig);
        }
    }

    pub(crate) fn rearm_traps(&self) {
        for sig in armed_signals() {
            self.arm(sig);
        }
    }

    pub fn trapped_signal(&self) -> Option<i32> {
        if !self.traps.used() {
            return None;
        }
        pending_signals().find(|sig| {
            Signal::try_from(*sig).is_ok_and(|sig| {
                let action = self.traps.get(signal_name(sig));
                action.is_some_and(|action| !action.is_empty())
            })
        })
    }

    pub fn traps_children(&self) -> bool {
        self.traps.used()
            && self
                .traps
                .get(CHLD)
                .is_some_and(|action| !action.is_empty())
    }

    pub(crate) fn note_children(&mut self, ended: usize) {
        if self.traps_children() && !self.busy_traps.contains(&CHLD) {
            self.ended_children += ended;
        }
    }

    pub(crate) fn take_ended_children(&mut self) -> usize {
        let mut ended = std::mem::take(&mut self.ended_children);
        for job in self.jobs.finished_mut() {
            if job.shell == self.shells.current() {
                ended += std::mem::take(&mut job.unsignaled);
            }
        }
        ended
    }

    pub(crate) fn forget_ended_children(&mut self) {
        crate::reap_background_jobs_silent(self);
        self.take_ended_children();
    }
}

impl Deref for Traps {
    type Target = BTreeMap<String, String>;

    fn deref(&self) -> &Self::Target {
        &self.actions
    }
}

impl From<BTreeMap<String, String>> for Traps {
    fn from(actions: BTreeMap<String, String>) -> Self {
        let debug = actions.get(DEBUG).is_some_and(|action| !action.is_empty());
        let used = actions.values().any(|action| !action.is_empty());
        Self {
            actions,
            debug,
            used,
        }
    }
}
