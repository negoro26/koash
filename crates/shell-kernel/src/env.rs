use std::borrow::Cow;
use std::collections::BTreeMap;

use rustc_hash::FxHashMap;

#[derive(Debug, Clone)]
enum EnvVal {
    Str(String),
    Int(i64),
}

#[derive(Debug, Clone)]
pub struct SessionEnv {
    overlay: FxHashMap<String, Option<EnvVal>>,
    base: Option<BTreeMap<String, String>>,
    last_background: Option<i32>,
    pipestatus: Option<String>,
    pipestatus_single: Option<i32>,
}

impl Default for SessionEnv {
    fn default() -> Self {
        Self::new()
    }
}

impl SessionEnv {
    pub fn new() -> Self {
        Self {
            overlay: FxHashMap::default(),
            base: None,
            last_background: None,
            pipestatus: None,
            pipestatus_single: None,
        }
    }

    pub fn from_map(map: BTreeMap<String, String>) -> Self {
        Self {
            overlay: FxHashMap::default(),
            base: Some(map),
            last_background: None,
            pipestatus: None,
            pipestatus_single: None,
        }
    }

    pub fn set_last_background(&mut self, pid: i32) {
        self.last_background = Some(pid);
    }

    pub fn set_pipestatus(&mut self, codes: String) {
        self.pipestatus_single = None;
        self.pipestatus = Some(codes);
    }

    pub fn set_pipestatus_single(&mut self, code: i32) {
        self.pipestatus_single = Some(code);
    }

    pub fn get_ref(&self, key: &str) -> Option<Cow<'_, str>> {
        if key == "!" {
            return self.last_background.map(|pid| Cow::Owned(pid.to_string()));
        }
        if key == "PIPESTATUS" {
            if let Some(code) = self.pipestatus_single {
                return Some(Cow::Owned(code.to_string()));
            }
            if let Some(codes) = &self.pipestatus {
                return Some(Cow::Borrowed(codes.as_str()));
            }
        }
        if let Some(entry) = self.overlay.get(key) {
            return match entry {
                Some(EnvVal::Str(s)) => Some(Cow::Borrowed(s.as_str())),
                Some(EnvVal::Int(n)) => Some(Cow::Owned(n.to_string())),
                None => None,
            };
        }
        if let Some(ref b) = self.base {
            return b.get(key).map(|s| Cow::Borrowed(s.as_str()));
        }
        std::env::var(key).ok().map(Cow::Owned)
    }

    pub fn get(&self, key: &str) -> Option<String> {
        self.get_ref(key).map(Cow::into_owned)
    }

    pub fn get_i64_fast(&self, key: &str) -> Option<Option<i64>> {
        if let Some(entry) = self.overlay.get(key) {
            return match entry {
                Some(EnvVal::Int(n)) => Some(Some(*n)),
                Some(EnvVal::Str(s)) => {
                    let t = s.trim();
                    if t.is_empty() {
                        Some(Some(0))
                    } else if t.len() > 1 && t.starts_with('0') {
                        None
                    } else {
                        t.parse::<i64>().ok().map(Some)
                    }
                }
                None => Some(None),
            };
        }
        if let Some(ref b) = self.base {
            return match b.get(key) {
                None => Some(None),
                Some(s) => {
                    let t = s.trim();
                    if t.is_empty() {
                        Some(Some(0))
                    } else if t.len() > 1 && t.starts_with('0') {
                        None
                    } else {
                        t.parse::<i64>().ok().map(Some)
                    }
                }
            };
        }
        match std::env::var(key) {
            Err(_) => Some(None),
            Ok(s) => {
                let t = s.trim();
                if t.is_empty() {
                    Some(Some(0))
                } else if t.len() > 1 && t.starts_with('0') {
                    None
                } else {
                    t.parse::<i64>().ok().map(Some)
                }
            }
        }
    }

    pub fn set_i64(&mut self, key: &str, val: i64) {
        if let Some(slot) = self.overlay.get_mut(key) {
            *slot = Some(EnvVal::Int(val));
            return;
        }
        self.overlay.insert(key.to_string(), Some(EnvVal::Int(val)));
    }

    pub fn insert_str(&mut self, key: &str, val: &str) {
        if let Some(slot) = self.overlay.get_mut(key) {
            match slot {
                Some(EnvVal::Str(buf)) => {
                    buf.clear();
                    buf.push_str(val);
                }
                _ => {
                    *slot = Some(EnvVal::Str(val.to_string()));
                }
            }
            return;
        }
        self.overlay
            .insert(key.to_string(), Some(EnvVal::Str(val.to_string())));
    }

    pub fn insert(&mut self, key: String, val: String) {
        self.overlay.insert(key, Some(EnvVal::Str(val)));
    }

    pub fn remove(&mut self, key: &str) {
        if let Some(slot) = self.overlay.get_mut(key) {
            *slot = None;
            return;
        }
        self.overlay.insert(key.to_string(), None);
    }

    pub fn materialize(&self) -> BTreeMap<String, String> {
        let mut out: BTreeMap<String, String> = match &self.base {
            Some(b) => b.clone(),
            None => std::env::vars().collect(),
        };
        for (k, v) in &self.overlay {
            match v {
                Some(EnvVal::Str(val)) => {
                    out.insert(k.clone(), val.clone());
                }
                Some(EnvVal::Int(n)) => {
                    out.insert(k.clone(), n.to_string());
                }
                None => {
                    out.remove(k);
                }
            }
        }
        out
    }
}
