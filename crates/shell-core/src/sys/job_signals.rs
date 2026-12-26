use nix::libc;
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::{AsFd, BorrowedFd};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};

use nix::poll::{PollFd, PollFlags, poll};
use nix::sys::signal::{SaFlags, SigAction, SigHandler, SigSet, Signal, raise, sigaction};
use nix::unistd::alarm;

const SLOTS: usize = 64;

static GROUPS: [AtomicI32; SLOTS] = [const { AtomicI32::new(0) }; SLOTS];
static ACTIVE: AtomicUsize = AtomicUsize::new(0);

static FOREGROUND: AtomicI32 = AtomicI32::new(0);

static PENDING: AtomicU64 = AtomicU64::new(0);

const ENDS_SCRIPT: [Signal; 3] = [Signal::SIGHUP, Signal::SIGINT, Signal::SIGTERM];
const GRACE_SECONDS: u32 = 2;
const ENDING_CHECK: u16 = 50;
const WHOLE_WRITE: usize = libc::PIPE_BUF;

static SCRIPT: AtomicBool = AtomicBool::new(false);
static ENDING: AtomicU64 = AtomicU64::new(0);
static LATE: AtomicBool = AtomicBool::new(false);
static WAITING: AtomicBool = AtomicBool::new(false);
static CUT_SHORT: AtomicBool = AtomicBool::new(false);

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
    Ending,
    Late,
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

extern "C" fn end_script(sig: libc::c_int) {
    queue_signal(sig);
    let outlived = sig == libc::SIGINT && WAITING.load(Ordering::Relaxed);
    if LATE.load(Ordering::Relaxed) && !outlived {
        // SAFETY: this runs in a signal handler; `alarm` is async-signal-safe and takes no pointers.
        unsafe {
            libc::alarm(GRACE_SECONDS);
        }
    }
}

extern "C" fn end_late(sig: libc::c_int) {
    match ending_signal() {
        Some(ending) => forward(ending as libc::c_int),
        // SAFETY: this runs in a signal handler; `signal` and `raise` are async-signal-safe, and
        // SIG_DFL installs no code.
        None => unsafe {
            libc::signal(sig, libc::SIG_DFL);
            libc::raise(sig);
        },
    }
}

pub fn signals_end_script() {
    SCRIPT.store(true, Ordering::Relaxed);
}

pub(crate) fn ends_script(sig: Signal) -> bool {
    (sig == Signal::SIGALRM || ENDS_SCRIPT.contains(&sig)) && SCRIPT.load(Ordering::Relaxed)
}

pub(crate) fn armed_to_end() -> bool {
    ENDING.load(Ordering::Relaxed) != 0
}

pub(crate) fn is_ending(sig: Signal) -> bool {
    ENDING.load(Ordering::Relaxed) & (1 << sig as i32) != 0
}

#[inline]
pub fn ending_signal() -> Option<Signal> {
    match ENDING.load(Ordering::Relaxed) {
        0 => None,
        armed => first_ending(armed),
    }
}

#[cold]
fn first_ending(armed: u64) -> Option<Signal> {
    let sig = numbers(PENDING.load(Ordering::Relaxed) & armed).next()?;
    Signal::try_from(sig).ok()
}

pub(crate) fn forget_signal(sig: Signal) {
    PENDING.fetch_and(!(1 << sig as i32), Ordering::Relaxed);
    CUT_SHORT.store(false, Ordering::Relaxed);
    if ending_signal().is_none() && LATE.load(Ordering::Relaxed) {
        alarm::cancel();
    }
}

pub(crate) fn take_ending() -> Option<Signal> {
    let sig = ending_signal()?;
    forget_signal(sig);
    Some(sig)
}

pub(crate) fn stand_down() -> Option<Signal> {
    if !armed_to_end() {
        return None;
    }
    let armed = ENDING.load(Ordering::Relaxed);
    for sig in ENDS_SCRIPT {
        if armed & (1 << sig as i32) != 0 {
            dispose(sig, Disposition::Original);
        }
    }
    let sig = first_ending(armed);
    if let Some(sig) = sig {
        forget_signal(sig);
    }
    if LATE.load(Ordering::Relaxed) {
        dispose(Signal::SIGALRM, Disposition::Original);
    }
    sig
}

pub fn die_of(sig: Signal) {
    let _ = io::stdout().flush();
    let _ = raise(sig);
}

pub fn was_cut_short() -> bool {
    CUT_SHORT.load(Ordering::Relaxed)
}

