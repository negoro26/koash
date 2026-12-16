use std::io::IsTerminal;
use std::path::Path;
use std::process::ExitCode;

use shell_rpc::RpcServer;

mod invocation;
mod rc;
mod repl;
mod run;

use invocation::Invocation;

const INTERPRETER_STACK: usize = 256 * 1024 * 1024;

fn build_runtime() -> Result<tokio::runtime::Runtime, std::io::Error> {
    tokio::runtime::Builder::new_current_thread()
        .thread_stack_size(INTERPRETER_STACK)
        .enable_all()
        .build()
}

fn print_help() {
    println!(
        "koa {} — agent-native structured shell (koash)

USAGE:
  koa                         Interactive TUI shell; with piped stdin, run stdin as a script
  koa FILE [ARGS...]          Run a script file ($0 = FILE, $1.. = ARGS); #!/usr/bin/env koa works
  koa -s [ARGS...]            Run a script from stdin
  koa -c <script> [NAME [ARGS...]]
                              Execute command string and exit ($0 = NAME, $1.. = ARGS)
  koa --norc                  Interactive shell without reading the startup file
  koa -e -u -f -o pipefail    Start with errexit, nounset, noglob or pipefail set
  koa --rpc | --acp           Run headless NDJSON-RPC or ACP server on stdio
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
  * Undo & code intel: tx-log, undo, redo, rollback <id>, refs, rename.
  * Startup file: interactive koa runs ~/.koarc (or $KOA_RC) line by line; -c and --rpc never do.
  * Shell state: alias/unalias, history [N], export, unset, set [-e|+e] [-o|+o pipefail].
  * Sub-kernels & discovery: @sql \"...\", @py \"...\", @js \"...\", discover \"<intent>\".",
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

fn serve<F, Fut>(server: F) -> ExitCode
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = Result<(), shell_value::StructuredDiagnostic>>,
{
    let rt = match build_runtime() {
        Ok(r) => r,
        Err(e) => {
            eprintln!("koa: runtime error: {e}");
            return ExitCode::from(1);
        }
    };
    rt.block_on(async {
        match server().await {
            Ok(()) => ExitCode::SUCCESS,
            Err(diag) => {
                eprintln!("koa: {diag}");
                ExitCode::from(1)
            }
        }
    })
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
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
        Invocation::Acp => serve(|| async { shell_rpc::AcpServer::new().serve_stdio().await }),
        Invocation::Rpc => serve(|| async { RpcServer::new().serve_stdio().await }),
        Invocation::Socket(path) => {
            serve(move || async move { RpcServer::new().serve_socket(Path::new(&path)).await })
        }
        Invocation::Interactive { tsp, read_rc } => {
            on_big_stack(move || repl::run_interactive(tsp, read_rc))
        }
        Invocation::Run(run) => on_big_stack(move || run::execute(run)),
    }
}
