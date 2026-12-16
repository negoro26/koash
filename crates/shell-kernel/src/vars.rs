use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fmt::{self, Write as _};
use std::sync::Arc;

use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};
use shell_syntax::ast::Name;

pub const DEFAULT_IFS: &str = " \t\n";
const SHELL_NAME: &str = "koa";
const PIPESTATUS: &str = "PIPESTATUS";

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

    pub fn is_array(&self) -> bool {
        matches!(self, Self::Indexed(_) | Self::Assoc(_))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Variable {
    pub value: VarValue,
    pub exported: bool,
    pub readonly: bool,
    pub integer: bool,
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
}

impl fmt::Display for VarError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Readonly(name) => write!(f, "{name}: readonly variable"),
            Self::NotInFunction => f.write_str("can only be used in a function"),
            Self::WrongArrayKind(name) => write!(f, "{name}: not an array of that kind"),
        }
    }
}

impl std::error::Error for VarError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameKind {
    Function,
    Isolated,
}

#[derive(Debug, Clone)]
struct Frame {
    kind: FrameKind,
    saved: FxHashMap<Box<str>, Option<Variable>>,
}

#[derive(Debug, Clone)]
pub enum Exported {
    Inherit,
    Pairs(Arc<[(OsString, OsString)]>),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VarsSnapshot {
    pub vars: BTreeMap<String, Variable>,
    pub positional: Vec<String>,
    pub script_name: String,
}

#[derive(Debug, Clone)]
pub struct Vars {
    table: FxHashMap<Box<str>, Variable>,
    foreign: Vec<(OsString, OsString)>,
    frames: Vec<Frame>,
    positional: Vec<String>,
    script_name: String,
    last_background: Option<i32>,
    pristine: bool,
    cache: Option<Arc<[(OsString, OsString)]>>,
}

impl Default for Vars {
    fn default() -> Self {
        Self::new()
    }
}

impl Vars {
    pub fn new() -> Self {
        Self {
            table: FxHashMap::default(),
            foreign: Vec::new(),
            frames: Vec::new(),
            positional: Vec::new(),
            script_name: SHELL_NAME.to_string(),
            last_background: None,
            pristine: false,
            cache: None,
        }
    }

    pub fn from_process_env() -> Self {
        let mut vars = Self::new();
        for (key, value) in std::env::vars_os() {
            let parsed = key
                .to_str()
                .and_then(Name::parse)
                .zip(value.to_str().map(str::to_string));
            match parsed {
                Some((name, _)) if name.as_str() == "IFS" => {}
                Some((name, value)) => {
                    vars.table.insert(
                        name.as_str().into(),
                        Variable {
                            value: VarValue::Scalar(value),
                            exported: true,
                            ..Variable::default()
                        },
                    );
                }
                None => vars.foreign.push((key, value)),
            }
        }
        vars.pristine = true;
        vars
    }

    pub fn get(&self, name: &str) -> Option<&Variable> {
        self.table.get(name)
    }

    pub fn get_scalar(&self, name: &str) -> Option<&str> {
        self.table.get(name)?.value.first()
    }

    pub fn is_set(&self, name: &str) -> bool {
        self.table.get(name).is_some_and(|v| v.value.is_set())
    }

    pub fn ifs(&self) -> &str {
        self.get_scalar("IFS").unwrap_or(DEFAULT_IFS)
    }

    pub fn script_name(&self) -> &str {
        &self.script_name
    }

    pub fn set_script_name(&mut self, name: impl Into<String>) {
        self.script_name = name.into();
    }

    pub fn positional(&self) -> &[String] {
        &self.positional
    }

    pub fn set_positional(&mut self, params: Vec<String>) {
        self.positional = params;
    }

    pub fn replace_positional(&mut self, params: Vec<String>) -> Vec<String> {
        std::mem::replace(&mut self.positional, params)
    }

    pub fn shift(&mut self, count: usize) -> bool {
        if count > self.positional.len() {
            return false;
        }
        self.positional.drain(..count);
        true
    }

    pub fn last_background(&self) -> Option<i32> {
        self.last_background
    }

