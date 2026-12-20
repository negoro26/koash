use std::io::IsTerminal;
use std::path::Path;
use std::process::ExitCode;

mod attach;
mod invocation;
mod rc;
mod repl;
mod run;
mod surface;
mod tui;

use invocation::Invocation;

const INTERPRETER_STACK: usize = 256 * 1024 * 1024;

fn print_help() {
    println!(
        "koa {} — agent-native structured shell (koash)

USAGE:
  koa                         Interactive TUI shell; with piped stdin, run stdin as a script
  koa FILE [ARGS...]          Run a script file ($0 = FILE, $1.. = ARGS); #!/usr/bin/env koa works
  koa -s [ARGS...]            Run a script from stdin
  koa -c <script> [NAME [ARGS...]]
                              Execute command string and exit ($0 = NAME, $1.. = ARGS)
  koa -n FILE | -c <script>   Parse FILE, -c or stdin without running anything
  koa --norc                  Interactive shell without reading the startup file
  koa -e -u -f -o pipefail    Start with errexit, nounset, noglob or pipefail set
  koa --rpc                   Run headless NDJSON-RPC server on stdio
  koa --socket <path>         Run headless NDJSON-RPC server on Unix socket
  koa --tsp                   Force Tern Surface Protocol (TSP) JSON frames
  koa -V, --version           Print version
  koa -h, --help              Print this help

BASH TRANSITION QUICK GUIDE:
  * Bash scripts run natively: pipes, &&, ||, redirects, $VAR, $(...), loops, functions, case, [[ ]], traps.
  * Coreutils emit structured tables: ls, stat, find, ps, cat, grep, env.
  * cat/grep output Hashline anchors (file, line, hash, text) for `patch`.
  * Standard bash flags work: grep -rn -i -F -w -l -c --include, find -type/-name,
    head/tail -n N [file], ls -la, mkdir -p, rm -rf, cd -, cat --raw.
  * Table verbs: where <col op val>, select <cols...>, reject <cols...>,
    sort-by [--desc] <col>, reverse, first [N], last [N], skip [N],
    count/length, uniq [-c] [col], group-by [--asc] <col>, schema/describe,
    stats/measure [cols...], tee [-a] <files...>,
    from json|csv|tsv|lines, to json|compact|csv|tsv|md.
  * Undo: tx-log, undo, redo, rollback <id>.
  * Startup file: interactive koa runs ~/.koarc (or $KOA_RC) line by line; -c and --rpc never do.
  * Shell state: alias/unalias, history [N], export, unset, set [-e|+e] [-o|+o pipefail].",
        env!("CARGO_PKG_VERSION")
    );
}

fn on_big_stack(work: impl FnOnce() -> ExitCode + Send + 'static) -> ExitCode {
    std::thread::Builder::new()
        .stack_size(INTERPRETER_STACK)
        .spawn(work)
        .map_err(|e| e.to_string())
        .and_then(|handle| {
            handle
                .join()
                .map_err(|_| "interpreter thread failed".to_string())
        })
        .unwrap_or_else(|message| {
            eprintln!("koa: {message}");
            ExitCode::from(1)
        })
}

fn serve(result: Result<(), shell_core::value::StructuredDiagnostic>) -> ExitCode {
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(diag) => {
            eprintln!("koa: {diag}");
            ExitCode::from(1)
        }
    }
}

fn main() -> ExitCode {
    let args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    let invocation = match Invocation::parse(args, std::io::stdin().is_terminal()) {
        Ok(invocation) => invocation,
        Err(message) => {
            eprintln!("koa: {message}");
            return ExitCode::from(2);
        }
    };
    match invocation {
        Invocation::Version => {
            println!("koa {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        Invocation::Help => {
            print_help();
            ExitCode::SUCCESS
        }
        Invocation::Rpc => serve(shell_rpc::serve_stdio()),
        Invocation::Sweep => {
            if let Ok(cwd) = std::env::current_dir() {
                let _ = shell_core::sweep_orphans(&cwd);
            }
            let _ = shell_core::state::spill::sweep_stale(std::time::Duration::from_secs(3600));
            ExitCode::SUCCESS
        }
        Invocation::Socket(path) => serve(shell_rpc::serve_socket(Path::new(&path))),
        Invocation::Worker { self_cap } => serve(shell_rpc::run_worker(self_cap)),
        Invocation::WorkerBody { self_cap } => serve(shell_rpc::run_worker_body(
            self_cap,
            &shell_builtins::BUILTINS,
        )),
        Invocation::Interactive { tsp, read_rc } => {
            on_big_stack(move || repl::run_interactive(tsp, read_rc))
        }
        Invocation::Run(run) => on_big_stack(move || run::execute(run)),
    }
}
