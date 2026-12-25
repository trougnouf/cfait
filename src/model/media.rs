// SPDX-License-Identifier: GPL-3.0-or-later
// File: ./src/model/media.rs
//! Inline media payloads (`data:` URIs stripped from descriptions).
//!
//! Payloads are retained so `to_ics` can re-inject them for any
//! `cfait-media://UUID` placeholder that survives editing - editing text
//! around a placeholder preserves the image, deleting it drops it. To bound
//! memory, payloads larger than [`MEDIA_INLINE_CAP`] are spilled to disk when
//! a task enters the store; payloads beyond the configured ceiling are not
//! retained at all and quarantine the item ([`Task::media_quarantined`]), so
//! no write path can overwrite the server copy with a stripped description.
//!
//! Local (`local://`) items never quarantine: their only copy is the local
//! store, so oversized payloads are always spilled rather than dropped.

use std::collections::HashMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::model::item::Task;

/// Payloads at or below this size (bytes of the `data:` URI string) are kept
/// in memory. Larger ones are spilled to disk at store ingest. The TUI uses
/// the same bound for what it will decode, so spilled payloads render as
/// placeholders there while still round-tripping losslessly.
pub const MEDIA_INLINE_CAP: usize = 32 * 1024 * 1024;

/// A retained `data:` URI payload.
///
/// Serde is untagged so existing `local.json` files (plain strings) keep
/// deserializing as [`MediaPayload::Inline`]; spilled entries serialize as an
/// object and stay distinguishable.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum MediaPayload {
    /// Held in memory (the common case).
    Inline(String),
    /// Spilled to disk at ingest; only the path is held in memory.
    Spilled { path: PathBuf },
}

impl MediaPayload {
    /// The payload string, reading spill files from disk.
    ///
    /// A missing or unreadable spill file is an error, never an empty string:
    /// callers must abort the save rather than serialize a stripped
    /// description over the server copy.
    pub fn payload_string(&self) -> std::io::Result<String> {
        match self {
            MediaPayload::Inline(s) => Ok(s.clone()),
            MediaPayload::Spilled { path } => std::fs::read_to_string(path),
        }
    }

    /// Size in bytes of the payload string (spill files are measured on disk).
    pub fn len_bytes(&self) -> usize {
        match self {
            MediaPayload::Inline(s) => s.len(),
            MediaPayload::Spilled { path } => std::fs::metadata(path)
                .map(|m| m.len() as usize)
                .unwrap_or(0),
        }
    }
}

/// Retention policy applied when a task enters the store or is persisted.
pub struct MediaPolicy {
    /// Payloads above this size are spilled to disk instead of held in memory.
    pub inline_cap: usize,
    /// Payloads above this size are not retained and quarantine the item.
    pub ceiling_bytes: u64,
    /// Directory for spilled payloads.
    pub spill_dir: PathBuf,
}

impl MediaPolicy {
    /// Build the policy from the device config and context paths.
    pub fn from_ctx(ctx: &dyn crate::context::AppContext) -> Self {
        let spill_dir = ctx
            .get_cache_dir()
            .map(|dir| dir.join("media-spill"))
            .unwrap_or_else(|_| std::env::temp_dir().join("cfait-media-spill"));
        Self {
            inline_cap: MEDIA_INLINE_CAP,
            ceiling_bytes: crate::config::Config::media_ceiling(ctx),
            spill_dir,
        }
    }
}