fn await_ready(fd: BorrowedFd<'_>, events: PollFlags) -> io::Result<()> {
    while ending_signal().is_none() {
        let mut fds = [PollFd::new(fd, events)];
        if !matches!(poll(&mut fds, ENDING_CHECK), Ok(0) | Err(nix::Error::EINTR)) {
            return Ok(());
        }
    }
    CUT_SHORT.store(true, Ordering::Relaxed);
    Err(io::Error::other("ended by a signal"))
}

pub fn await_input(fd: BorrowedFd<'_>) -> io::Result<()> {
    if !armed_to_end() {
        return Ok(());
    }
    await_ready(fd, PollFlags::POLLIN)
}

pub(crate) struct UntilEnding<T>(pub T);

impl<T: Read + AsFd> Read for UntilEnding<T> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        await_input(self.0.as_fd())?;
        self.0.read(buf)
    }
}

impl<T: Write + AsFd> Write for UntilEnding<T> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if !armed_to_end() {
            return self.0.write(buf);
        }
        await_ready(self.0.as_fd(), PollFlags::POLLOUT)?;
        self.0.write(&buf[..buf.len().min(WHOLE_WRITE)])
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

pub fn until_ending(file: File) -> Box<dyn Read> {
    if armed_to_end() {
        Box::new(UntilEnding(file))
    } else {
        Box::new(file)
    }
}

pub(crate) struct ForegroundWait {
    armed: bool,
}

impl ForegroundWait {
    pub(crate) fn begin() -> Self {
        let armed = armed_to_end();
        if armed {
            WAITING.store(true, Ordering::Relaxed);
        }
        Self { armed }
    }

    pub(crate) fn watches_signals(&self) -> bool {
        self.armed
    }
}

impl Drop for ForegroundWait {
    fn drop(&mut self) {
        if self.armed {
            WAITING.store(false, Ordering::Relaxed);
        }
    }
}

pub(crate) fn disposition(sig: Signal) -> Disposition {
    let armed = ARMED.lock().unwrap_or_else(PoisonError::into_inner);
    armed
        .get(&sig)
        .map_or(Disposition::Original, |armed| armed.now)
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
        (Disposition::Queued | Disposition::Ending | Disposition::Late, _) => SigAction::new(
            SigHandler::Handler(match to {
                Disposition::Ending => end_script,
                Disposition::Late => end_late,
                _ => queue,
            }),
            SaFlags::SA_RESTART,
            SigSet::empty(),
        ),
    };
    // SAFETY: `action` is SIG_IGN, an action the kernel returned earlier, or `queue`, `end_script` or
    // `end_late`, which use atomics, `alarm`, `signal`, `raise` and `forward`: all async-signal-safe.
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
    let ending = armed
        .iter()
        .filter(|(_, armed)| armed.now == Disposition::Ending)
        .fold(0, |bits, (sig, _)| bits | 1 << *sig as i32);
    ENDING.store(ending, Ordering::Relaxed);
    if sig == Signal::SIGALRM {
        LATE.store(to == Disposition::Late, Ordering::Relaxed);
    }
}

pub fn leave_signals_to_other_threads() {
    let _ = SigSet::all().thread_block();
}

pub fn queues_signal(sig: Signal) -> bool {
    matches!(disposition(sig), Disposition::Queued | Disposition::Ending)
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

pub(crate) fn set_foreground(pgid: i32) -> i32 {
    FOREGROUND.swap(pgid, Ordering::Relaxed)
}

pub(crate) fn signal_foreground(sig: Signal) {
    signal_group(FOREGROUND.load(Ordering::Relaxed), sig as libc::c_int);
}

fn signal_group(pgid: i32, sig: libc::c_int) {
    if pgid > 0 {
        // SAFETY: killpg takes no pointers. `forward` reaches this from a signal handler: glibc's
        // killpg is `kill(-pgrp)`, which is async-signal-safe.
        unsafe {
            libc::killpg(pgid, sig);
            libc::killpg(pgid, libc::SIGCONT);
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
        signal_group(slot.load(Ordering::Relaxed), to_jobs);
    }
    signal_group(FOREGROUND.load(Ordering::Relaxed), sig);
    // SAFETY: this runs in a signal handler; `signal` and `raise` are async-signal-safe, and SIG_DFL
    // installs no code.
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
        // SAFETY: the handler, `forward`, only loads atomics and calls killpg, signal and raise, all
        // async-signal-safe.
        if let Ok(old) = unsafe { sigaction(sig, &action) }
            && old.handler() == SigHandler::SigIgn
        {
            // SAFETY: `old` is the SIG_IGN action the kernel just returned; it runs no code.
            let _ = unsafe { sigaction(sig, &old) };
        }
    }
}