    pub fn set_last_background(&mut self, pid: i32) {
        self.last_background = Some(pid);
    }

    pub fn set_pipestatus(&mut self, codes: &[i32]) {
        let slot = self.table.entry(PIPESTATUS.into()).or_default();
        let VarValue::Indexed(map) = &mut slot.value else {
            slot.value = VarValue::Indexed(
                codes
                    .iter()
                    .enumerate()
                    .map(|(i, c)| (i as u64, c.to_string()))
                    .collect(),
            );
            return;
        };
        if map.len() == codes.len() {
            for (text, code) in map.values_mut().zip(codes) {
                text.clear();
                let _ = write!(text, "{code}");
            }
            return;
        }
        map.clear();
        map.extend(
            codes
                .iter()
                .enumerate()
                .map(|(i, c)| (i as u64, c.to_string())),
        );
    }

    pub fn resolve_index(&self, name: &str, index: i64) -> Option<u64> {
        if index >= 0 {
            return Some(index as u64);
        }
        let end = match self.table.get(name).map(|v| &v.value) {
            Some(VarValue::Indexed(m)) => m.keys().next_back().map_or(0, |k| k + 1),
            Some(VarValue::Scalar(_)) => 1,
            _ => 0,
        };
        u64::try_from(i64::try_from(end).ok()?.checked_add(index)?).ok()
    }

    fn journal(&mut self, name: &str) {
        let Some(frame) = self
            .frames
            .iter_mut()
            .rev()
            .find(|f| f.kind == FrameKind::Isolated)
        else {
            return;
        };
        if !frame.saved.contains_key(name) {
            frame
                .saved
                .insert(name.into(), self.table.get(name).cloned());
        }
    }

    fn slot(&mut self, name: &str) -> &mut Variable {
        self.journal(name);
        let exported = self.table.get(name).is_some_and(|v| v.exported);
        self.touch_env(exported);
        self.table.entry(name.into()).or_default()
    }

    fn touch_env(&mut self, exported: bool) {
        if exported {
            self.pristine = false;
            self.cache = None;
        }
    }

    fn writable(&mut self, name: &Name) -> Result<&mut Variable, VarError> {
        if self.table.get(name.as_str()).is_some_and(|v| v.readonly) {
            return Err(VarError::Readonly(name.to_string()));
        }
        Ok(self.slot(name.as_str()))
    }

    pub fn assign(&mut self, name: &Name, value: VarValue) -> Result<(), VarError> {
        let exported_now = {
            let var = self.writable(name)?;
            var.value = value;
            var.exported
        };
        self.touch_env(exported_now);
        Ok(())
    }

    pub fn set_scalar(&mut self, name: &Name, value: String) -> Result<(), VarError> {
        let exported = {
            let var = self.writable(name)?;
            match &mut var.value {
                VarValue::Indexed(map) => {
                    map.insert(0, value);
                }
                VarValue::Assoc(map) => {
                    map.insert("0".to_string(), value);
                }
                other => *other = VarValue::Scalar(value),
            }
            var.exported
        };
        self.touch_env(exported);
        Ok(())
    }

    pub fn append_scalar(&mut self, name: &Name, suffix: &str) -> Result<(), VarError> {
        let exported = {
            let var = self.writable(name)?;
            match &mut var.value {
                VarValue::Indexed(map) => map.entry(0).or_default().push_str(suffix),
                VarValue::Assoc(map) => map.entry("0".to_string()).or_default().push_str(suffix),
                VarValue::Scalar(s) => s.push_str(suffix),
                other => *other = VarValue::Scalar(suffix.to_string()),
            }
            var.exported
        };
        self.touch_env(exported);
        Ok(())
    }

