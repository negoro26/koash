use std::time::Instant;

use nix::sys::resource::{UsageWho, getrusage};
use shell_kernel::Session;
use shell_surface::SurfaceMode;
use shell_syntax::ast::Timing;

use crate::sink::Sink;

fn cpu() -> (f64, f64) {
    let mut total = (0.0, 0.0);
    for who in [UsageWho::RUSAGE_SELF, UsageWho::RUSAGE_CHILDREN] {
        if let Ok(usage) = getrusage(who) {
            let (user, system) = (usage.user_time(), usage.system_time());
            total.0 += user.tv_sec() as f64 + user.tv_usec() as f64 / 1e6;
            total.1 += system.tv_sec() as f64 + system.tv_usec() as f64 / 1e6;
        }
    }
    total
}

fn clock(style: Timing, secs: f64) -> String {
    match style {
        Timing::Bash => format!("{}m{:.3}s", (secs / 60.0) as u64, secs % 60.0),
        Timing::Posix => format!("{secs:.2}"),
    }
}

pub(crate) fn measure<T>(
    session: &mut Session,
    mode: SurfaceMode,
    style: Option<Timing>,
    run: impl FnOnce(&mut Session) -> T,
) -> T {
    let Some(style) = style else {
        return run(session);
    };
    let started = Instant::now();
    let (user, system) = cpu();
    let out = run(session);
    let (user_end, system_end) = cpu();
    let sep = if style == Timing::Bash { "\t" } else { " " };
    let lead = if style == Timing::Bash { "\n" } else { "" };
    let text = format!(
        "{lead}real{sep}{}\nuser{sep}{}\nsys{sep}{}\n",
        clock(style, started.elapsed().as_secs_f64()),
        clock(style, user_end - user),
        clock(style, system_end - system),
    );
    Sink::from_fds(&session.fds, mode).stderr(text.into_bytes());
    out
}
