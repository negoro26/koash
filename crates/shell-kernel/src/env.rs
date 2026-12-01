use std::collections::BTreeMap;

use rustc_hash::FxHashMap;

#[derive(Debug, Clone)]
pub struct SessionEnv {
    overlay: FxHashMap<String, Option<String>>,
    base: Option<BTreeMap<String, String>>,
    last_background: Option<i32>,
    pipestatus: Option<String>,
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
        }
    }

    pub fn from_map(map: BTreeMap<String, String>) -> Self {
        Self {
            overlay: FxHashMap::default(),
            base: Some(map),
            last_background: None,
            pipestatus: None,
        }
    }

    pub fn set_last_background(&mut self, pid: i32) {
        self.last_background = Some(pid);
    }

    pub fn set_pipestatus(&mut self, codes: String) {
        self.pipestatus = Some(codes);
    }

    pub fn set_pipestatus_single(&mut self, code: i32) {
        use std::fmt::Write;
        let buf = self.pipestatus.get_or_insert_with(String::new);
        buf.clear();
        let _ = write!(buf, "{code}");
    }

    pub fn get(&self, key: &str) -> Option<String> {
        if key == "!" {
            return self.last_background.map(|pid| pid.to_string());
        }
        if key == "PIPESTATUS"
            && let Some(codes) = &self.pipestatus
        {
            return Some(codes.clone());
        }
        if let Some(entry) = self.overlay.get(key) {
            return entry.clone();
        }
        if let Some(ref b) = self.base {
            return b.get(key).cloned();
        }
        std::env::var(key).ok()
    }

    pub fn insert(&mut self, key: String, val: String) {
        self.overlay.insert(key, Some(val));
    }

    pub fn remove(&mut self, key: &str) {
        self.overlay.insert(key.to_string(), None);
    }

    pub fn materialize(&self) -> BTreeMap<String, String> {
        let mut out: BTreeMap<String, String> = match &self.base {
            Some(b) => b.clone(),
            None => std::env::vars().collect(),
        };
        for (k, v) in &self.overlay {
            match v {
                Some(val) => {
                    out.insert(k.clone(), val.clone());
                }
                None => {
                    out.remove(k);
                }
            }
        }
        out
    }
}
