use std::collections::HashMap;
use std::path::{Path, PathBuf};

use anyhow::Result;
use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::types::{ActivityLogEntry, TaskRecord};

const MAX_HISTORY_TASKS: usize = 300;
const MAX_ACTIVITY_LOGS: usize = 1000;
const MAX_APP_NOTES_APPS: usize = 20;
const MAX_NOTES_PER_APP: usize = 8;

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct PersonalMemory {
    pub approved_preferences: HashMap<String, String>,
    pub user_facts: Vec<String>,
    pub app_notes: HashMap<String, Vec<String>>,
}

/// Pure-Rust atomic local persistence store for tasks, activity logs, and personal memory.
/// Designed for zero C-library build friction, full user inspectability, and clean deletion.
#[derive(Debug)]
pub struct LocalStore {
    root: PathBuf,
    tasks: RwLock<Vec<TaskRecord>>,
    logs: RwLock<Vec<ActivityLogEntry>>,
    memory: RwLock<PersonalMemory>,
}

impl LocalStore {
    pub fn open(root: impl AsRef<Path>) -> Result<Self> {
        let root = root.as_ref().to_path_buf();
        std::fs::create_dir_all(&root)?;
        let tasks = read_json_or_default(&root.join("tasks.json"));
        let logs = read_json_or_default(&root.join("activity.json"));
        let memory = read_json_or_default(&root.join("memory.json"));
        Ok(Self {
            root,
            tasks: RwLock::new(tasks),
            logs: RwLock::new(logs),
            memory: RwLock::new(memory),
        })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn upsert_task(&self, task: TaskRecord) -> Result<()> {
        let mut guard = self.tasks.write();
        if let Some(existing) = guard.iter_mut().find(|t| t.id == task.id) {
            *existing = task;
        } else {
            guard.insert(0, task);
            if guard.len() > MAX_HISTORY_TASKS {
                guard.truncate(MAX_HISTORY_TASKS);
            }
        }
        write_json_atomic(&self.root.join("tasks.json"), &*guard)
    }

    pub fn get_task(&self, id: Uuid) -> Option<TaskRecord> {
        self.tasks.read().iter().find(|t| t.id == id).cloned()
    }

    pub fn list_tasks(&self) -> Vec<TaskRecord> {
        self.tasks.read().clone()
    }

    pub fn append_log(&self, entry: ActivityLogEntry) -> Result<()> {
        let mut guard = self.logs.write();
        guard.insert(0, entry);
        if guard.len() > MAX_ACTIVITY_LOGS {
            guard.truncate(MAX_ACTIVITY_LOGS);
        }
        write_json_atomic(&self.root.join("activity.json"), &*guard)
    }

    pub fn list_logs(&self) -> Vec<ActivityLogEntry> {
        self.logs.read().clone()
    }

    pub fn get_memory(&self) -> PersonalMemory {
        self.memory.read().clone()
    }

    pub fn set_preference(&self, key: impl Into<String>, val: impl Into<String>) -> Result<()> {
        let mut guard = self.memory.write();
        guard.approved_preferences.insert(key.into(), val.into());
        write_json_atomic(&self.root.join("memory.json"), &*guard)
    }

    pub fn add_user_fact(&self, fact: impl Into<String>) -> Result<()> {
        let fact = fact.into();
        let trimmed = fact.trim().to_string();
        if trimmed.is_empty() {
            return Ok(());
        }
        let mut guard = self.memory.write();
        if !guard.user_facts.contains(&trimmed) {
            guard.user_facts.push(trimmed);
            if guard.user_facts.len() > 100 {
                guard.user_facts.remove(0);
            }
        }
        write_json_atomic(&self.root.join("memory.json"), &*guard)
    }

    pub fn add_app_note(&self, app: &str, note: &str) -> Result<()> {
        let app_key = app.trim().to_ascii_lowercase();
        let clean_note: String = note
            .chars()
            .filter(|c| !c.is_control())
            .take(200)
            .collect();
        if app_key.is_empty() || clean_note.is_empty() {
            return Ok(());
        }
        let mut guard = self.memory.write();
        if !guard.app_notes.contains_key(&app_key) && guard.app_notes.len() >= MAX_APP_NOTES_APPS {
            return Ok(());
        }
        let notes = guard.app_notes.entry(app_key).or_default();
        if !notes.contains(&clean_note) {
            notes.push(clean_note);
            if notes.len() > MAX_NOTES_PER_APP {
                notes.remove(0);
            }
        }
        write_json_atomic(&self.root.join("memory.json"), &*guard)
    }

    pub fn clear_memory(&self) -> Result<()> {
        let mut guard = self.memory.write();
        *guard = PersonalMemory::default();
        write_json_atomic(&self.root.join("memory.json"), &*guard)
    }

    pub fn clear_history(&self) -> Result<()> {
        let mut guard = self.tasks.write();
        guard.clear();
        write_json_atomic(&self.root.join("tasks.json"), &*guard)
    }
}

fn read_json_or_default<T: for<'de> Deserialize<'de> + Default>(path: &Path) -> T {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn write_json_atomic<T: Serialize>(path: &Path, data: &T) -> Result<()> {
    let serialized = serde_json::to_string_pretty(data)?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serialized)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}
