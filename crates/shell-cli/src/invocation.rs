use std::ffi::OsString;
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;

use shell_core::state::options::{Effect, OptionId, Options, Scope};
use shell_rpc::Mebibytes;

pub enum Input {
    Command(String),
    File(PathBuf),
    Stdin,
}

pub type Flags = Vec<(OptionId, bool)>;

pub enum StartupFile {
    None,
    Default,
    Named(PathBuf),
}

pub struct Run {
    pub input: Input,
    pub name: Option<String>,
    pub args: Vec<String>,
    pub tsp: bool,
    pub flags: Flags,
    pub startup_file: Option<PathBuf>,
    pub state_fd: Option<i32>,
    pub noexec: bool,
}

impl Run {
    pub fn attachable_command(&self) -> Option<&str> {
        match &self.input {
            Input::Command(script)
                if self.name.is_none()
                    && self.args.is_empty()
                    && self.flags.is_empty()
                    && self.startup_file.is_none()
                    && self.state_fd.is_none()
                    && !self.tsp =>
            {
                Some(script)
            }
            _ => None,
        }
    }
}

pub enum Invocation {
    Version,
    Help,
    Rpc,
    Sweep,
    Socket(PathBuf),
    Worker {
        self_cap: Option<Mebibytes>,
    },
    WorkerBody {
        self_cap: Option<Mebibytes>,
    },
    Interactive {
        tsp: bool,
        startup_file: StartupFile,
        flags: Flags,
    },
    Run(Run),
}

const BASH_LONG_OPTIONS: [&str; 16] = [
    "debug",
    "debugger",
    "dump-po-strings",
    "dump-strings",
    "help",
    "init-file",
    "login",
    "noediting",
    "noprofile",
    "norc",
    "posix",
    "pretty-print",
    "rcfile",
    "restricted",
    "verbose",
    "version",
];

fn utf8(arg: OsString, what: &str) -> Result<String, String> {
    arg.into_string()
        .map_err(|raw| format!("{what}: {} is not valid UTF-8", raw.to_string_lossy()))
}

fn long_option(arg: &str) -> Option<&str> {
    let bash = |name: &&str| BASH_LONG_OPTIONS.contains(name);
    arg.strip_prefix("--")
        .or_else(|| arg.strip_prefix('-').filter(bash))
}

#[derive(Default)]
struct Start {
    tsp: bool,
    no_startup_file: bool,
    startup_file: Option<PathBuf>,
    state_fd: Option<i32>,
    command: bool,
    stdin: bool,
    interactive: bool,
    noexec: bool,
    flags: Flags,
}

impl Start {
    fn set(&mut self, id: Option<OptionId>, on: bool, spelling: &str) -> Result<(), String> {
        let id = id.ok_or_else(|| format!("{spelling}: invalid option"))?;
        let default = Options::default().get(id);
        if on != default && !matches!(id.def().effect, Effect::Live(_)) {
            let name = id.def().name;
            let shown = match spelling.contains(name) {
                true => String::new(),
                false => format!(" ({name})"),
            };
            return Err(format!("{spelling}{shown}: not supported"));
        }
        self.flags.retain(|(set, _)| *set != id);
        if on != default {
            self.flags.push((id, on));
        }
        Ok(())
    }

    fn letters(
        &mut self,
        sign: char,
        letters: &str,
        rest: &mut impl Iterator<Item = OsString>,
    ) -> Result<(), String> {
        let on = sign == '-';
        for letter in letters.chars() {
            let spelling = format!("{sign}{letter}");
            match letter {
                'c' => self.command = true,
                's' => self.stdin = true,
                'i' => self.interactive = true,
                'l' => {}
                'n' => self.noexec = on,
                'o' | 'O' => {
                    let missing = || format!("{spelling} requires an option name");
                    let name = utf8(rest.next().ok_or_else(missing)?, &spelling)?;
                    let scope = if letter == 'o' {
                        Scope::Set
                    } else {
                        Scope::Shopt
                    };
                    let id = OptionId::find(&name, scope);
                    self.set(id, on, &format!("{spelling} {name}"))?;
                }
                'r' | 'D' => return Err(format!("{spelling}: not supported")),
                other => self.set(OptionId::by_letter(other), on, &spelling)?,
            }
        }
        Ok(())
    }
}

