use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::core::settings::dock_home_dir;

const MAX_TAG_CHARS: usize = 24;
const MAX_TAGS_PER_SESSION: usize = 12;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SessionMetaEntry {
    pub pinned: bool,
    pub pinned_at: i64,
    pub tags: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SessionMetaStore {
    pub sessions: HashMap<String, SessionMetaEntry>,
    pub tag_catalog: Vec<String>,
}

pub fn session_meta_path() -> PathBuf {
    dock_home_dir().join("session_meta.json")
}

pub fn load_session_meta() -> SessionMetaStore {
    let path = session_meta_path();
    let Ok(raw) = fs::read_to_string(&path) else {
        return SessionMetaStore::default();
    };
    let mut store = serde_json::from_str::<SessionMetaStore>(&raw).unwrap_or_default();
    store.sanitize();
    store
}

pub fn save_session_meta(store: &SessionMetaStore) -> Result<(), String> {
    let path = session_meta_path();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("create session meta dir failed: {e}"))?;
    }
    let tmp = path.with_extension("json.tmp");
    let body =
        serde_json::to_string_pretty(store).map_err(|e| format!("serialize session meta: {e}"))?;
    fs::write(&tmp, body).map_err(|e| format!("write temp session meta: {e}"))?;
    fs::rename(&tmp, &path).map_err(|e| format!("rename temp session meta: {e}"))?;
    Ok(())
}

pub fn normalize_single_tag(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_start_matches('#').trim();
    if trimmed.is_empty() {
        return None;
    }
    let clipped: String = trimmed.chars().take(MAX_TAG_CHARS).collect();
    let clipped = clipped.trim().to_string();
    if clipped.is_empty() {
        None
    } else {
        Some(clipped)
    }
}

pub fn normalize_tags(raw: Vec<String>) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for item in raw {
        if let Some(clean) = normalize_single_tag(&item) {
            let key = clean.to_lowercase();
            if seen.insert(key) {
                out.push(clean);
                if out.len() >= MAX_TAGS_PER_SESSION {
                    break;
                }
            }
        }
    }
    out
}

impl SessionMetaStore {
    pub fn sanitize(&mut self) {
        self.sessions.retain(|_, entry| {
            entry.tags = normalize_tags(std::mem::take(&mut entry.tags));
            entry.pinned || !entry.tags.is_empty()
        });
        let mut catalog_seen: HashSet<String> = HashSet::new();
        let mut clean_catalog = Vec::new();
        for t in std::mem::take(&mut self.tag_catalog) {
            if let Some(clean) = normalize_single_tag(&t) {
                if catalog_seen.insert(clean.to_lowercase()) {
                    clean_catalog.push(clean);
                }
            }
        }
        for entry in self.sessions.values() {
            for t in &entry.tags {
                if catalog_seen.insert(t.to_lowercase()) {
                    clean_catalog.push(t.clone());
                }
            }
        }
        self.tag_catalog = clean_catalog;
    }

    pub fn get(&self, uid: &str) -> Option<&SessionMetaEntry> {
        self.sessions.get(uid)
    }

    pub fn toggle_pin(&mut self, uid: &str, now_ms: i64) -> bool {
        let next_pinned = {
            let entry = self.sessions.entry(uid.to_string()).or_default();
            entry.pinned = !entry.pinned;
            entry.pinned_at = if entry.pinned { now_ms } else { 0 };
            entry.pinned
        };
        self.prune_if_empty(uid);
        next_pinned
    }

    pub fn set_tags(&mut self, uid: &str, tags: Vec<String>) -> Vec<String> {
        let normalized = normalize_tags(tags);
        for t in &normalized {
            if !self
                .tag_catalog
                .iter()
                .any(|existing| existing.eq_ignore_ascii_case(t) || existing.to_lowercase() == t.to_lowercase())
            {
                self.tag_catalog.push(t.clone());
            }
        }
        {
            let entry = self.sessions.entry(uid.to_string()).or_default();
            entry.tags = normalized.clone();
        }
        self.prune_if_empty(uid);
        normalized
    }

    pub fn delete_tag(&mut self, tag: &str) {
        let Some(clean) = normalize_single_tag(tag) else {
            return;
        };
        let target_key = clean.to_lowercase();
        self.tag_catalog
            .retain(|t| t.to_lowercase() != target_key);
        self.sessions.retain(|_, entry| {
            entry.tags.retain(|t| t.to_lowercase() != target_key);
            entry.pinned || !entry.tags.is_empty()
        });
    }

    pub fn all_tags(&self) -> Vec<String> {
        let mut out = self.tag_catalog.clone();
        let mut seen: HashSet<String> = out.iter().map(|t| t.to_lowercase()).collect();
        for entry in self.sessions.values() {
            for t in &entry.tags {
                if seen.insert(t.to_lowercase()) {
                    out.push(t.clone());
                }
            }
        }
        out
    }

    /// Returns all session IDs that have either a pin or at least one tag,
    /// so neither pinned nor tagged sessions drop off the recent-40 window.
    pub fn retained_ids_for(&self, prefix: &str) -> HashSet<String> {
        self.sessions
            .iter()
            .filter_map(|(uid, entry)| {
                if entry.pinned || !entry.tags.is_empty() {
                    uid.strip_prefix(prefix).map(|s| s.to_string())
                } else {
                    None
                }
            })
            .collect()
    }

    fn prune_if_empty(&mut self, uid: &str) {
        if let Some(entry) = self.sessions.get(uid) {
            if !entry.pinned && entry.tags.is_empty() {
                self.sessions.remove(uid);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_and_deduplicates_tags() {
        let tags = normalize_tags(vec![
            " #核心项目 ".to_string(),
            "核心项目".to_string(),
            "  DevOps  ".to_string(),
            "devops".to_string(),
            "###".to_string(),
            "".to_string(),
        ]);
        assert_eq!(tags, vec!["核心项目".to_string(), "DevOps".to_string()]);
    }

    #[test]
    fn toggles_pin_sets_tags_and_prunes_empty_entries() {
        let mut store = SessionMetaStore::default();
        assert!(store.toggle_pin("antigravity:abc", 1000));
        assert!(store.retained_ids_for("antigravity:").contains("abc"));

        let saved = store.set_tags("antigravity:abc", vec!["#监控".into(), "重点".into()]);
        assert_eq!(saved, vec!["监控".to_string(), "重点".to_string()]);
        assert_eq!(store.all_tags(), vec!["监控".to_string(), "重点".to_string()]);

        // Unpin while tags remain -> entry stays
        assert!(!store.toggle_pin("antigravity:abc", 2000));
        assert!(store.get("antigravity:abc").is_some());

        // Clear tags -> entry pruned cleanly
        store.set_tags("antigravity:abc", vec![]);
        assert!(store.get("antigravity:abc").is_none());

        // Delete global tag removes from catalog and sessions
        store.set_tags("dsh:xyz", vec!["监控".into()]);
        store.delete_tag("监控");
        assert!(store.get("dsh:xyz").is_none());
        assert_eq!(store.all_tags(), vec!["重点".to_string()]);
    }
}
