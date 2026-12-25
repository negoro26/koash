use nix::libc;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};

use nix::sys::signal::{SaFlags, SigAction, SigHandler, SigSet, Signal, sigaction};

const SLOTS: usize = 64;

static GROUPS: [AtomicI32; SLOTS] = [const { AtomicI32::new(0) }; SLOTS];
static ACTIVE: AtomicUsize = AtomicUsize::new(0);

static PENDING: AtomicU64 = AtomicU64::new(0);

pub fn queue_signal(sig: i32) {
    if (1..64).contains(&sig) {
        PENDING.fetch_or(1 << sig, Ordering::Relaxed);
    }
}

pub fn take_pending_signals() -> impl Iterator<Item = i32> {
    numbers(if PENDING.load(Ordering::Relaxed) == 0 {
        0
    } else {
        PENDING.swap(0, Ordering::Relaxed)
    })
}

pub(crate) fn pending_signals() -> impl Iterator<Item = i32> {
    numbers(PENDING.load(Ordering::Relaxed))
}

fn numbers(mut bits: u64) -> impl Iterator<Item = i32> {
    bits &= !1;
    std::iter::from_fn(move || {
        if bits == 0 {
            return None;
        }
        let sig = bits.trailing_zeros() as i32;
        bits &= bits - 1;
        Some(sig)
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Disposition {
    Original,
    Ignored,
    Queued,
}

struct Armed {
    original: SigAction,
    now: Disposition,
}

static ARMED: Mutex<BTreeMap<Signal, Armed>> = Mutex::new(BTreeMap::new());
static ANY_ARMED: AtomicBool = AtomicBool::new(false);

extern "C" fn queue(sig: libc::c_int) {
    queue_signal(sig);
}

pub(crate) fn dispose(sig: Signal, to: Disposition) {
    let mut armed = ARMED.lock().unwrap_or_else(PoisonError::into_inner);
    let known = armed.get(&sig);
    if known.map_or(Disposition::Original, |known| known.now) == to {
        return;
    }
    let action = match (to, known) {
        (Disposition::Original, Some(known)) => known.original,
        (Disposition::Original, None) => return,
        (Disposition::Ignored, _) => {
            SigAction::new(SigHandler::SigIgn, SaFlags::empty(), SigSet::empty())
        }
        (Disposition::Queued, _) => SigAction::new(
            SigHandler::Handler(queue),
            SaFlags::SA_RESTART,
            SigSet::empty(),
        ),
    };
    let Ok(old) = (unsafe { sigaction(sig, &action) }) else {
        return;
    };
    if to == Disposition::Original {
        armed.remove(&sig);
    } else {
        let original = known.map_or(old, |known| known.original);
        armed.insert(sig, Armed { original, now: to });
    }
    ANY_ARMED.store(!armed.is_empty(), Ordering::Relaxed);
}

pub fn leave_signals_to_other_threads() {
    let _ = SigSet::all().thread_block();
}

pub fn queues_signal(sig: Signal) -> bool {
    let armed = ARMED.lock().unwrap_or_else(PoisonError::into_inner);
    armed
        .get(&sig)
        .is_some_and(|armed| armed.now == Disposition::Queued)
}

pub(crate) fn armed_signals() -> Vec<Signal> {
    if !ANY_ARMED.load(Ordering::Relaxed) {
        return Vec::new();
    }
    let armed = ARMED.lock().unwrap_or_else(PoisonError::into_inner);
    armed.keys().copied().collect()
}

pub(crate) fn publish(pgids: impl Iterator<Item = i32>) {
    let prev = ACTIVE.load(Ordering::Relaxed);
    let mut len = 0;
    for pgid in pgids.take(SLOTS) {
        GROUPS[len].store(pgid, Ordering::Relaxed);
        len += 1;
    }
    ACTIVE.store(len, Ordering::Release);
    if len < prev {
        for slot in &GROUPS[len..prev] {
            slot.store(0, Ordering::Relaxed);
        }
    }
}

extern "C" fn forward(sig: libc::c_int) {
    let to_jobs = if sig == libc::SIGINT {
        libc::SIGHUP
    } else {
        sig
    };
    let len = ACTIVE.load(Ordering::Acquire).min(SLOTS);
    for slot in &GROUPS[..len] {
        let pgid = slot.load(Ordering::Relaxed);
        if pgid > 0 {
            unsafe {
                libc::killpg(pgid, to_jobs);
                libc::killpg(pgid, libc::SIGCONT);
            }
        }
    }
    unsafe {
        libc::signal(sig, libc::SIG_DFL);
        libc::raise(sig);
    }
}

pub fn forward_to_jobs(interactive: bool) {
    let action = SigAction::new(
        SigHandler::Handler(forward),
        SaFlags::empty(),
        SigSet::empty(),
    );
    let leader = nix::unistd::getsid(None).ok() == Some(nix::unistd::getpid());
    let signals: &[Signal] = match (interactive, leader) {
        (true, _) => &[Signal::SIGHUP],
        (false, false) => &[Signal::SIGHUP, Signal::SIGTERM],
        (false, true) => &[Signal::SIGHUP, Signal::SIGTERM, Signal::SIGINT],
    };
    for &sig in signals {
        if let Ok(old) = unsafe { sigaction(sig, &action) }
            && old.handler() == SigHandler::SigIgn
        {
            let _ = unsafe { sigaction(sig, &old) };
        }
    }
}