impl Invocation {
    pub fn parse(args: Vec<OsString>, stdin_is_tty: bool) -> Result<Self, String> {
        let mut args = args.into_iter();
        let mut start = Start::default();
        let mut operands = Vec::new();
        while let Some(raw) = args.next() {
            let Some(arg) = raw.to_str().map(str::to_owned) else {
                if raw.as_bytes().starts_with(b"-") {
                    return Err(format!("{}: not valid UTF-8", raw.to_string_lossy()));
                }
                operands.push(raw);
                operands.extend(args);
                break;
            };
            if matches!(arg.as_str(), "-" | "--") {
                operands.extend(args);
                break;
            }
            match arg.as_str() {
                "-V" => return Ok(Self::Version),
                "-h" => return Ok(Self::Help),
                _ => {}
            }
            let Some(long) = long_option(&arg) else {
                match arg.chars().next() {
                    Some(sign @ ('-' | '+')) if arg.len() > 1 => {
                        start.letters(sign, &arg[1..], &mut args)?;
                        continue;
                    }
                    _ => {
                        operands.push(raw);
                        operands.extend(args);
                        break;
                    }
                }
            };
            match long {
                "version" => return Ok(Self::Version),
                "help" => return Ok(Self::Help),
                "rpc" => return Ok(Self::Rpc),
                "sweep" => return Ok(Self::Sweep),
                "worker" | "worker-body" => {
                    let self_cap = match args.next().as_deref().and_then(|flag| flag.to_str()) {
                        Some("--self-cap") => {
                            let mb =
                                utf8(args.next().ok_or("--self-cap requires MiB")?, "--self-cap")?;
                            Some(
                                mb.parse::<Mebibytes>()
                                    .map_err(|_| format!("--self-cap {mb}: not a number"))?,
                            )
                        }
                        _ => None,
                    };
                    return Ok(if long == "worker" {
                        Self::Worker { self_cap }
                    } else {
                        Self::WorkerBody { self_cap }
                    });
                }
                "socket" => {
                    let path = args.next().ok_or("--socket requires a path")?;
                    return Ok(Self::Socket(PathBuf::from(path)));
                }
                "tsp" => start.tsp = true,
                "norc" => start.no_startup_file = true,
                "noprofile" | "login" => {}
                "rcfile" | "init-file" => {
                    let file = args
                        .next()
                        .ok_or_else(|| format!("{arg} requires a file"))?;
                    start.startup_file = Some(PathBuf::from(file));
                }
                "state-fd" => {
                    let fd = utf8(
                        args.next().ok_or("--state-fd requires a descriptor")?,
                        "--state-fd",
                    )?;
                    start.state_fd = Some(
                        fd.parse::<i32>()
                            .map_err(|_| format!("--state-fd {fd}: not a descriptor"))?,
                    );
                }
                known if BASH_LONG_OPTIONS.contains(&known) => {
                    return Err(format!("{arg}: not supported"));
                }
                _ => return Err(format!("{arg}: invalid option")),
            }
        }
        if start.command && operands.is_empty() {
            return Err("-c requires a command string".to_string());
        }
        let (input, name) = if start.command {
            let script = utf8(operands.remove(0), "-c")?;
            let name = if operands.is_empty() {
                None
            } else {
                Some(utf8(operands.remove(0), "-c name")?)
            };
            (Input::Command(script), name)
        } else if start.stdin {
            (Input::Stdin, None)
        } else if !operands.is_empty() {
            let file = PathBuf::from(operands.remove(0));
            let name = file.to_string_lossy().into_owned();
            (Input::File(file), Some(name))
        } else if stdin_is_tty && !start.noexec {
            return Ok(Self::Interactive {
                tsp: start.tsp,
                startup_file: match start.startup_file {
                    _ if start.no_startup_file => StartupFile::None,
                    Some(file) => StartupFile::Named(file),
                    None => StartupFile::Default,
                },
                flags: start.flags,
            });
        } else {
            (Input::Stdin, None)
        };
        let args = operands
            .into_iter()
            .enumerate()
            .map(|(i, arg)| utf8(arg, &format!("argument {}", i + 1)))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self::Run(Run {
            input,
            name,
            args,
            tsp: start.tsp,
            flags: start.flags,
            startup_file: start
                .startup_file
                .filter(|_| start.interactive && !start.no_startup_file),
            state_fd: start.state_fd,
            noexec: start.noexec,
        }))
    }
}
