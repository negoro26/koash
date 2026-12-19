use nix::sys::resource::{UsageWho, getrusage};
use shell_core::Session;
use shell_core::value::Value;

use crate::simple;
use shell_core::exec::builtin::{Run, Signature, TxPolicy};

static SIGNATURE: Signature = Signature {
    name: "times",
    description: "Print accumulated user and system CPU times for the shell and its children",
    tx: TxPolicy::Skip,
    ..Signature::BASE
};

simple!(Times, &SIGNATURE, run_times);

fn clock(secs: i64, micros: i64) -> String {
    format!("{}m{}.{:03}s", secs / 60, secs % 60, micros / 1000)
}

fn run_times(_session: &mut Session, _args: &[String]) -> Run {
    let mut text = String::new();
    for who in [UsageWho::RUSAGE_SELF, UsageWho::RUSAGE_CHILDREN] {
        let (user, system) = getrusage(who).map_or_else(
            |_| (clock(0, 0), clock(0, 0)),
            |usage| {
                let (user, system) = (usage.user_time(), usage.system_time());
                (
                    clock(user.tv_sec(), user.tv_usec()),
                    clock(system.tv_sec(), system.tv_usec()),
                )
            },
        );
        text.push_str(&format!("{user} {system}\n"));
    }
    Ok(Value::from_bytes(text.into_bytes()))
}