/// Apply the retention policy to a task's media map.
///
/// - At or below `inline_cap`: left in memory.
/// - Above `inline_cap`, at or below `ceiling_bytes`: spilled to disk.
/// - Above `ceiling_bytes` (remote items only): payload dropped and the item
///   quarantined, so every write path refuses to overwrite the server copy.
///   The flag is only ever set here, never cleared: once a payload has been
///   dropped the map can no longer prove the item is safe to write, and a
///   fresh parse from the server recomputes it.
/// - Local (`local://`) items never quarantine: their only copy is the local
///   store, so oversized payloads are spilled instead of dropped.
pub fn apply_media_policy(task: &mut Task, policy: &MediaPolicy) {
    if task.inline_media.is_empty() {
        return;
    }
    let is_local = task.calendar_href.starts_with("local://");
    let keys: Vec<String> = task.inline_media.keys().cloned().collect();
    for key in keys {
        let Some(payload) = task.inline_media.get(&key) else {
            continue;
        };
        let size = payload.len_bytes();
        if size <= policy.inline_cap {
            continue;
        }
        if !is_local && size as u64 > policy.ceiling_bytes {
            task.inline_media.remove(&key);
            task.media_quarantined = true;
            log::warn!(
                "task {} has an attachment over the size limit; item is read-only",
                task.uid
            );
            continue;
        }
        // Spill to disk. If the write fails, keep the payload inline: bounded
        // memory is preferable to losing the bytes.
        if let Some(MediaPayload::Inline(s)) = task.inline_media.get(&key) {
            let path = policy.spill_dir.join(format!("{key}.txt"));
            if std::fs::create_dir_all(&policy.spill_dir).is_ok()
                && std::fs::write(&path, s).is_ok()
            {
                task.inline_media
                    .insert(key.clone(), MediaPayload::Spilled { path });
            }
        }
    }
}

