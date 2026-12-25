use std::borrow::Cow;
use std::cell::{Cell, LazyCell, OnceCell};
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fmt;
use std::hash::{BuildHasher, RandomState};
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};
use shell_syntax::Status;
use shell_syntax::ast::Name;

use crate::state::options::{Options, Scope};

const DEFAULT_IFS: &str = " \t\n";
const BASH_VERSION: &str = "5.3.0(1)-release";
const BASH_VERSINFO: [&str; 6] = ["5", "3", "0", "1", "release", MACHTYPE];
const MACHTYPE: &str = if cfg!(target_arch = "aarch64") {
    "aarch64-unknown-linux-gnu"
} else {
    "x86_64-pc-linux-gnu"
};
const PLATFORM: [(&str, &str); 3] = [
    ("OSTYPE", "linux-gnu"),
    ("HOSTTYPE", std::env::consts::ARCH),
    ("MACHTYPE", MACHTYPE),
];
const SET_AT_START: usize = 12;
const COMPUTED: [&str; 13] = [
    "BASHOPTS",
    "BASHPID",
    "BASH_SUBSHELL",
    "EPOCHREALTIME",
    "EPOCHSECONDS",
    "EUID",
    "LINENO",
    "PPID",
    "RANDOM",
    "SECONDS",
    "SHELLOPTS",
    "SRANDOM",
    "UID",
];
const DERIVED: [&str; 6] = [
    "BASH_LINENO",
    "BASH_SOURCE",
    "BASH_VERSINFO",
    "FUNCNAME",
    "GROUPS",
    "PIPESTATUS",
];
static GROUPS: LazyLock<Variable> = LazyLock::new(|| {
    let own = nix::unistd::getgid();
    let others = nix::unistd::getgroups().unwrap_or_default();
    let ids = std::iter::once(own).chain(others.into_iter().filter(|id| *id != own));
    Variable::list(ids.map(|id| id.to_string()))
});

type EnvPairs = Arc<[(OsString, OsString)]>;
type PipeStatus = (OnceCell<Variable>, Option<Status>);

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum VarValue {
    #[default]
    Unset,
    Scalar(String),
    Indexed(BTreeMap<u64, String>),
    Assoc(BTreeMap<String, String>),
}

impl VarValue {
    pub fn is_set(&self) -> bool {
        !matches!(self, Self::Unset)
    }

    pub fn end(&self) -> u64 {
        match self {
            Self::Indexed(m) => m.keys().next_back().map_or(0, |k| k + 1),
            Self::Scalar(_) => 1,
            Self::Unset | Self::Assoc(_) => 0,
        }
    }

    pub fn first(&self) -> Option<&str> {
        match self {
            Self::Unset => None,
            Self::Scalar(s) => Some(s),
            Self::Indexed(m) => m.get(&0).map(String::as_str),
            Self::Assoc(m) => m.get("0").map(String::as_str),
        }
    }

    pub fn count(&self) -> usize {
        match self {
            Self::Unset => 0,
            Self::Scalar(_) => 1,
            Self::Indexed(m) => m.len(),
            Self::Assoc(m) => m.len(),
        }
    }

    pub fn values(&self) -> Vec<&str> {
        match self {
            Self::Unset => Vec::new(),
            Self::Scalar(s) => vec![s],
            Self::Indexed(m) => m.values().map(String::as_str).collect(),
            Self::Assoc(m) => m.values().map(String::as_str).collect(),
        }
    }

    pub fn keys(&self) -> Vec<String> {
        match self {
            Self::Unset => Vec::new(),
            Self::Scalar(_) => vec!["0".to_string()],
            Self::Indexed(m) => m.keys().map(u64::to_string).collect(),
            Self::Assoc(m) => m.keys().cloned().collect(),
        }
    }
}

const MAX_REFERENCES: usize = 8;

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Variable {
    pub value: VarValue,
    pub exported: bool,
    pub readonly: bool,
    pub integer: bool,
    #[serde(default)]
    pub case: CaseAttr,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refers: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub getopts: Option<GetoptsCursor>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unassigned: bool,
}

impl Variable {
    pub fn is_set(&self) -> bool {
        self.value.is_set() && !self.unassigned
    }

