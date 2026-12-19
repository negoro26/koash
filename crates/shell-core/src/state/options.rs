use crate::value::Status;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Opt {
    Errexit,
    Pipefail,
    Noglob,
    Nullglob,
    Dotglob,
    Globstar,
    Nounset,
    Noclobber,
    Failglob,
    Nocaseglob,
    Nocasematch,
    PatsubReplacement,
    XpgEcho,
    ShiftVerbose,
    InheritErrexit,
    CdableVars,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    Set,
    Shopt,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Effect {
    Live(Opt),
    Inert { default: bool },
    Twin(&'static str),
    Refused,
}

#[derive(Debug)]
pub struct OptionDef {
    pub name: &'static str,
    pub letter: Option<char>,
    pub scope: Scope,
    pub effect: Effect,
}

const OFF: Effect = Effect::Inert { default: false };
const ON: Effect = Effect::Inert { default: true };

const fn set(name: &'static str, letter: Option<char>, effect: Effect) -> OptionDef {
    OptionDef {
        name,
        letter,
        scope: Scope::Set,
        effect,
    }
}

const fn shopt(name: &'static str, effect: Effect) -> OptionDef {
    OptionDef {
        name,
        letter: None,
        scope: Scope::Shopt,
        effect,
    }
}

static TABLE: [OptionDef; 86] = [
    set("allexport", Some('a'), OFF),
    set("braceexpand", Some('B'), ON),
    set("emacs", None, OFF),
    set("errexit", Some('e'), Effect::Live(Opt::Errexit)),
    set("errtrace", Some('E'), OFF),
    set("functrace", Some('T'), OFF),
    set("hashall", Some('h'), ON),
    set("histexpand", Some('H'), OFF),
    set("history", None, OFF),
    set("ignoreeof", None, OFF),
    set("interactive-comments", None, ON),
    set("keyword", Some('k'), OFF),
    set("monitor", Some('m'), OFF),
    set("noclobber", Some('C'), Effect::Live(Opt::Noclobber)),
    set("noexec", Some('n'), Effect::Refused),
    set("noglob", Some('f'), Effect::Live(Opt::Noglob)),
    set("nolog", None, OFF),
    set("notify", Some('b'), OFF),
    set("nounset", Some('u'), Effect::Live(Opt::Nounset)),
    set("onecmd", Some('t'), Effect::Refused),
    set("physical", Some('P'), OFF),
    set("pipefail", None, Effect::Live(Opt::Pipefail)),
    set("posix", None, OFF),
    set("privileged", Some('p'), OFF),
    set("verbose", Some('v'), OFF),
    set("vi", None, OFF),
    set("xtrace", Some('x'), OFF),
    shopt("array_expand_once", OFF),
    shopt("assoc_expand_once", OFF),
    shopt("autocd", OFF),
    shopt("bash_source_fullpath", OFF),
    shopt("cdable_vars", Effect::Live(Opt::CdableVars)),
    shopt("cdspell", OFF),
    shopt("checkhash", OFF),
    shopt("checkjobs", OFF),
    shopt("checkwinsize", ON),
    shopt("cmdhist", ON),
    shopt("compat31", OFF),
    shopt("compat32", OFF),
    shopt("compat40", OFF),
    shopt("compat41", OFF),
    shopt("compat42", OFF),
    shopt("compat43", OFF),
    shopt("compat44", OFF),
    shopt("complete_fullquote", ON),
    shopt("direxpand", OFF),
    shopt("dirspell", OFF),
    shopt("dotglob", Effect::Live(Opt::Dotglob)),
    shopt("execfail", OFF),
    shopt("expand_aliases", ON),
    shopt("extdebug", OFF),
    shopt("extglob", OFF),
    shopt("extquote", ON),
    shopt("failglob", Effect::Live(Opt::Failglob)),
    shopt("force_fignore", ON),
    shopt("globasciiranges", ON),
    shopt("globskipdots", ON),
    shopt("globstar", Effect::Live(Opt::Globstar)),
    shopt("gnu_errfmt", OFF),
    shopt("histappend", OFF),
    shopt("histreedit", OFF),
    shopt("histverify", OFF),
    shopt("hostcomplete", ON),
    shopt("huponexit", OFF),
    shopt("inherit_errexit", Effect::Live(Opt::InheritErrexit)),
    shopt("interactive_comments", Effect::Twin("interactive-comments")),
    shopt("lastpipe", OFF),
    shopt("lithist", OFF),
    shopt("localvar_inherit", OFF),
    shopt("localvar_unset", OFF),
    shopt("login_shell", OFF),
    shopt("mailwarn", OFF),
    shopt("no_empty_cmd_completion", OFF),
    shopt("nocaseglob", Effect::Live(Opt::Nocaseglob)),
    shopt("nocasematch", Effect::Live(Opt::Nocasematch)),
    shopt("noexpand_translation", OFF),
    shopt("nullglob", Effect::Live(Opt::Nullglob)),
    shopt("patsub_replacement", Effect::Live(Opt::PatsubReplacement)),
    shopt("progcomp", ON),
    shopt("progcomp_alias", OFF),
    shopt("promptvars", ON),
    shopt("restricted_shell", OFF),
    shopt("shift_verbose", Effect::Live(Opt::ShiftVerbose)),
    shopt("sourcepath", ON),
    shopt("varredir_close", OFF),
    shopt("xpg_echo", Effect::Live(Opt::XpgEcho)),
];

const _: () = assert!(TABLE.len() <= 128);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OptionId(u8);

impl OptionId {
    pub fn find(name: &str, scope: Scope) -> Option<Self> {
        Self::all(scope).find(|id| id.def().name == name)
    }

    pub fn by_letter(letter: char) -> Option<Self> {
        Self::all(Scope::Set).find(|id| id.def().letter == Some(letter))
    }

    pub fn all(scope: Scope) -> impl Iterator<Item = Self> {
        (0..TABLE.len() as u8)
            .map(OptionId)
            .filter(move |id| id.def().scope == scope)
    }

    pub fn def(self) -> &'static OptionDef {
        &TABLE[usize::from(self.0)]
    }
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Options {
    pub errexit: bool,
    pub pipefail: bool,
    pub noglob: bool,
    pub nullglob: bool,
    #[serde(default)]
    pub dotglob: bool,
    #[serde(default = "default_true")]
    pub globstar: bool,
    pub nounset: bool,
    pub unbound_status: Status,
    #[serde(default)]
    pub command: bool,
    #[serde(default)]
    pub noclobber: bool,
    #[serde(default)]
    pub failglob: bool,
    #[serde(default)]
    pub nocaseglob: bool,
    #[serde(default)]
    pub nocasematch: bool,
    #[serde(default = "default_true")]
    pub patsub_replacement: bool,
    #[serde(default)]
    pub xpg_echo: bool,
    #[serde(default)]
    pub shift_verbose: bool,
    #[serde(default)]
    pub inherit_errexit: bool,
    #[serde(default)]
    pub cdable_vars: bool,
    #[serde(default)]
    flipped: [u64; 2],
}

impl Default for Options {
    fn default() -> Self {
        Self {
            errexit: false,
            pipefail: false,
            noglob: false,
            nullglob: false,
            dotglob: false,
            globstar: true,
            nounset: false,
            unbound_status: Status::FAILURE,
            command: false,
            noclobber: false,
            failglob: false,
            nocaseglob: false,
            nocasematch: false,
            patsub_replacement: true,
            xpg_echo: false,
            shift_verbose: false,
            inherit_errexit: false,
            cdable_vars: false,
            flipped: [0; 2],
        }
    }
}

impl Options {
    fn live(&self, opt: Opt) -> bool {
        match opt {
            Opt::Errexit => self.errexit,
            Opt::Pipefail => self.pipefail,
            Opt::Noglob => self.noglob,
            Opt::Nullglob => self.nullglob,
            Opt::Dotglob => self.dotglob,
            Opt::Globstar => self.globstar,
            Opt::Nounset => self.nounset,
            Opt::Noclobber => self.noclobber,
            Opt::Failglob => self.failglob,
            Opt::Nocaseglob => self.nocaseglob,
            Opt::Nocasematch => self.nocasematch,
            Opt::PatsubReplacement => self.patsub_replacement,
            Opt::XpgEcho => self.xpg_echo,
            Opt::ShiftVerbose => self.shift_verbose,
            Opt::InheritErrexit => self.inherit_errexit,
            Opt::CdableVars => self.cdable_vars,
        }
    }

    fn live_mut(&mut self, opt: Opt) -> &mut bool {
        match opt {
            Opt::Errexit => &mut self.errexit,
            Opt::Pipefail => &mut self.pipefail,
            Opt::Noglob => &mut self.noglob,
            Opt::Nullglob => &mut self.nullglob,
            Opt::Dotglob => &mut self.dotglob,
            Opt::Globstar => &mut self.globstar,
            Opt::Nounset => &mut self.nounset,
            Opt::Noclobber => &mut self.noclobber,
            Opt::Failglob => &mut self.failglob,
            Opt::Nocaseglob => &mut self.nocaseglob,
            Opt::Nocasematch => &mut self.nocasematch,
            Opt::PatsubReplacement => &mut self.patsub_replacement,
            Opt::XpgEcho => &mut self.xpg_echo,
            Opt::ShiftVerbose => &mut self.shift_verbose,
            Opt::InheritErrexit => &mut self.inherit_errexit,
            Opt::CdableVars => &mut self.cdable_vars,
        }
    }

    fn flip(&mut self, id: OptionId) -> &mut u64 {
        &mut self.flipped[usize::from(id.0 / 64)]
    }

    pub fn get(&self, id: OptionId) -> bool {
        match id.def().effect {
            Effect::Live(opt) => self.live(opt),
            Effect::Inert { default } => {
                default ^ (self.flipped[usize::from(id.0 / 64)] >> (id.0 % 64) & 1 == 1)
            }
            Effect::Twin(name) => self.is_set_named(name),
            Effect::Refused => false,
        }
    }

    pub fn can_set(id: OptionId, on: bool) -> bool {
        match id.def().effect {
            Effect::Live(_) => true,
            Effect::Inert { default } => on == default,
            Effect::Twin(name) => {
                OptionId::find(name, Scope::Set).is_some_and(|twin| Self::can_set(twin, on))
            }
            Effect::Refused => false,
        }
    }

    pub fn set(&mut self, id: OptionId, on: bool) {
        match id.def().effect {
            Effect::Live(opt) => *self.live_mut(opt) = on,
            Effect::Inert { default } => {
                let bit = 1u64 << (id.0 % 64);
                if on == default {
                    *self.flip(id) &= !bit;
                } else {
                    *self.flip(id) |= bit;
                }
            }
            Effect::Twin(name) => {
                if let Some(twin) = OptionId::find(name, Scope::Set) {
                    self.set(twin, on);
                }
            }
            Effect::Refused => {}
        }
    }

    pub fn enabled(&self, scope: Scope) -> String {
        let mut names = OptionId::all(scope)
            .filter(|id| self.get(*id))
            .map(|id| id.def().name);
        let mut out = names.next().unwrap_or_default().to_string();
        for name in names {
            out.push(':');
            out.push_str(name);
        }
        out
    }

    pub fn flag_string(&self, interactive: bool) -> String {
        let mut letters: Vec<char> = OptionId::all(Scope::Set)
            .filter(|id| self.get(*id))
            .filter_map(|id| id.def().letter)
            .collect();
        if interactive {
            letters.push('i');
        }
        letters.sort_by_key(|letter| (letter.is_ascii_uppercase(), *letter));
        if self.command {
            letters.push('c');
        }
        letters.into_iter().collect()
    }

    pub fn is_set_named(&self, name: &str) -> bool {
        OptionId::find(name, Scope::Set).is_some_and(|id| self.get(id))
    }
}
