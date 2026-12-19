use nix::libc;
use std::sync::atomic::{AtomicI32, AtomicU64, Ordering};

use nix::sys::signal::{SaFlags, SigAction, SigHandler, SigSet, Signal, sigaction};

const SLOTS: usize = 64;

static GROUPS: [AtomicI32; SLOTS] = [const { AtomicI32::new(0) }; SLOTS];

static PENDING: AtomicU64 = AtomicU64::new(0);

pub fn queue_signal(sig: i32) {
    PENDING.fetch_or(1 << sig, Ordering::Relaxed);
}

pub fn take_pending_signals() -> impl Iterator<Item = i32> {
    let mut bits = if PENDING.load(Ordering::Relaxed) == 0 {
        0
    } else {
        PENDING.swap(0, Ordering::Relaxed)
    };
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

pub(crate) fn publish(pgids: impl Iterator<Item = i32>) {
    let mut pgids = pgids;
    for slot in &GROUPS {
        slot.store(pgids.next().unwrap_or(0), Ordering::Relaxed);
    }
}

extern "C" fn forward(sig: libc::c_int) {
    let to_jobs = if sig == libc::SIGINT {
        libc::SIGHUP
    } else {
        sig
    };
    for slot in &GROUPS {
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