    pub fn attributes(&self) -> String {
        let kind = match self.value {
            VarValue::Indexed(_) => "a",
            VarValue::Assoc(_) => "A",
            _ => "",
        };
        let mut out = String::from(kind);
        for (on, letter) in [
            (self.integer, 'i'),
            (self.readonly, 'r'),
            (self.exported, 'x'),
            (self.case == CaseAttr::Upper, 'u'),
            (self.case == CaseAttr::Lower, 'l'),
        ] {
            if on {
                out.push(letter);
            }
        }
        out
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct GetoptsCursor {
    pub optind: usize,
    pub offset: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum CaseAttr {
    #[default]
    Plain,
    Upper,
    Lower,
}

impl CaseAttr {
    pub fn apply(self, text: String) -> String {
        match self {
            Self::Plain => text,
            Self::Upper => text.to_ascii_uppercase(),
            Self::Lower => text.to_ascii_lowercase(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Key {
    Index(u64),
    Text(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VarError {
    Readonly(String),
    NotInFunction,
    WrongArrayKind(String),
    BadReference(String),
}

impl fmt::Display for VarError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Readonly(name) => write!(f, "{name}: readonly variable"),
            Self::NotInFunction => f.write_str("can only be used in a function"),
            Self::BadReference(name) => {
                write!(
                    f,
                    "`{name}': a reference needs the name of another variable"
                )
            }
            Self::WrongArrayKind(name) => write!(f, "{name}: not an array of that kind"),
        }
    }
}

impl std::error::Error for VarError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FrameKind {
    Function(Box<str>),
    Source,
    Isolated,
}

impl FrameKind {
    fn call(&self) -> Option<&str> {
        match self {
            Self::Function(name) => Some(name),
            Self::Source => Some("source"),
            Self::Isolated => None,
        }
    }
}

#[derive(Debug, Clone)]
enum EnvView {
    Inherited,
    Stale,
    Fresh(EnvPairs),
}

#[derive(Debug, Clone, Copy)]
enum Computed {
    Random,
    Srandom,
    Seconds,
    Lineno,
    BashPid,
    Subshell,
    Ppid,
    Uid,
    Euid,
    ShellOpts,
    BashOpts,
    EpochSeconds,
    EpochRealtime,
}

impl Computed {
    fn bit(self) -> u16 {
        1 << self as u16
    }
    #[inline(always)]
    fn of(name: &str) -> Option<Self> {
        let named = name.as_bytes().first().is_some_and(u8::is_ascii_uppercase);
        if named { Self::named(name) } else { None }
    }

    fn named(name: &str) -> Option<Self> {
        Some(match name {
            "RANDOM" => Self::Random,
            "SRANDOM" => Self::Srandom,
            "SECONDS" => Self::Seconds,
            "LINENO" => Self::Lineno,
            "BASHPID" => Self::BashPid,
            "BASH_SUBSHELL" => Self::Subshell,
            "PPID" => Self::Ppid,
            "UID" => Self::Uid,
            "EUID" => Self::Euid,
            "SHELLOPTS" => Self::ShellOpts,
            "BASHOPTS" => Self::BashOpts,
            "EPOCHSECONDS" => Self::EpochSeconds,
            "EPOCHREALTIME" => Self::EpochRealtime,
            _ => return None,
        })
    }

    fn integer(self) -> bool {
        !matches!(
            self,
            Self::Lineno
                | Self::Subshell
                | Self::ShellOpts
                | Self::BashOpts
                | Self::EpochSeconds
                | Self::EpochRealtime
        )
    }

    fn readonly(self) -> bool {
        matches!(
            self,
            Self::Ppid | Self::Uid | Self::Euid | Self::ShellOpts | Self::BashOpts
        )
    }
}

impl Variable {
    fn scalar(value: impl Into<String>) -> Self {
        Self {
            value: VarValue::Scalar(value.into()),
            ..Self::default()
        }
    }

    fn list(items: impl Iterator<Item = String>) -> Self {
        Self {
            value: VarValue::Indexed((0..).zip(items).collect()),
            ..Self::default()
        }
    }
}

#[derive(Debug, Clone)]
struct Frame {
    kind: FrameKind,
    line: u32,
    file: Option<Arc<str>>,
    saved: FxHashMap<Box<str>, Option<Variable>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CallSite {
    function: Option<String>,
    line: u32,
    file: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VarsSnapshot {
    pub vars: BTreeMap<String, Variable>,
    pub positional: Vec<String>,
    pub script_name: String,
    #[serde(default)]
    pub last_background: Option<i32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub calls: Vec<CallSite>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    #[serde(default)]
    pub line: u32,
    #[serde(default)]
    pub(crate) seconds: i64,
    #[serde(default)]
    pub(crate) plain: u16,
}

#[derive(Debug, Clone, Default)]
struct Store {
    table: FxHashMap<Box<str>, Variable>,
    foreign: Vec<(OsString, OsString)>,
}

impl Store {
    fn from_process_env() -> Self {
        let mut store = Self::default();
        let env = std::env::vars_os();
        store.table.reserve(env.size_hint().0 + SET_AT_START);
        for (key, value) in env {
            match (key.into_string(), value.into_string()) {
                (Ok(key), Ok(value)) if is_name(&key) => {
                    if key != "IFS" {
                        store.table.insert(
                            key.into_boxed_str(),
                            Variable {
                                value: VarValue::Scalar(value),
                                exported: true,
                                ..Variable::default()
                            },
                        );
                    }
                }
                (key, value) => store.foreign.push((
                    key.map_or_else(|raw| raw, OsString::from),
                    value.map_or_else(|raw| raw, OsString::from),
                )),
            }
        }
        for (name, value) in [("IFS", DEFAULT_IFS), ("BASH_VERSION", BASH_VERSION)] {
            store.table.insert(name.into(), Variable::scalar(value));
        }
        for (name, value) in PLATFORM {
            let entry = store.table.entry(name.into());
            entry.or_insert_with(|| Variable::scalar(value));
        }
        let entry = store.table.entry("HOSTNAME".into());
        entry.or_insert_with(|| {
            let name = nix::unistd::gethostname().unwrap_or_default();
            Variable::scalar(into_text(name))
        });
        let entry = store.table.entry("OPTERR".into()).or_default();
        entry.value = VarValue::Scalar("1".into());
        store
    }
}

fn into_text(raw: OsString) -> String {
    raw.into_string()
        .unwrap_or_else(|raw| raw.to_string_lossy().into_owned())
}

fn system_random() -> u32 {
    RandomState::new().hash_one(0u8) as u32
}

static VERSINFO: LazyLock<Variable> = LazyLock::new(|| Variable {
    readonly: true,
    ..Variable::list(BASH_VERSINFO.into_iter().map(str::to_string))
});

fn since_epoch() -> Duration {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    now.unwrap_or_default()
}

pub fn epoch_now() -> i64 {
    i64::try_from(since_epoch().as_secs()).unwrap_or(i64::MAX)
}

fn next_seed(seed: u32) -> u32 {
    let last = i64::from(if seed == 0 { 123_459_876 } else { seed });
    let (high, low) = (last / 127_773, last % 127_773);
    let next = 16_807 * low - 2_836 * high;
    (if next < 0 { next + 0x7fff_ffff } else { next }) as u32
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub(crate) struct Identity {
    pid: i32,
    parent: i32,
    #[serde(default)]
    level: i32,
}

impl Identity {
    fn of_process() -> Self {
        Self {
            pid: nix::unistd::getpid().as_raw(),
            parent: nix::unistd::getppid().as_raw(),
            level: 0,
        }
    }
}

#[derive(Debug, Clone)]
struct Dynamic {
    inherited: Option<Identity>,
    own: Computable,
    level: i32,
    started_epoch: i64,
    lineno: u32,
}

#[derive(Debug, Clone)]
pub(crate) struct Computable {
    random: Cell<Option<u32>>,
    drawn: Cell<u32>,
    plain: u16,
    started: Instant,
    seconds_offset: i64,
}

impl Default for Dynamic {
    fn default() -> Self {
        Self {
            inherited: None,
            own: Computable {
                random: Cell::new(None),
                drawn: Cell::new(0),
                plain: 0,
                started: Instant::now(),
                seconds_offset: 0,
            },
            level: 0,
            started_epoch: epoch_now(),
            lineno: 0,
        }
    }
}

impl Dynamic {
    fn identity(&self) -> Identity {
        Identity {
            level: self.level,
            ..self.inherited.unwrap_or_else(Identity::of_process)
        }
    }
}

impl Computable {
    fn seed_random(&self, seed: Option<u32>) {
        self.random.set(seed);
        self.drawn.set(0);
    }

    fn next_random(&self) -> u32 {
        let mut seed = self.random.get().unwrap_or_else(system_random);
        loop {
            seed = next_seed(seed);
            let drawn = ((seed >> 16) ^ (seed & 0xffff)) & 0x7fff;
            if drawn != self.drawn.get() {
                self.random.set(Some(seed));
                self.drawn.set(drawn);
                return drawn;
            }
        }
    }

    fn seconds(&self) -> i64 {
        self.started.elapsed().as_secs() as i64 + self.seconds_offset
    }
}

#[derive(Debug, Default)]
struct Positional {
    items: Vec<String>,
    shifted: usize,
}

impl Positional {
    fn shift(&mut self, count: usize) {
        let end = self.shifted + count;
        self.items[self.shifted..end].fill_with(String::new);
        self.shifted = end;
        if self.shifted * 2 >= self.items.len() {
            self.items.drain(..self.shifted);
            self.shifted = 0;
        }
    }
}

impl std::ops::Deref for Positional {
    type Target = [String];

    fn deref(&self) -> &[String] {
        &self.items[self.shifted..]
    }
}

impl Clone for Positional {
    fn clone(&self) -> Self {
        self.to_vec().into()
    }
}

impl From<Vec<String>> for Positional {
    fn from(items: Vec<String>) -> Self {
        Self { items, shifted: 0 }
    }
}

impl From<Positional> for Vec<String> {
    fn from(mut args: Positional) -> Self {
        args.items.drain(..args.shifted);
        args.items
    }
}

pub struct Vars {
    store: LazyCell<Store>,
    pipestatus: OnceCell<Variable>,
    pipestatus_single: Option<Status>,
    funcname: OnceCell<Variable>,
    bash_source: OnceCell<Variable>,
    bash_lineno: OnceCell<Variable>,
    frames: Vec<Frame>,
    file: Option<Arc<str>>,
    first_line: u32,
    positional: Positional,
    script_name: String,
    last_background: Option<i32>,
    env: EnvView,
    dynamic: Dynamic,
    has_refs: bool,
    export_all: bool,
}

impl Clone for Vars {
    fn clone(&self) -> Self {
        let mut vars = Self {
            store: LazyCell::new(Store::default),
            pipestatus: self.pipestatus.clone(),
            pipestatus_single: self.pipestatus_single,
            funcname: OnceCell::new(),
            bash_source: OnceCell::new(),
            bash_lineno: OnceCell::new(),
            frames: self.frames.clone(),
            file: self.file.clone(),
            first_line: self.first_line,
            positional: self.positional.clone(),
            script_name: self.script_name.clone(),
            last_background: self.last_background,
            env: self.env.clone(),
            dynamic: self.dynamic.clone(),
            has_refs: self.has_refs,
            export_all: self.export_all,
        };
        *LazyCell::force_mut(&mut vars.store) = Store::clone(&self.store);
        vars
    }
}

impl Default for Vars {
    fn default() -> Self {
        Self::new()
    }
}

fn is_name(text: &str) -> bool {
    !text.starts_with(|c: char| c.is_ascii_digit())
        && !text.is_empty()
        && text.bytes().all(|b| b == b'_' || b.is_ascii_alphanumeric())
}

impl Vars {
    pub fn new() -> Self {
        Self {
            store: LazyCell::new(Store::default),
            pipestatus: OnceCell::new(),
            pipestatus_single: None,
            funcname: OnceCell::new(),
            bash_source: OnceCell::new(),
            bash_lineno: OnceCell::new(),
            frames: Vec::new(),
            file: None,
            first_line: 1,
            positional: Positional::default(),
            script_name: "koa".to_string(),
            last_background: None,
            env: EnvView::Stale,
            dynamic: Dynamic::default(),
            has_refs: false,
            export_all: false,
        }
    }

    pub fn from_process_env() -> Self {
        Self {
            store: LazyCell::new(Store::from_process_env),
            env: EnvView::Inherited,
            ..Self::new()
        }
    }

    fn calls(&self) -> impl Iterator<Item = (&str, &Frame)> {
        let frames = self.frames.iter().rev();
        frames.filter_map(|frame| Some((frame.kind.call()?, frame)))
    }

    pub fn call_line(&self, depth: usize) -> Option<(u32, Option<&str>)> {
        let (_, frame) = self.calls().nth(depth)?;
        Some((frame.line, frame.file.as_deref()))
    }

    pub fn call_name(&self, depth: usize) -> &str {
        self.calls().nth(depth).map_or("main", |(name, _)| name)
    }

    pub fn file(&self) -> Option<&Arc<str>> {
        self.file.as_ref()
    }

    pub fn names(&self) -> impl Iterator<Item = &str> {
        let set = self.store.table.iter().filter(|(_, v)| v.is_set());
        let set = set.map(|(name, _)| &**name);
        let computed = COMPUTED.into_iter();
        set.filter(|name| self.computes(name).is_none())
            .chain(computed.filter(|name| self.computes(name).is_some()))
            .chain(DERIVED.into_iter().filter(|name| self.get(name).is_some()))
    }

    #[inline(always)]
    fn computes(&self, name: &str) -> Option<Computed> {
        Computed::of(name).filter(|var| self.dynamic.own.plain & var.bit() == 0)
    }

    #[cold]
    #[inline(never)]
    fn read(&self, var: Computed, options: &Options) -> String {
        match var {
            Computed::Random => self.dynamic.own.next_random().to_string(),
            Computed::Srandom => system_random().to_string(),
            Computed::Seconds => self.dynamic.own.seconds().to_string(),
            Computed::Lineno => self.dynamic.lineno.to_string(),
            Computed::Subshell => self.dynamic.level.to_string(),
            Computed::BashPid => std::process::id().to_string(),
            Computed::Ppid => self.identity().parent.to_string(),
            Computed::Uid => nix::unistd::getuid().to_string(),
            Computed::Euid => nix::unistd::geteuid().to_string(),
            Computed::ShellOpts => options.enabled(Scope::Set),
            Computed::BashOpts => options.enabled(Scope::Shopt),
            Computed::EpochSeconds => epoch_now().to_string(),
            Computed::EpochRealtime => {
                let now = since_epoch();
                format!("{}.{:06}", now.as_secs(), now.subsec_micros())
            }
        }
    }

    fn locked(&self, name: &str, var: Computed) -> bool {
        var.readonly() || self.store.table.get(name).is_some_and(|v| v.readonly)
    }

    #[cold]
    #[inline(never)]
    fn assign_computed(&mut self, name: &str, var: Computed, value: &str) -> Result<(), VarError> {
        if self.locked(name, var) {
            return Err(VarError::Readonly(name.to_string()));
        }
        let number = value.trim().parse::<i64>().unwrap_or(0);
        match var {
            Computed::Random => self.dynamic.own.seed_random(Some(number as u32)),
            Computed::Seconds => {
                self.dynamic.own.started = Instant::now();
                self.dynamic.own.seconds_offset = number;
            }
            Computed::Subshell => self.dynamic.level = number as i32,
            _ => return Ok(()),
        }
        if self.store.table.get(name).is_some_and(|v| v.exported) {
            self.slot(name).value = VarValue::Scalar(value.to_string());
        }
        Ok(())
    }

    fn describe(&self, name: &str, var: Computed, value: VarValue) -> Variable {
        let given = self.store.table.get(name);
        Variable {
            value,
            exported: given.is_some_and(|v| v.exported),
            readonly: self.locked(name, var),
            integer: var.integer(),
            ..Variable::default()
        }
    }

    pub fn is_integer(&self, name: &str) -> bool {
        self.get(name).is_some_and(|v| v.integer)
            || self.computes(name).is_some_and(Computed::integer)
    }

    pub fn is_declared(&self, name: &str) -> bool {
        self.get(name).is_some() || self.computes(name).is_some()
    }

    pub fn all(&self, options: &Options) -> BTreeMap<String, Variable> {
        let mut vars = self.snapshot().vars;
        let derived = DERIVED
            .iter()
            .filter_map(|name| Some((name, self.get(name)?)));
        vars.extend(derived.map(|(name, var)| (name.to_string(), var.clone())));
        for name in COMPUTED {
            if let Some(var) = self.computes(name) {
                let value = VarValue::Scalar(self.peek(var, options));
                vars.insert(name.to_string(), self.describe(name, var, value));
            }
        }
        vars
    }

    fn peek(&self, var: Computed, options: &Options) -> String {
        let held = (self.dynamic.own.random.get(), self.dynamic.own.drawn.get());
        let text = self.read(var, options);
        self.dynamic.own.random.set(held.0);
        self.dynamic.own.drawn.set(held.1);
        text
    }

    fn table_mut(&mut self) -> &mut FxHashMap<Box<str>, Variable> {
        &mut LazyCell::force_mut(&mut self.store).table
    }

    pub(crate) fn set_export_all(&mut self, on: bool) {
        self.export_all = on;
    }

    pub(crate) fn retain_foreign(&mut self, keep: impl FnMut(&(OsString, OsString)) -> bool) {
        let foreign = &mut LazyCell::force_mut(&mut self.store).foreign;
        let before = foreign.len();
        foreign.retain(keep);
        let changed = foreign.len() != before;
        self.touch_env(changed);
    }

    pub fn has_refs(&self) -> bool {
        self.has_refs
    }

    pub fn reference(&self, name: &str) -> Option<&str> {
        if !self.has_refs {
            return None;
        }
        self.store.table.get(name)?.refers.as_deref()
    }

    pub fn declared(&self, name: &str, options: &Options) -> Option<Cow<'_, Variable>> {
        if let Some(var) = self.computes(name) {
            let value = VarValue::Scalar(self.read(var, options));
            return Some(Cow::Owned(self.describe(name, var, value)));
        }
        match self.reference(name) {
            Some(_) => self.store.table.get(name),
            None => self.get(name),
        }
        .map(Cow::Borrowed)
    }

    pub fn resolved<'a>(&'a self, name: &'a str) -> &'a str {
        let mut name = name;
        for _ in 0..MAX_REFERENCES {
            match self.reference(name) {
                Some(target) => name = target,
                None => break,
            }
        }
        name
    }

    pub fn attributes(&self, name: &str) -> String {
        match (self.get(name), self.computes(name)) {
            (_, Some(var)) => self.describe(name, var, VarValue::Unset).attributes(),
            (Some(var), None) => var.attributes(),
            (None, None) => String::new(),
        }
    }

    fn follow(&self, name: &Name) -> Option<Name> {
        let mut target = self.reference(name.as_str())?;
        for _ in 0..MAX_REFERENCES {
            match self.reference(target) {
                Some(next) => target = next,
                None => return Name::parse(target),
            }
        }
        None
    }

    pub fn refer(&mut self, name: &Name, target: &str) -> Result<(), VarError> {
        if !target.is_empty() && (Name::parse(target).is_none() || target == name.as_str()) {
            return Err(VarError::BadReference(target.to_string()));
        }
        self.journal_isolated(name.as_str());
        let old = self.store.table.get(name.as_str());
        if old.is_some_and(|v| v.readonly) {
            return Err(VarError::Readonly(name.to_string()));
        }
        self.touch_env(old.is_some_and(|v| v.exported));
        self.has_refs = true;
        let var = Variable {
            refers: Some(target.to_string()),
            ..Variable::default()
        };
        self.table_mut().insert(name.as_str().into(), var);
        Ok(())
    }

    pub fn drop_reference(&mut self, name: &Name, keep_text: bool) {
        let Some(target) = self.reference(name.as_str()).map(str::to_string) else {
            return;
        };
        self.journal_isolated(name.as_str());
        self.drop_var(name.as_str());
        if keep_text {
            let _ = self.set_scalar(name, target);
        }
    }

    pub fn get(&self, name: &str) -> Option<&Variable> {
        let name = self.resolved(name);
        if matches!(name.as_bytes().first(), Some(b'P' | b'F' | b'B' | b'G'))
            && let Some(computed) = self.computed(name)
        {
            return computed;
        }
        self.store.table.get(name)
    }

    #[cold]
    #[inline(never)]
    fn computed(&self, name: &str) -> Option<Option<&Variable>> {
        Some(match name {
            "PIPESTATUS" => match self.pipestatus_single {
                Some(code) => {
                    let list = || Variable::list(std::iter::once(code.to_string()));
                    Some(self.pipestatus.get_or_init(list))
                }
                None => self.pipestatus.get().filter(|v| v.value.is_set()),
            },
            "FUNCNAME" => self.in_function().then(|| {
                let names = self.calls().map(|(name, _)| name).chain(["main"]);
                let list = || Variable::list(names.map(str::to_string));
                self.funcname.get_or_init(list)
            }),
            "BASH_LINENO" => {
                let lines = self.calls().map(|(_, frame)| frame.line).chain([0]);
                let list = || Variable::list(lines.map(|line| line.to_string()));
                Some(self.bash_lineno.get_or_init(list))
            }
            "BASH_SOURCE" => self.file.as_ref().map(|current| {
                let callers = self.calls().filter_map(|(_, frame)| frame.file.as_ref());
                let files = std::iter::once(current).chain(callers);
                let list = || Variable::list(files.map(ToString::to_string));
                self.bash_source.get_or_init(list)
            }),
            "BASH_VERSINFO" => Some(&*VERSINFO),
            "GROUPS" => Some(&*GROUPS),
            _ => return None,
        })
    }

    pub fn scalar(&self, name: &str, options: &Options) -> Option<Cow<'_, str>> {
        if let Some(var) = self.computes(name) {
            return Some(Cow::Owned(self.read(var, options)));
        }
        match self.get_scalar(name) {
            Some(text) => Some(Cow::Borrowed(text)),
            None if self.has_refs => {
                let var = self.computes(self.resolved(name))?;
                Some(Cow::Owned(self.read(var, options)))
            }
            None => None,
        }
    }

    pub(crate) fn set_shell(&mut self, path: OsString) {
        let entry = self.table_mut().entry("BASH".into()).or_default();
        entry.value = VarValue::Scalar(into_text(path));
        let exported = entry.exported;
        self.touch_env(exported);
    }

    pub fn set_last_arg(&mut self, arg: &str) {
        self.journal_isolated("_");
        let table = self.table_mut();
        if let Some(var) = table.get_mut("_") {
            var.exported = false;
            match &mut var.value {
                VarValue::Scalar(text) => {
                    text.clear();
                    text.push_str(arg);
                }
                other => *other = VarValue::Scalar(arg.to_string()),
            }
        } else {
            table.insert(
                "_".into(),
                Variable {
                    value: VarValue::Scalar(arg.to_string()),
                    ..Variable::default()
                },
            );
        }
    }

    pub fn set_lineno(&mut self, line: u32) {
        self.dynamic.lineno = line;
    }

    pub(crate) fn take_first_line(&mut self) -> u32 {
        std::mem::replace(&mut self.first_line, 1)
    }

    pub fn lineno(&self) -> u32 {
        self.dynamic.lineno
    }

    pub fn get_scalar(&self, name: &str) -> Option<&str> {
        self.get(name)?.value.first()
    }

    pub fn is_set(&self, name: &str) -> bool {
        match self.computes(name) {
            Some(Computed::Random) => {
                self.dynamic.own.next_random();
                true
            }
            Some(_) => true,
            None => self.get(name).is_some_and(Variable::is_set),
        }
    }

    pub fn ifs(&self) -> &str {
        let assigned = LazyCell::get(&self.store).and_then(|s| s.table.get("IFS"));
        assigned
            .and_then(|v| v.value.first())
            .unwrap_or(DEFAULT_IFS)
    }

    pub fn started_epoch(&self) -> i64 {
        self.dynamic.started_epoch
    }

    pub fn script_name(&self) -> &str {
        &self.script_name
    }

    pub fn set_script_name(&mut self, name: impl Into<String>) {
        self.script_name = name.into();
    }

    pub fn set_bash_source(&mut self, file: &str) {
        self.file = Some(file.into());
        self.bash_source = OnceCell::new();
    }

    pub fn positional(&self) -> &[String] {
        &self.positional
    }

    pub fn set_positional(&mut self, params: Vec<String>) {
        self.positional = params.into();
    }

    pub fn replace_positional(&mut self, params: Vec<String>) -> Vec<String> {
        std::mem::replace(&mut self.positional, params.into()).into()
    }

    pub fn shift(&mut self, count: usize) -> bool {
        let fits = count <= self.positional.len();
        if fits {
            self.positional.shift(count);
        }
        fits
    }

    pub fn shell_pid(&self) -> i32 {
        self.identity().pid
    }

    pub(crate) fn enter_subshell(&mut self) -> Computable {
        let outer = self.dynamic.own.clone();
        self.dynamic.own.seed_random(None);
        outer
    }

    pub(crate) fn leave_subshell(&mut self, outer: Computable) {
        self.dynamic.own = outer;
    }

    pub(crate) fn identity(&self) -> Identity {
        self.dynamic.identity()
    }

    pub(crate) fn set_identity(&mut self, identity: Identity) {
        self.dynamic.inherited = Some(identity);
        self.dynamic.level = identity.level;
    }

    pub(crate) fn level(&self) -> i32 {
        self.dynamic.level
    }

    pub(crate) fn set_level(&mut self, level: i32) {
        self.dynamic.level = level;
    }

    pub(crate) fn shift_level(&mut self, by: i32) {
        self.dynamic.level = self.dynamic.level.wrapping_add(by);
    }

    pub fn last_background(&self) -> Option<i32> {
        self.last_background
    }

    pub fn set_last_background(&mut self, pid: Option<i32>) {
        self.last_background = pid;
    }

    pub(crate) fn pipestatus(&self) -> PipeStatus {
        (self.pipestatus.clone(), self.pipestatus_single)
    }

    pub(crate) fn restore_pipestatus(&mut self, held: PipeStatus) {
        (self.pipestatus, self.pipestatus_single) = held;
    }

    pub fn set_pipestatus(&mut self, codes: &[Status]) {
        if let [code] = codes {
            self.pipestatus_single = Some(*code);
            if self.pipestatus.get().is_some() {
                self.pipestatus = OnceCell::new();
            }
            return;
        }
        self.pipestatus_single = None;
        match self.pipestatus.get_mut().map(|v| &mut v.value) {
            Some(VarValue::Indexed(map)) if map.len() == codes.len() => {
                for (text, code) in map.values_mut().zip(codes) {
                    text.clear();
                    text.push_str(crate::state::io::decimal(
                        i64::from(code.code()),
                        &mut [0; 20],
                    ));
                }
            }
            _ => {
                self.pipestatus = OnceCell::from(Variable {
                    value: VarValue::Indexed(
                        (0..).zip(codes).map(|(i, c)| (i, c.to_string())).collect(),
                    ),
                    ..Variable::default()
                });
            }
        }
    }

    pub fn resolve_index(&self, name: &str, index: i64) -> Option<u64> {
        if index >= 0 {
            return Some(index as u64);
        }
        let end = self.get(name).map_or(0, |v| v.value.end());
        u64::try_from(i64::try_from(end).ok()?.checked_add(index)?).ok()
    }

    fn touch_env(&mut self, exported: bool) {
        if exported {
            self.env = EnvView::Stale;
        }
    }

    fn journal_isolated(&mut self, name: &str) {
        let mut frames = self.frames.iter_mut().rev();
        let Some(frame) = frames.find(|frame| frame.kind == FrameKind::Isolated) else {
            return;
        };
        if !frame.saved.contains_key(name) {
            let old = self.store.table.get(name).cloned();
            frame.saved.insert(name.into(), old);
        }
    }

    fn slot(&mut self, name: &str) -> &mut Variable {
        let target = Name::parse(name).and_then(|name| self.follow(&name));
        let name = target.as_ref().map_or(name, Name::as_str);
        self.journal_isolated(name);
        self.touch_env(self.store.table.get(name).is_some_and(|v| v.exported));
        self.table_mut().entry(name.into()).or_default()
    }

    fn modify<R>(
        &mut self,
        name: &Name,
        f: impl FnOnce(&mut Variable) -> Result<R, VarError>,
    ) -> Result<R, VarError> {
        let target = self.follow(name);
        let name = target.as_ref().unwrap_or(name);
        let key = name.as_str();
        if self.computes(key).is_some_and(Computed::readonly) {
            return Err(VarError::Readonly(name.to_string()));
        }
        self.journal_isolated(key);
        let table = self.table_mut();
        let (result, exported) = if let Some(var) = table.get_mut(key) {
            if var.readonly {
                return Err(VarError::Readonly(name.to_string()));
            }
            let exported = var.exported;
            var.unassigned = false;
            let result = f(var);
            (result, exported || var.exported)
        } else {
            if key == "BASH_VERSINFO" {
                return Err(VarError::Readonly(name.to_string()));
            }
            let mut var = Variable::default();
            let result = f(&mut var);
            let exported = var.exported;
            table.insert(key.into(), var);
            (result, exported)
        };
        self.touch_env(exported);
        result
    }

    fn put(&mut self, name: Box<str>, var: Option<Variable>) {
        match var {
            Some(var) => self.table_mut().insert(name, var),
            None => self.table_mut().remove(&name),
        };
    }

    fn drop_var(&mut self, name: &str) {
        if let Some(old) = self.table_mut().remove(name) {
            self.touch_env(old.exported);
        }
    }

    pub fn assign(&mut self, name: &Name, value: VarValue) -> Result<(), VarError> {
        self.modify(name, |var| {
            var.value = value;
            Ok(())
        })
    }

    pub fn declare_array(&mut self, name: &Name, empty: VarValue) -> Result<(), VarError> {
        self.modify(name, |var| {
            var.value = empty;
            var.unassigned = true;
            Ok(())
        })
    }

    pub fn is_computed(name: &str) -> bool {
        Computed::of(name).is_some()
    }

    pub fn has_isolated_frame(&self) -> bool {
        self.frames
            .iter()
            .any(|f| matches!(f.kind, FrameKind::Isolated))
    }

    #[inline]
    fn plain_text(&mut self, key: &str) -> Option<&mut String> {
        if !self.frames.is_empty() || self.has_refs || self.export_all {
            return None;
        }
        let table = &mut LazyCell::get_mut(&mut self.store)?.table;
        let var = table.get_mut(key)?;
        if var.readonly || var.exported || var.case != CaseAttr::Plain {
            return None;
        }
        match &mut var.value {
            VarValue::Scalar(text) => Some(text),
            _ => None,
        }
    }

    pub fn set_scalar_str(&mut self, name: &Name, value: &str) -> Result<(), VarError> {
        let key = name.as_str();
        if let Some(var) = self.computes(key) {
            return self.assign_computed(key, var, value);
        }
        if let Some(text) = self.plain_text(key) {
            text.clear();
            text.push_str(value);
            return Ok(());
        }
        self.set_scalar(name, value.to_owned())
    }

    pub fn set_scalar(&mut self, name: &Name, value: String) -> Result<(), VarError> {
        if self.reference(name.as_str()) == Some("") {
            return self.refer(name, &value);
        }
        if self.has_refs
            && let Some(target) = self.follow(name)
            && let Some(var) = self.computes(target.as_str())
        {
            return self.assign_computed(target.as_str(), var, &value);
        }
        if let Some(var) = self.computes(name.as_str()) {
            return self.assign_computed(name.as_str(), var, &value);
        }
        if let Some(text) = self.plain_text(name.as_str()) {
            *text = value;
            return Ok(());
        }
        let export_all = self.export_all;
        self.modify(name, |var| {
            var.exported |= export_all;
            let case = var.case;
            match &mut var.value {
                VarValue::Indexed(map) => {
                    map.insert(0, case.apply(value));
                }
                VarValue::Assoc(map) => {
                    map.insert("0".to_string(), case.apply(value));
                }
                other => *other = VarValue::Scalar(case.apply(value)),
            }
            Ok(())
        })
    }

    pub fn append_scalar(&mut self, name: &Name, suffix: &str) -> Result<(), VarError> {
        let export_all = self.export_all;
        self.modify(name, |var| {
            var.exported |= export_all;
            let suffix = var.case.apply(suffix.to_string());
            match &mut var.value {
                VarValue::Indexed(map) => map.entry(0).or_default().push_str(&suffix),
                VarValue::Assoc(map) => map.entry("0".to_string()).or_default().push_str(&suffix),
                VarValue::Scalar(s) => s.push_str(&suffix),
                other => *other = VarValue::Scalar(suffix),
            }
            Ok(())
        })
    }

    pub fn set_element(
        &mut self,
        name: &Name,
        key: Key,
        value: String,
        append: bool,
    ) -> Result<(), VarError> {
        let wrong = || VarError::WrongArrayKind(name.to_string());
        self.modify(name, |var| {
            let value = var.case.apply(value);
            let put = |slot: &mut String| {
                if append {
                    slot.push_str(&value);
                } else {
                    *slot = value;
                }
            };
            match (&mut var.value, key) {
                (VarValue::Assoc(map), Key::Text(k)) => put(map.entry(k).or_default()),
                (VarValue::Indexed(map), Key::Index(i)) => put(map.entry(i).or_default()),
                (VarValue::Assoc(_), Key::Index(_))
                | (VarValue::Indexed(_), Key::Text(_))
                | (_, Key::Text(_)) => return Err(wrong()),
                (slot, Key::Index(i)) => {
                    let mut map = BTreeMap::new();
                    if let VarValue::Scalar(old) = std::mem::take(slot) {
                        map.insert(0, old);
                    }
                    put(map.entry(i).or_default());
                    *slot = VarValue::Indexed(map);
                }
            }
            Ok(())
        })
    }

    pub fn put_elements(
        &mut self,
        name: &Name,
        elements: Vec<(Key, String)>,
        append: bool,
    ) -> Result<(), VarError> {
        self.modify(name, |var| {
            let empty = match &var.value {
                VarValue::Assoc(_) => VarValue::Assoc(BTreeMap::new()),
                _ => VarValue::Indexed(BTreeMap::new()),
            };
            match &mut var.value {
                VarValue::Indexed(_) | VarValue::Assoc(_) if append => {}
                VarValue::Scalar(old) if append => {
                    var.value = VarValue::Indexed(BTreeMap::from([(0, std::mem::take(old))]));
                }
                slot => *slot = empty,
            }
            for (key, text) in elements {
                match (&mut var.value, key) {
                    (VarValue::Indexed(map), Key::Index(at)) => drop(map.insert(at, text)),
                    (VarValue::Assoc(map), Key::Text(at)) => drop(map.insert(at, text)),
                    _ => return Err(VarError::WrongArrayKind(name.to_string())),
                }
            }
            Ok(())
        })
    }

    pub fn unset(&mut self, name: &Name) -> Result<(), VarError> {
        let target = self.follow(name);
        let name = target.as_ref().unwrap_or(name);
        if self.is_readonly(name) {
            return Err(VarError::Readonly(name.to_string()));
        }
        if let Some(var) = self.computes(name.as_str()) {
            self.dynamic.own.plain |= var.bit();
        }
        self.journal_isolated(name.as_str());
        self.drop_var(name.as_str());
        Ok(())
    }

    pub fn unset_element(&mut self, name: &Name, key: &Key) -> Result<(), VarError> {
        self.modify(name, |var| {
            match (&mut var.value, key) {
                (VarValue::Indexed(map), Key::Index(i)) => {
                    map.remove(i);
                }
                (VarValue::Assoc(map), Key::Text(k)) => {
                    map.remove(k);
                }
                (VarValue::Scalar(_), Key::Index(0)) => var.value = VarValue::Unset,
                _ => {}
            }
            Ok(())
        })
    }

    pub fn restore(&mut self, name: &Name, previous: Option<Variable>) {
        self.put(name.as_str().into(), previous);
        self.touch_env(true);
    }

    pub fn export(&mut self, name: &Name, options: &Options) {
        if let Some(var) = self.computes(name.as_str()) {
            let value = self.peek(var, options);
            self.slot(name.as_str()).value = VarValue::Scalar(value);
        }
        self.set_exported(name, true);
    }

    pub fn set_exported(&mut self, name: &Name, on: bool) {
        self.slot(name.as_str()).exported = on;
        self.touch_env(true);
    }

    pub fn set_readonly(&mut self, name: &Name) {
        self.slot(name.as_str()).readonly = true;
    }

    pub(crate) fn lift_readonly(&mut self, name: &Name) -> bool {
        self.is_readonly(name) && std::mem::take(&mut self.slot(name.as_str()).readonly)
    }

    pub fn is_readonly(&self, name: &Name) -> bool {
        let computed = self.computes(name.as_str());
        computed.is_some_and(Computed::readonly)
            || self.get(name.as_str()).is_some_and(|var| var.readonly)
    }

    pub fn set_integer(&mut self, name: &Name, on: bool) {
        self.slot(name.as_str()).integer = on;
    }

    pub fn getopts_cursor(&self) -> Option<GetoptsCursor> {
        self.get("OPTIND").and_then(|var| var.getopts)
    }

    pub fn set_getopts_cursor(&mut self, cursor: Option<GetoptsCursor>) {
        self.slot("OPTIND").getopts = cursor;
    }

    pub fn set_case(&mut self, name: &Name, case: CaseAttr) {
        self.slot(name.as_str()).case = case;
    }

    pub fn declare_local(&mut self, name: &Name) -> Result<(), VarError> {
        let key = name.as_str();
        let calls = |frame: &Frame| matches!(frame.kind, FrameKind::Function(_));
        let at = self.frames.iter().rposition(calls);
        let at = at.ok_or(VarError::NotInFunction)?;
        if self.frames[at].saved.contains_key(key) {
            return Ok(());
        }
        self.journal_isolated(key);
        let computed = self.computes(key);
        let old = self.table_mut().remove(key);
        let shadows = |frame: &Frame| calls(frame) && frame.saved.contains_key(key);
        if computed.is_some_and(Computed::readonly)
            || old.as_ref().is_some_and(|var| var.readonly)
                && !self.frames[..at].iter().any(shadows)
        {
            self.put(key.into(), old);
            return Err(VarError::Readonly(name.to_string()));
        }
        self.touch_env(old.as_ref().is_some_and(|var| var.exported));
        self.frames[at].saved.insert(key.into(), old);
        Ok(())
    }

    pub fn in_function(&self) -> bool {
        self.frames
            .iter()
            .any(|frame| matches!(frame.kind, FrameKind::Function(_)))
    }

    pub fn push_function(&mut self, name: &str, file: Option<Arc<str>>) {
        let current = match file {
            Some(file) => self.file.replace(file),
            None => self.file.clone(),
        };
        self.enter(FrameKind::Function(name.into()), current);
    }

    pub fn push_source(&mut self, file: &str) {
        let current = self.file.replace(file.into());
        self.enter(FrameKind::Source, current);
    }

    pub fn push_frame(&mut self, kind: FrameKind) {
        self.enter(kind, self.file.clone());
    }

    fn enter(&mut self, kind: FrameKind, file: Option<Arc<str>>) {
        self.funcname = OnceCell::new();
        self.bash_source = OnceCell::new();
        self.bash_lineno = OnceCell::new();
        self.frames.push(Frame {
            kind,
            line: self.dynamic.lineno,
            file,
            saved: FxHashMap::default(),
        });
    }

    pub fn pop_frame(&mut self) {
        let Some(frame) = self.frames.pop() else {
            return;
        };
        self.funcname = OnceCell::new();
        self.bash_source = OnceCell::new();
        self.bash_lineno = OnceCell::new();
        self.dynamic.lineno = frame.line;
        self.file = frame.file;
        for (name, old) in frame.saved {
            let exported = [self.store.table.get(&name), old.as_ref()]
                .into_iter()
                .flatten()
                .any(|v| v.exported);
            self.touch_env(exported);
            self.put(name, old);
        }
    }

    fn exported_scalars(&self) -> impl Iterator<Item = (&str, &str)> {
        self.store.table.iter().filter_map(|(k, v)| match &v.value {
            VarValue::Scalar(s) if v.exported => Some((&**k, s.as_str())),
            _ => None,
        })
    }

    pub fn exported_env(&mut self) -> Option<EnvPairs> {
        match &self.env {
            EnvView::Inherited => None,
            EnvView::Fresh(pairs) => Some(pairs.clone()),
            EnvView::Stale => {
                let pairs: EnvPairs = self
                    .exported_scalars()
                    .map(|(k, v)| (k.into(), v.into()))
                    .chain(self.store.foreign.iter().cloned())
                    .collect::<Vec<_>>()
                    .into();
                self.env = EnvView::Fresh(pairs.clone());
                Some(pairs)
            }
        }
    }

    pub fn environment(&self) -> BTreeMap<String, String> {
        self.exported_scalars()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    pub fn snapshot(&self) -> VarsSnapshot {
        VarsSnapshot {
            vars: self
                .store
                .table
                .iter()
                .filter(|(_, v)| v.value.is_set() || v.exported || v.readonly || v.refers.is_some())
                .map(|(k, v)| (k.to_string(), v.clone()))
                .collect(),
            positional: self.positional.to_vec(),
            script_name: self.script_name.clone(),
            last_background: self.last_background,
            calls: self
                .frames
                .iter()
                .filter(|frame| frame.kind != FrameKind::Isolated)
                .map(|frame| CallSite {
                    function: match &frame.kind {
                        FrameKind::Function(name) => Some(name.to_string()),
                        _ => None,
                    },
                    line: frame.line,
                    file: frame.file.as_deref().map(str::to_string),
                })
                .collect(),
            file: self.file.as_deref().map(str::to_string),
            line: self.dynamic.lineno,
            seconds: self.dynamic.own.seconds(),
            plain: self.dynamic.own.plain,
        }
    }

    pub fn from_snapshot(snapshot: VarsSnapshot) -> Self {
        let mut vars = Self::new();
        *vars.table_mut() = snapshot
            .vars
            .into_iter()
            .filter(|(k, _)| is_name(k))
            .map(|(k, v)| (k.into_boxed_str(), v))
            .collect();
        vars.has_refs = vars.store.table.values().any(|v| v.refers.is_some());
        vars.positional = snapshot.positional.into();
        vars.frames = snapshot
            .calls
            .into_iter()
            .map(|call| Frame {
                kind: match call.function {
                    Some(name) => FrameKind::Function(name.into()),
                    None => FrameKind::Source,
                },
                line: call.line,
                file: call.file.map(Arc::from),
                saved: FxHashMap::default(),
            })
            .collect();
        vars.file = snapshot.file.map(Arc::from);
        vars.dynamic.own.seconds_offset = snapshot.seconds;
        vars.dynamic.own.plain = snapshot.plain;
        vars.first_line = snapshot.line.max(1);
        vars.script_name = snapshot.script_name;
        vars.last_background = snapshot.last_background;
        vars
    }
}

#[cfg(test)]
#[path = "../../tests/unit/state/vars.rs"]
mod tests;