    pub fn set_element(
        &mut self,
        name: &Name,
        key: Key,
        value: String,
        append: bool,
    ) -> Result<(), VarError> {
        let var = self.writable(name)?;
        let wrong = || VarError::WrongArrayKind(name.to_string());
        match (&mut var.value, key) {
            (VarValue::Assoc(map), Key::Text(k)) => put(map.entry(k).or_default(), value, append),
            (VarValue::Assoc(_), Key::Index(_)) | (VarValue::Indexed(_), Key::Text(_)) => {
                return Err(wrong());
            }
            (VarValue::Indexed(map), Key::Index(i)) => {
                put(map.entry(i).or_default(), value, append);
            }
            (slot, Key::Index(i)) => {
                let mut map = BTreeMap::new();
                if let VarValue::Scalar(old) = std::mem::take(slot) {
                    map.insert(0, old);
                }
                put(map.entry(i).or_default(), value, append);
                *slot = VarValue::Indexed(map);
            }
            (_, Key::Text(_)) => return Err(wrong()),
        }
        Ok(())
    }

    pub fn unset(&mut self, name: &Name) -> Result<(), VarError> {
        if self.table.get(name.as_str()).is_some_and(|v| v.readonly) {
            return Err(VarError::Readonly(name.to_string()));
        }
        self.journal(name.as_str());
        if let Some(old) = self.table.remove(name.as_str()) {
            self.touch_env(old.exported);
        }
        Ok(())
    }

    pub fn unset_element(&mut self, name: &Name, key: &Key) -> Result<(), VarError> {
        let var = self.writable(name)?;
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
    }

    pub fn restore(&mut self, name: &Name, previous: Option<Variable>) {
        match previous {
            Some(var) => {
                self.table.insert(name.as_str().into(), var);
            }
            None => {
                self.table.remove(name.as_str());
            }
        }
        self.touch_env(true);
    }

    pub fn set_exported(&mut self, name: &Name, on: bool) {
        self.slot(name.as_str()).exported = on;
        self.touch_env(true);
    }

    pub fn set_readonly(&mut self, name: &Name) {
        self.slot(name.as_str()).readonly = true;
    }

    pub fn set_integer(&mut self, name: &Name, on: bool) {
        self.slot(name.as_str()).integer = on;
    }

    pub fn declare_local(&mut self, name: &Name) -> Result<(), VarError> {
        self.journal(name.as_str());
        let Some(frame) = self
            .frames
            .iter_mut()
            .rev()
            .find(|f| f.kind == FrameKind::Function)
        else {
            return Err(VarError::NotInFunction);
        };
        if !frame.saved.contains_key(name.as_str()) {
            frame
                .saved
                .insert(name.as_str().into(), self.table.get(name.as_str()).cloned());
        }
        if let Some(old) = self.table.remove(name.as_str()) {
            self.touch_env(old.exported);
        }
        Ok(())
    }

    pub fn push_frame(&mut self, kind: FrameKind) {
        self.frames.push(Frame {
            kind,
            saved: FxHashMap::default(),
        });
    }

    pub fn pop_frame(&mut self) {
        let Some(frame) = self.frames.pop() else {
            return;
        };
        for (name, old) in frame.saved {
            let exported_now = self.table.get(&name).is_some_and(|v| v.exported);
            let exported_then = old.as_ref().is_some_and(|v| v.exported);
            match old {
                Some(var) => {
                    self.table.insert(name, var);
                }
                None => {
                    self.table.remove(&name);
                }
            }
            self.touch_env(exported_now || exported_then);
        }
    }

    pub fn exported_env(&mut self) -> Exported {
        if self.pristine {
            return Exported::Inherit;
        }
        let cache = self.cache.get_or_insert_with(|| {
            let mut pairs: Vec<(OsString, OsString)> = self
                .table
                .iter()
                .filter(|(_, v)| v.exported)
                .filter_map(|(k, v)| match &v.value {
                    VarValue::Scalar(s) => Some((OsString::from(&**k), OsString::from(s))),
                    _ => None,
                })
                .collect();
            pairs.extend(self.foreign.iter().cloned());
            pairs.into()
        });
        Exported::Pairs(Arc::clone(cache))
    }

    pub fn environment(&self) -> BTreeMap<String, String> {
        self.table
            .iter()
            .filter(|(_, v)| v.exported)
            .filter_map(|(k, v)| match &v.value {
                VarValue::Scalar(s) => Some((k.to_string(), s.clone())),
                _ => None,
            })
            .collect()
    }

