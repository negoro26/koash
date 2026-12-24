use std::collections::BTreeMap;
use std::ops::Deref;

pub const DEBUG: &str = "DEBUG";
pub const ERR: &str = "ERR";
pub const RETURN: &str = "RETURN";

#[derive(Debug, Clone, Default)]
pub struct Traps {
    actions: BTreeMap<String, String>,
    debug: bool,
    used: bool,
}

impl Traps {
    pub fn insert(&mut self, name: &str, action: String) {
        self.used |= !action.is_empty();
        if name == DEBUG {
            self.debug = !action.is_empty();
        }
        self.actions.insert(name.to_string(), action);
    }

    pub fn remove(&mut self, name: &str) -> Option<String> {
        self.debug &= name != DEBUG;
        self.actions.remove(name)
    }

    pub(crate) fn used(&self) -> bool {
        self.used
    }

    pub(crate) fn traces_commands(&self) -> bool {
        self.debug
    }
}

impl Deref for Traps {
    type Target = BTreeMap<String, String>;

    fn deref(&self) -> &Self::Target {
        &self.actions
    }
}

impl From<BTreeMap<String, String>> for Traps {
    fn from(actions: BTreeMap<String, String>) -> Self {
        let debug = actions.get(DEBUG).is_some_and(|action| !action.is_empty());
        let used = actions.values().any(|action| !action.is_empty());
        Self {
            actions,
            debug,
            used,
        }
    }
}
