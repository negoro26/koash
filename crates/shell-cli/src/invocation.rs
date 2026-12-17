use std::path::PathBuf;

pub enum Input {
    Command(String),
    File(PathBuf),
    Stdin,
}

#[derive(Clone, Copy)]
pub enum Flag {
    Errexit,
    Nounset,
    Noglob,
    Pipefail,
}

pub struct Run {
    pub input: Input,
    pub name: Option<String>,
    pub args: Vec<String>,
    pub tsp: bool,
    pub flags: Vec<Flag>,
    pub state_fd: Option<i32>,
    pub noexec: bool,
}

pub enum Invocation {
    Version,
    Help,
    Rpc,
    Socket(PathBuf),
    Interactive { tsp: bool, read_rc: bool },
    Run(Run),
}

impl Invocation {
    pub fn parse(args: Vec<String>, stdin_is_tty: bool) -> Result<Self, String> {
        let mut args = args.into_iter();
        let mut tsp = false;
        let mut read_rc = true;
        let mut state_fd = None;
        let mut command = false;
        let mut stdin = false;
        let mut noexec = false;
        let mut flags = Vec::new();
        let mut operands = Vec::new();
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--version" | "-V" => return Ok(Self::Version),
                "--help" | "-h" => return Ok(Self::Help),
                "--rpc" => return Ok(Self::Rpc),
                "--socket" => {
                    let path = args.next().ok_or("--socket requires a path")?;
                    return Ok(Self::Socket(PathBuf::from(path)));
                }
                "--tsp" => tsp = true,
                "--norc" => read_rc = false,
                "--state-fd" => {
                    let fd = args.next().ok_or("--state-fd requires a descriptor")?;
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
                    let name = args.next().ok_or("-o requires an option name")?;
                    flags.push(match name.as_str() {
                        "errexit" => Flag::Errexit,
                        "nounset" => Flag::Nounset,
                        "noglob" => Flag::Noglob,
                        "pipefail" => Flag::Pipefail,
                        other => return Err(format!("-o {other}: unsupported option name")),
                    });
                }
                short if short.starts_with('-') && !short.starts_with("--") && short.len() > 1 => {
                    for letter in short[1..].chars() {
                        match letter {
                            'c' => command = true,
                            's' => stdin = true,
                            'n' => noexec = true,
                            'e' => flags.push(Flag::Errexit),
                            'u' => flags.push(Flag::Nounset),
                            'f' => flags.push(Flag::Noglob),
                            'l' | 'i' => {}
                            other => return Err(format!("-{other}: invalid option")),
                        }
                    }
                }
                _ => {
                    operands.push(arg);
                    operands.extend(args);
                    break;
                }
            }
        }
        if command && operands.is_empty() {
            return Err("-c requires a command string".to_string());
        }
        let (input, name) = if command {
            let script = operands.remove(0);
            (
                Input::Command(script),
                (!operands.is_empty()).then(|| operands.remove(0)),
            )
        } else if stdin {
            (Input::Stdin, None)
        } else if !operands.is_empty() {
            let file = operands.remove(0);
            (Input::File(PathBuf::from(&file)), Some(file))
        } else if stdin_is_tty && !noexec {
            return Ok(Self::Interactive { tsp, read_rc });
        } else {
            (Input::Stdin, None)
        };
        Ok(Self::Run(Run {
            input,
            name,
            args: operands,
            tsp,
            flags,
            state_fd,
            noexec,
        }))
    }
}