/// Delete spill files for entries present in `old` but absent from `new`.
/// Used when a document save prunes unreferenced placeholders: the map entry
/// goes away, and the spilled bytes must go with it.
pub fn delete_dropped_spills(
    old: &HashMap<String, MediaPayload>,
    new: &HashMap<String, MediaPayload>,
) {
    for (key, payload) in old {
        if new.contains_key(key) {
            continue;
        }
        if let MediaPayload::Spilled { path } = payload {
            let _ = std::fs::remove_file(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn policy(dir: &std::path::Path, ceiling: u64) -> MediaPolicy {
        MediaPolicy {
            inline_cap: 64,
            ceiling_bytes: ceiling,
            spill_dir: dir.to_path_buf(),
        }
    }

    fn task_with_payload(href: &str, payload: &str) -> Task {
        let mut task = Task::new("Buy soil for the tomatoes", &Default::default(), None);
        task.calendar_href = href.to_string();
        task.inline_media
            .insert("abc".to_string(), MediaPayload::Inline(payload.to_string()));
        task
    }

    #[test]
    fn old_local_json_strings_still_deserialize_as_inline() {
        // Backward compatibility: existing local.json files store plain strings.
        let json = r#"{"abc":"data:image/png;base64,AAAA"}"#;
        let map: HashMap<String, MediaPayload> = serde_json::from_str(json).unwrap();
        assert_eq!(
            map.get("abc"),
            Some(&MediaPayload::Inline(
                "data:image/png;base64,AAAA".to_string()
            ))
        );
    }

    #[test]
    fn spilled_payload_round_trips_through_serde() {
        let map: HashMap<String, MediaPayload> = HashMap::from([(
            "abc".to_string(),
            MediaPayload::Spilled {
                path: PathBuf::from("/tmp/x.txt"),
            },
        )]);
        let json = serde_json::to_string(&map).unwrap();
        let back: HashMap<String, MediaPayload> = serde_json::from_str(&json).unwrap();
        assert_eq!(map, back);
    }

    #[test]
    fn small_payloads_stay_inline() {
        let dir = std::env::temp_dir().join(format!(
            "cfait-media-test-{}-{}",
            std::process::id(),
            line!()
        ));
        let mut task = task_with_payload("cal", "data:image/png;base64,AAAA");
        apply_media_policy(&mut task, &policy(&dir, 1_000_000));
        assert!(matches!(
            task.inline_media.get("abc"),
            Some(MediaPayload::Inline(_))
        ));
        assert!(!task.media_quarantined);
    }

    #[test]
    fn mid_payloads_spill_to_disk_and_read_back() {
        let dir = std::env::temp_dir().join(format!(
            "cfait-media-test-{}-{}",
            std::process::id(),
            line!()
        ));
        let big = format!("data:image/png;base64,{}", "A".repeat(100));
        let mut task = task_with_payload("cal", &big);
        apply_media_policy(&mut task, &policy(&dir, 1_000_000));
        let Some(MediaPayload::Spilled { path: _ }) = task.inline_media.get("abc") else {
            panic!("expected a spilled payload");
        };
        assert_eq!(
            task.inline_media["abc"].payload_string().unwrap(),
            big,
            "spilled payload must read back identically"
        );
        assert!(!task.media_quarantined);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn over_ceiling_remote_items_quarantine_and_drop() {
        let dir = std::env::temp_dir().join(format!(
            "cfait-media-test-{}-{}",
            std::process::id(),
            line!()
        ));
        let big = format!("data:image/png;base64,{}", "A".repeat(100));
        let mut task = task_with_payload("https://cal", &big);
        apply_media_policy(&mut task, &policy(&dir, 50));
        assert!(task.media_quarantined);
        assert!(task.inline_media.is_empty(), "payload must not be retained");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn local_items_never_quarantine() {
        let dir = std::env::temp_dir().join(format!(
            "cfait-media-test-{}-{}",
            std::process::id(),
            line!()
        ));
        let big = format!("data:image/png;base64,{}", "A".repeat(100));
        let mut task = task_with_payload("local://garden", &big);
        apply_media_policy(&mut task, &policy(&dir, 50));
        assert!(!task.media_quarantined, "local items keep their only copy");
        assert!(matches!(
            task.inline_media.get("abc"),
            Some(MediaPayload::Spilled { .. })
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn to_ics_aborts_when_a_spill_file_is_missing() {
        let mut task = Task::new("Water the ferns", &Default::default(), None);
        task.description = "see ![a](cfait-media://abc)".to_string();
        task.inline_media.insert(
            "abc".to_string(),
            MediaPayload::Spilled {
                path: PathBuf::from("/nonexistent/cfait-spill.txt"),
            },
        );
        assert!(
            crate::model::IcsAdapter::to_ics(&task).is_err(),
            "save must abort rather than serialize a stripped description"
        );
    }

    #[test]
    fn to_ics_reinjects_spilled_payloads_from_disk() {
        let dir = std::env::temp_dir().join(format!(
            "cfait-media-test-{}-{}",
            std::process::id(),
            line!()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("abc.txt");
        let payload = "data:image/png;base64,QUJD";
        std::fs::write(&path, payload).unwrap();
        let mut task = Task::new("Water the ferns", &Default::default(), None);
        task.description = "see ![a](cfait-media://abc)".to_string();
        task.inline_media.insert(
            "abc".to_string(),
            MediaPayload::Spilled { path: path.clone() },
        );
        let ics = crate::model::IcsAdapter::to_ics(&task).unwrap();
        // Round-trip through the parser: the payload must survive ICS
        // escaping/folding and come back identical.
        let parsed = crate::model::IcsAdapter::from_ics(
            &ics,
            "etag".to_string(),
            "href".to_string(),
            "cal".to_string(),
        )
        .unwrap();
        // Re-parsing mints a fresh placeholder UUID, so compare by value.
        assert_eq!(parsed.inline_media.len(), 1);
        assert_eq!(
            parsed
                .inline_media
                .values()
                .next()
                .unwrap()
                .payload_string()
                .unwrap(),
            payload,
            "spilled payload must round-trip losslessly"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_spill_file_is_an_error_not_an_empty_string() {
        let payload = MediaPayload::Spilled {
            path: PathBuf::from("/nonexistent/cfait-spill.txt"),
        };
        assert!(payload.payload_string().is_err());
    }

    #[test]
    fn delete_dropped_spills_removes_only_unreferenced_files() {
        let dir = std::env::temp_dir().join(format!(
            "cfait-media-test-{}-{}",
            std::process::id(),
            line!()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let kept = dir.join("kept.txt");
        let dropped = dir.join("dropped.txt");
        std::fs::write(&kept, "k").unwrap();
        std::fs::write(&dropped, "d").unwrap();
        let old = HashMap::from([
            (
                "a".to_string(),
                MediaPayload::Spilled { path: kept.clone() },
            ),
            (
                "b".to_string(),
                MediaPayload::Spilled {
                    path: dropped.clone(),
                },
            ),
        ]);
        let new = HashMap::from([(
            "a".to_string(),
            MediaPayload::Spilled { path: kept.clone() },
        )]);
        delete_dropped_spills(&old, &new);
        assert!(kept.exists());
        assert!(!dropped.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
