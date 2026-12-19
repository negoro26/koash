use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::sys::fs_util::{open_private_append, open_private_read};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub command: String,
    pub cwd: String,
    pub exit_code: i32,
    pub timestamp: u64,
}

pub struct History {
    path: PathBuf,
    entries: Vec<HistoryEntry>,
}

impl History {
    pub fn load_default() -> Self {
        let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".to_string());
        Self::at(PathBuf::from(home).join(".koa_history"))
    }

    pub fn at(path: PathBuf) -> Self {
        let entries = open_private_read(&path)
            .map(|file| {
                BufReader::new(file)
                    .lines()
                    .map_while(Result::ok)
                    .filter_map(|line| serde_json::from_str(&line).ok())
                    .collect()
            })
            .unwrap_or_default();
        Self { path, entries }
    }

    pub fn append(&mut self, command: &str, cwd: &str, exit_code: i32) {
        let trimmed = command.trim();
        if trimmed.is_empty() {
            return;
        }
        let entry = HistoryEntry {
            command: trimmed.to_string(),
            cwd: cwd.to_string(),
            exit_code,
            timestamp: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_secs()),
        };
        let file = open_private_append(&self.path);
        if let (Ok(mut file), Ok(json)) = (file, serde_json::to_string(&entry)) {
            let _ = writeln!(file, "{json}");
        }
        self.entries.push(entry);
    }

    pub fn entries(&self) -> &[HistoryEntry] {
        &self.entries
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn get(&self, idx: usize) -> Option<&HistoryEntry> {
        self.entries.get(idx)
    }

    pub fn search_back(&self, query: &str, end: usize, skip: Option<&str>) -> Option<usize> {
        let end = end.min(self.entries.len());
        self.entries[..end]
            .iter()
            .rposition(|e| skip != Some(e.command.as_str()) && e.command.contains(query))
    }

    pub fn suggest_prefix(&self, prefix: &str) -> Option<&str> {
        if prefix.is_empty() {
            return None;
        }
        self.entries.iter().rev().find_map(|e| {
            e.command
                .strip_prefix(prefix)
                .filter(|rest| !rest.is_empty())
        })
    }
}
