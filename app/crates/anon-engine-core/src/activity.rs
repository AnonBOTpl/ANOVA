//! The activity log: detailed engine events without flooding the UI.
//!
//! Alerts such as peer connects or finished pieces can arrive many times a
//! second. The log therefore merges repeats of the same event inside a
//! short window into one entry with a count, and caps how many entries one
//! task (or the session as a whole) can hold. Session-only, like tracker
//! statuses: a restart starts with an empty log.

use std::collections::VecDeque;

use serde::{Deserialize, Serialize};

use crate::TaskId;

/// Entries kept per task; older ones fall out.
pub const ACTIVITY_CAP_PER_TASK: usize = 500;
/// Entries kept for session-wide events with no task.
pub const ACTIVITY_CAP_GLOBAL: usize = 500;
/// Repeats of the same event merge while they arrive within this window.
pub const ACTIVITY_MERGE_WINDOW_SECS: u64 = 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ActivityCategory {
    Task,
    Tracker,
    Peer,
    Piece,
    Hash,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ActivityLevel {
    Info,
    Warning,
    Error,
}

/// One merged activity entry as the UI shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivityEvent {
    pub id: u64,
    /// `None` for session-wide events (listen socket, port mapping).
    pub task_id: Option<String>,
    pub category: ActivityCategory,
    pub level: ActivityLevel,
    pub message: String,
    /// How many identical events merged into this entry.
    pub count: u32,
    /// Unix seconds of the first occurrence.
    pub first_at: u64,
    /// Unix seconds of the most recent occurrence.
    pub last_at: u64,
}

/// Bounded, merging store of activity entries, newest last.
#[derive(Debug, Default)]
pub struct ActivityLog {
    entries: VecDeque<ActivityEvent>,
    next_id: u64,
}

impl ActivityLog {
    pub fn new() -> ActivityLog {
        ActivityLog::default()
    }

    /// Records one event, merging it into a recent identical entry when
    /// possible. Returns the entry as stored (merged or new).
    pub fn push(
        &mut self,
        task_id: Option<&TaskId>,
        category: ActivityCategory,
        level: ActivityLevel,
        message: impl Into<String>,
        now: u64,
    ) -> ActivityEvent {
        let message = message.into();
        let task_key = task_id.map(ToString::to_string);
        if let Some(entry) = self.entries.iter_mut().rev().find(|entry| {
            entry.task_id == task_key
                && entry.category == category
                && entry.level == level
                && entry.message == message
                && now.saturating_sub(entry.last_at) <= ACTIVITY_MERGE_WINDOW_SECS
        }) {
            entry.count = entry.count.saturating_add(1);
            entry.last_at = now;
            return entry.clone();
        }
        self.next_id += 1;
        let entry = ActivityEvent {
            id: self.next_id,
            task_id: task_key,
            category,
            level,
            message,
            count: 1,
            first_at: now,
            last_at: now,
        };
        self.entries.push_back(entry.clone());
        self.enforce_caps();
        entry
    }

    /// Drops every entry of one task (task removed).
    pub fn remove_task(&mut self, task_id: &TaskId) {
        let key = task_id.to_string();
        self.entries
            .retain(|entry| entry.task_id.as_deref() != Some(&key));
    }

    /// All entries, oldest first.
    pub fn entries(&self) -> Vec<ActivityEvent> {
        self.entries.iter().cloned().collect()
    }

    fn enforce_caps(&mut self) {
        // Count per task key (None = global), drop oldest beyond the cap.
        let mut counts: std::collections::HashMap<Option<String>, usize> =
            std::collections::HashMap::new();
        for entry in &self.entries {
            *counts.entry(entry.task_id.clone()).or_default() += 1;
        }
        let over: Vec<Option<String>> = counts
            .into_iter()
            .filter(|(key, count)| {
                let cap = if key.is_some() {
                    ACTIVITY_CAP_PER_TASK
                } else {
                    ACTIVITY_CAP_GLOBAL
                };
                *count > cap
            })
            .map(|(key, _)| key)
            .collect();
        for key in over {
            let cap = if key.is_some() {
                ACTIVITY_CAP_PER_TASK
            } else {
                ACTIVITY_CAP_GLOBAL
            };
            let mut seen = self
                .entries
                .iter()
                .filter(|entry| entry.task_id == key)
                .count();
            self.entries.retain(|entry| {
                if entry.task_id != key {
                    return true;
                }
                if seen > cap {
                    seen -= 1;
                    false
                } else {
                    true
                }
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn task() -> TaskId {
        TaskId::generate().expect("random task id")
    }

    #[test]
    fn repeats_merge_within_the_window() {
        let mut log = ActivityLog::new();
        let id = task();
        log.push(
            Some(&id),
            ActivityCategory::Piece,
            ActivityLevel::Info,
            "piece",
            100,
        );
        let merged = log.push(
            Some(&id),
            ActivityCategory::Piece,
            ActivityLevel::Info,
            "piece",
            130,
        );
        assert_eq!(merged.count, 2);
        assert_eq!(merged.first_at, 100);
        assert_eq!(merged.last_at, 130);
        assert_eq!(log.entries().len(), 1);
    }

    #[test]
    fn repeats_after_the_window_start_a_new_entry() {
        let mut log = ActivityLog::new();
        let id = task();
        log.push(
            Some(&id),
            ActivityCategory::Peer,
            ActivityLevel::Info,
            "peer",
            100,
        );
        log.push(
            Some(&id),
            ActivityCategory::Peer,
            ActivityLevel::Info,
            "peer",
            100 + ACTIVITY_MERGE_WINDOW_SECS + 1,
        );
        assert_eq!(log.entries().len(), 2);
    }

    #[test]
    fn different_tasks_do_not_merge() {
        let mut log = ActivityLog::new();
        let (a, b) = (task(), task());
        log.push(
            Some(&a),
            ActivityCategory::Hash,
            ActivityLevel::Warning,
            "hash",
            10,
        );
        log.push(
            Some(&b),
            ActivityCategory::Hash,
            ActivityLevel::Warning,
            "hash",
            11,
        );
        log.push(
            None,
            ActivityCategory::Error,
            ActivityLevel::Error,
            "listen",
            12,
        );
        assert_eq!(log.entries().len(), 3);
    }

    #[test]
    fn cap_drops_oldest_entries_per_task() {
        let mut log = ActivityLog::new();
        let id = task();
        for n in 0..(ACTIVITY_CAP_PER_TASK + 5) {
            log.push(
                Some(&id),
                ActivityCategory::Task,
                ActivityLevel::Info,
                format!("event {n}"),
                n as u64,
            );
        }
        let entries = log.entries();
        assert_eq!(entries.len(), ACTIVITY_CAP_PER_TASK);
        assert_eq!(entries[0].message, "event 5");
    }

    #[test]
    fn removing_a_task_drops_its_entries_only() {
        let mut log = ActivityLog::new();
        let (a, b) = (task(), task());
        log.push(
            Some(&a),
            ActivityCategory::Task,
            ActivityLevel::Info,
            "a",
            1,
        );
        log.push(
            Some(&b),
            ActivityCategory::Task,
            ActivityLevel::Info,
            "b",
            2,
        );
        log.push(
            None,
            ActivityCategory::Error,
            ActivityLevel::Error,
            "global",
            3,
        );
        log.remove_task(&a);
        assert_eq!(log.entries().len(), 2);
    }
}
