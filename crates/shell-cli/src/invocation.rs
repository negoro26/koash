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
}

pub enum Invocation {
    Version,
    Help,
    Acp,
    Rpc,
    Socket(PathBuf),
    Interactive { tsp: bool, read_rc: bool },
    Run(Run),
}

fn flag_named(name: &str) -> Result<Flag, String> {
    match name {
        "errexit" => Ok(Flag::Errexit),
        "nounset" => Ok(Flag::Nounset),
        "noglob" => Ok(Flag::Noglob),
        "pipefail" => Ok(Flag::Pipefail),
        other => Err(format!("-o {other}: unsupported option name")),
    }
}

impl Invocation {
    pub fn parse(args: Vec<String>, stdin_is_tty: bool) -> Result<Self, String> {
        let mut args = args.into_iter().peekable();
        let mut tsp = false;
        let mut read_rc = true;
        let mut state_fd = None;
        let mut command = false;
        let mut stdin = false;
        let mut flags = Vec::new();
        while let Some(arg) = args.peek().cloned() {
            match arg.as_str() {
                "--version" | "-V" => return Ok(Self::Version),
                "--help" | "-h" => return Ok(Self::Help),
                "--acp" => return Ok(Self::Acp),
                "--rpc" => return Ok(Self::Rpc),
                "--socket" => {
                    args.next();
                    let path = args.next().ok_or("--socket requires a path")?;
                    return Ok(Self::Socket(PathBuf::from(path)));
                }
                "--tsp" => tsp = true,
                "--norc" => read_rc = false,
                "--state-fd" => {
                    args.next();
                    let fd = args.next().ok_or("--state-fd requires a descriptor")?;
                    state_fd = Some(
                        fd.parse::<i32>()
                            .map_err(|_| format!("--state-fd {fd}: not a descriptor"))?,
                    );
                    continue;
                }
                "--" => {
                    args.next();
                    break;
                }
                "-o" => {
                    args.next();
                    let name = args.next().ok_or("-o requires an option name")?;
                    flags.push(flag_named(&name)?);
                    continue;
                }
                short if short.starts_with('-') && !short.starts_with("--") && short.len() > 1 => {
                    for letter in short[1..].chars() {
                        match letter {
                            'c' => command = true,
                            's' => stdin = true,
                            'e' => flags.push(Flag::Errexit),
                            'u' => flags.push(Flag::Nounset),
                            'f' => flags.push(Flag::Noglob),
                            'l' | 'i' => {}
                            other => return Err(format!("-{other}: invalid option")),
                        }
                    }
                }
                _ => break,
            }
            args.next();
        }
        let mut operands: Vec<String> = args.collect();
        let run = |input, name, args| {
            Self::Run(Run {
                input,
                name,
                args,
                tsp,
                flags: flags.clone(),
                state_fd,
            })
        };
        if command {
            if operands.is_empty() {
                return Err("-c requires a command string".to_string());
            }
            let script = operands.remove(0);
            let name = (!operands.is_empty()).then(|| operands.remove(0));
            return Ok(run(Input::Command(script), name, operands));
        }
        if stdin {
            return Ok(run(Input::Stdin, None, operands));
        }
        if !operands.is_empty() {
            let file = operands.remove(0);
            return Ok(run(Input::File(PathBuf::from(&file)), Some(file), operands));
        }
        if stdin_is_tty {
            return Ok(Self::Interactive { tsp, read_rc });
        }
        Ok(run(Input::Stdin, None, Vec::new()))
    }
}