    pub fn snapshot(&self) -> VarsSnapshot {
        VarsSnapshot {
            vars: self
                .table
                .iter()
                .filter(|(_, v)| v.value.is_set() || v.exported || v.readonly)
                .map(|(k, v)| (k.to_string(), v.clone()))
                .collect(),
            positional: self.positional.clone(),
            script_name: self.script_name.clone(),
        }
    }

    pub fn from_snapshot(snapshot: VarsSnapshot) -> Self {
        let mut vars = Self::new();
        vars.table = snapshot
            .vars
            .into_iter()
            .filter(|(k, _)| Name::parse(k).is_some())
            .map(|(k, v)| (k.into_boxed_str(), v))
            .collect();
        vars.positional = snapshot.positional;
        vars.script_name = snapshot.script_name;
        vars
    }
}

fn put(slot: &mut String, value: String, append: bool) {
    if append {
        slot.push_str(&value);
    } else {
        *slot = value;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn name(text: &str) -> Name {
        Name::parse(text).expect("valid name")
    }

    #[test]
    fn isolated_frame_restores_every_touched_variable() {
        let mut vars = Vars::new();
        vars.set_scalar(&name("a"), "1".into()).expect("set");
        vars.push_frame(FrameKind::Isolated);
        vars.set_scalar(&name("a"), "2".into()).expect("set");
        vars.set_scalar(&name("b"), "new".into()).expect("set");
        vars.unset(&name("a")).expect("unset");
        vars.pop_frame();
        assert_eq!(vars.get_scalar("a"), Some("1"));
        assert_eq!(vars.get_scalar("b"), None);
    }

    #[test]
    fn local_shadows_and_restores_the_outer_value() {
        let mut vars = Vars::new();
        vars.set_scalar(&name("x"), "outer".into()).expect("set");
        vars.push_frame(FrameKind::Function);
        vars.declare_local(&name("x")).expect("local");
        assert_eq!(vars.get_scalar("x"), None);
        vars.set_scalar(&name("x"), "inner".into()).expect("set");
        vars.pop_frame();
        assert_eq!(vars.get_scalar("x"), Some("outer"));
    }

    #[test]
    fn readonly_blocks_assignment_and_unset() {
        let mut vars = Vars::new();
        vars.set_scalar(&name("r"), "1".into()).expect("set");
        vars.set_readonly(&name("r"));
        assert_eq!(
            vars.set_scalar(&name("r"), "2".into()),
            Err(VarError::Readonly("r".into()))
        );
        assert_eq!(vars.unset(&name("r")), Err(VarError::Readonly("r".into())));
    }

    #[test]
    fn only_exported_scalars_reach_children() {
        let mut vars = Vars::new();
        vars.set_scalar(&name("hidden"), "1".into()).expect("set");
        vars.set_scalar(&name("shown"), "2".into()).expect("set");
        vars.set_exported(&name("shown"), true);
        let Exported::Pairs(pairs) = vars.exported_env() else {
            panic!("a modified environment is rebuilt");
        };
        assert_eq!(pairs.len(), 1);
        assert_eq!(pairs[0].0, "shown");
    }

    #[test]
    fn pipestatus_is_an_indexed_array() {
        let mut vars = Vars::new();
        vars.set_pipestatus(&[3, 2, 0]);
        let Some(Variable {
            value: VarValue::Indexed(map),
            ..
        }) = vars.get("PIPESTATUS")
        else {
            panic!("PIPESTATUS is an array");
        };
        assert_eq!(map.values().cloned().collect::<Vec<_>>(), ["3", "2", "0"]);
    }

    #[test]
    fn negative_index_counts_from_the_end() {
        let mut vars = Vars::new();
        for i in 0..3 {
            vars.set_element(&name("a"), Key::Index(i), i.to_string(), false)
                .expect("set element");
        }
        assert_eq!(vars.resolve_index("a", -1), Some(2));
        assert_eq!(vars.resolve_index("a", -4), None);
    }
}
