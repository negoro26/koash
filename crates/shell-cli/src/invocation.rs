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

fn honoured_option(id: Option<OptionId>) -> Option<OptionId> {
    id.filter(|id| matches!(id.def().effect, Effect::Live(_)) || Options::default().get(*id))
}

pub struct Run {
    pub input: Input,
    pub name: Option<String>,
    pub args: Vec<String>,
    pub tsp: bool,
    pub flags: Vec<OptionId>,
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
    Worker { self_cap: Option<Mebibytes> },
    WorkerBody { self_cap: Option<Mebibytes> },
    Interactive { tsp: bool, read_rc: bool },
    Run(Run),
}

fn utf8(arg: OsString, what: &str) -> Result<String, String> {
    arg.into_string()
        .map_err(|raw| format!("{what}: {} is not valid UTF-8", raw.to_string_lossy()))
}

impl Invocation {
    pub fn parse(args: Vec<OsString>, stdin_is_tty: bool) -> Result<Self, String> {
        let mut args = args.into_iter();
        let mut tsp = false;
        let mut read_rc = true;
        let mut state_fd = None;
        let mut command = false;
        let mut stdin = false;
        let mut noexec = false;
        let mut flags = Vec::new();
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
            match arg.as_str() {
                "--version" | "-V" => return Ok(Self::Version),
                "--help" | "-h" => return Ok(Self::Help),
                "--rpc" => return Ok(Self::Rpc),
                "--sweep" => return Ok(Self::Sweep),
                "--worker" | "--worker-body" => {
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
                    return Ok(if arg == "--worker" {
                        Self::Worker { self_cap }
                    } else {
                        Self::WorkerBody { self_cap }
                    });
                }
                "--socket" => {
                    let path = args.next().ok_or("--socket requires a path")?;
                    return Ok(Self::Socket(PathBuf::from(path)));
                }
                "--tsp" => tsp = true,
                "--norc" => read_rc = false,
                "--state-fd" => {
                    let fd = utf8(
                        args.next().ok_or("--state-fd requires a descriptor")?,
                        "--state-fd",
                    )?;
                    state_fd = Some(
                        fd.parse::<i32>()
                            .map_err(|_| format!("--state-fd {fd}: not a descriptor"))?,
                    );
                }
                "--" => {
                    operands.extend(args);
                    break;
                }
                "-o" => {
                    let name = utf8(args.next().ok_or("-o requires an option name")?, "-o")?;
                    let id = honoured_option(OptionId::find(&name, Scope::Set))
                        .ok_or_else(|| format!("-o {name}: unsupported option name"))?;
                    flags.push(id);
                }
                short if short.starts_with('-') && !short.starts_with("--") && short.len() > 1 => {
                    for letter in short[1..].chars() {
                        match letter {
                            'c' => command = true,
                            's' => stdin = true,
                            'n' => noexec = true,
                            'l' | 'i' => {}
                            other => flags.push(
                                honoured_option(OptionId::by_letter(other))
                                    .ok_or_else(|| format!("-{other}: invalid option"))?,
                            ),
                        }
                    }
                }
                _ => {
                    operands.push(raw);
                    operands.extend(args);
                    break;
                }
            }
        }
        if command && operands.is_empty() {
            return Err("-c requires a command string".to_string());
        }
        let (input, name) = if command {
            let script = utf8(operands.remove(0), "-c")?;
            let name = if operands.is_empty() {
                None
            } else {
                Some(utf8(operands.remove(0), "-c name")?)
            };
            (Input::Command(script), name)
        } else if stdin {
            (Input::Stdin, None)
        } else if !operands.is_empty() {
            let file = PathBuf::from(operands.remove(0));
            let name = file.to_string_lossy().into_owned();
            (Input::File(file), Some(name))
        } else if stdin_is_tty && !noexec {
            return Ok(Self::Interactive { tsp, read_rc });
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
            tsp,
            flags,
            state_fd,
            noexec,
        }))
    }
}
