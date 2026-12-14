//! The call log: one JSON line per call to a vendor, plus one per request the gateway
//! refused itself. It answers "what happened?" after the fact (`gw logs`, `gw why`).
//!
//! Files: `<log dir>/calls-YYYY-MM-DD.jsonl`, one per UTC day, owner-readable only.
//! Never written: a key (only its last 4 characters and its id), a query string (it can
//! hold a key), or any request or response body.
//! Old files are not deleted automatically; remove them whenever you like.

use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::constants::{
    APP_DIR_NAME, ENV_HOME, ENV_LOG_DIR, ENV_XDG_STATE_HOME, LOG_FILE_EXTENSION, LOG_FILE_PREFIX,
    LOG_SUBDIR, MIN_ID_PREFIX_LENGTH, PRIVATE_DIR_MODE, PRIVATE_FILE_MODE, STATE_HOME_FALLBACK,
};
use crate::service::FailureReason;

/// How one attempt ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CallOutcome {
    /// The vendor answered below 400.
    Ok,
    /// The vendor answered 400 or above.
    VendorError,
    /// The vendor did not answer in time.
    Timeout,
    /// The vendor could not be reached.
    Unreachable,
    /// The gateway refused: no key free in time. No vendor call was made.
    NoKey,
}

/// One line of the log.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CallRecord {
    pub time: DateTime<Utc>,
    pub service: String,
    pub method: String,
    /// The vendor path, without the query string.
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resource: Option<String>,
    /// Last 4 characters of the key used (none for `no_key`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_id: Option<String>,
    /// 1 for the first key tried in a request, 2 for the next, ...
    pub attempt: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<u16>,
    pub outcome: CallOutcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<FailureReason>,
    /// How long the key (or its model) was rested because of this call.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rested_seconds: Option<u64>,
    /// Until the vendor's answer started (for streams: the first byte).
    pub latency_ms: u64,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub usage: BTreeMap<String, f64>,
}

/// Which records to read back. Empty filter: everything.
#[derive(Debug, Clone, Copy, Default)]
pub struct Filter<'a> {
    pub service: Option<&'a str>,
    /// A key id (or the start of one), or the key's last 4 characters.
    pub key: Option<&'a str>,
}

impl Filter<'_> {
    fn matches(&self, record: &CallRecord) -> bool {
        let service_ok = self.service.is_none_or(|s| record.service == s);
        let key_ok = self.key.is_none_or(|k| {
            let k = k.trim_start_matches('…');
            record.key.as_deref() == Some(k)
                || (k.len() >= MIN_ID_PREFIX_LENGTH
                    && record.key_id.as_deref().is_some_and(|id| id.starts_with(k)))
        });
        service_ok && key_ok
    }
}

pub struct CallLog {
    dir: PathBuf,
    /// Keeps lines from different requests from interleaving.
    write_lock: Mutex<()>,
}

impl CallLog {
    pub fn new(dir: impl Into<PathBuf>) -> CallLog {
        CallLog {
            dir: dir.into(),
            write_lock: Mutex::new(()),
        }
    }

    /// Pick the folder from environment-style variables (see `constants.rs`).
    /// `None` when not even `HOME` is set.
    pub fn resolve(lookup: impl Fn(&str) -> Option<String>) -> Option<CallLog> {
        let set = |name: &str| lookup(name).filter(|v| !v.is_empty());
        let dir = if let Some(dir) = set(ENV_LOG_DIR) {
            PathBuf::from(dir)
        } else if let Some(state) = set(ENV_XDG_STATE_HOME) {
            Path::new(&state).join(APP_DIR_NAME).join(LOG_SUBDIR)
        } else {
            Path::new(&set(ENV_HOME)?)
                .join(STATE_HOME_FALLBACK)
                .join(APP_DIR_NAME)
                .join(LOG_SUBDIR)
        };
        Some(CallLog::new(dir))
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Add one line to the file for the record's day. Blocking (a small file write):
    /// async callers should run it with `tokio::task::spawn_blocking`.
    pub fn append(&self, record: &CallRecord) -> io::Result<()> {
        let mut line = serde_json::to_vec(record)?;
        line.push(b'\n');
        let _guard = self.write_lock.lock().unwrap_or_else(|p| p.into_inner());
        fs::DirBuilder::new()
            .recursive(true)
            .mode(PRIVATE_DIR_MODE)
            .create(&self.dir)?;
        OpenOptions::new()
            .create(true)
            .append(true)
            .mode(PRIVATE_FILE_MODE)
            .open(self.file_for(record.time))?
            .write_all(&line)
    }

    /// The newest `limit` records that match, oldest first (like `tail`). Lines that
    /// can't be read (a half-written last line, say) are skipped.
    pub fn recent(&self, filter: Filter<'_>, limit: usize) -> io::Result<Vec<CallRecord>> {
        let mut found = Vec::new();
        for file in self.files_newest_first()? {
            let text = fs::read_to_string(&file)?;
            for line in text.lines().rev() {
                if found.len() >= limit {
                    break;
                }
                if let Ok(record) = serde_json::from_str::<CallRecord>(line)
                    && filter.matches(&record)
                {
                    found.push(record);
                }
            }
            if found.len() >= limit {
                break;
            }
        }
        found.reverse();
        Ok(found)
    }

    fn file_for(&self, time: DateTime<Utc>) -> PathBuf {
        self.dir.join(format!(
            "{LOG_FILE_PREFIX}{}.{LOG_FILE_EXTENSION}",
            time.format("%Y-%m-%d")
        ))
    }

    /// The log files, newest day first. A missing folder just means no calls yet.
    fn files_newest_first(&self) -> io::Result<Vec<PathBuf>> {
        let entries = match fs::read_dir(&self.dir) {
            Ok(entries) => entries,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e),
        };
        let suffix = format!(".{LOG_FILE_EXTENSION}");
        let mut files: Vec<PathBuf> = entries
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| {
                path.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with(LOG_FILE_PREFIX) && n.ends_with(&suffix))
            })
            .collect();
        // The date in the name sorts the same way as the day itself.
        files.sort_unstable_by(|a, b| b.cmp(a));
        Ok(files)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn record(time: &str, service: &str, key: &str, outcome: CallOutcome) -> CallRecord {
        CallRecord {
            time: time.parse().unwrap(),
            service: service.into(),
            method: "POST".into(),
            path: "/v1/x".into(),
            resource: Some("m".into()),
            key: Some(key.into()),
            key_id: Some(format!("id{key}abcdef")),
            attempt: 1,
            status: Some(200),
            outcome,
            reason: None,
            rested_seconds: None,
            latency_ms: 12,
            usage: BTreeMap::new(),
        }
    }

    #[test]
    fn records_go_to_one_private_file_per_day_and_read_back_in_order() {
        let tmp = tempfile::tempdir().unwrap();
        let log = CallLog::new(tmp.path().join("logs"));
        let a = record("2026-12-05T23:59:00Z", "gemini", "1111", CallOutcome::Ok);
        let b = record("2026-12-06T00:01:00Z", "gemini", "2222", CallOutcome::Ok);
        let c = record(
            "2026-12-06T00:02:00Z",
            "openai",
            "1111",
            CallOutcome::Timeout,
        );
        for r in [&a, &b, &c] {
            log.append(r).unwrap();
        }
        let day = tmp.path().join("logs/calls-2026-12-06.jsonl");
        assert_eq!(fs::read_to_string(&day).unwrap().lines().count(), 2);
        let mode = fs::metadata(&day).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);

        assert_eq!(
            log.recent(Filter::default(), 10).unwrap(),
            [a.clone(), b, c.clone()]
        );
        assert_eq!(
            log.recent(Filter::default(), 1).unwrap(),
            std::slice::from_ref(&c)
        );
        let only_key = Filter {
            service: None,
            key: Some("1111"),
        };
        assert_eq!(log.recent(only_key, 10).unwrap(), [a, c]);
        let by_id = Filter {
            service: Some("openai"),
            key: Some("id1111"),
        };
        assert_eq!(log.recent(by_id, 10).unwrap().len(), 1);
    }

    #[test]
    fn no_folder_means_no_records_and_bad_lines_are_skipped() {
        let tmp = tempfile::tempdir().unwrap();
        let log = CallLog::new(tmp.path().join("missing"));
        assert!(log.recent(Filter::default(), 5).unwrap().is_empty());

        let log = CallLog::new(tmp.path());
        log.append(&record(
            "2026-12-06T01:00:00Z",
            "s",
            "1111",
            CallOutcome::Ok,
        ))
        .unwrap();
        let file = tmp.path().join("calls-2026-12-06.jsonl");
        let mut text = fs::read_to_string(&file).unwrap();
        text.push_str("{\"half a line");
        fs::write(&file, text).unwrap();
        assert_eq!(log.recent(Filter::default(), 5).unwrap().len(), 1);
    }

    #[test]
    fn optional_fields_are_left_out_of_the_line() {
        let mut r = record("2026-12-06T01:00:00Z", "s", "1111", CallOutcome::NoKey);
        r.key = None;
        r.key_id = None;
        r.status = None;
        let line = serde_json::to_string(&r).unwrap();
        assert!(
            !line.contains("\"key\"") && !line.contains("key_id"),
            "{line}"
        );
        assert!(line.contains("\"outcome\":\"no_key\""), "{line}");
    }

    #[test]
    fn folder_follows_the_environment() {
        let dir = |pairs: &[(&str, &str)]| {
            let map: BTreeMap<String, String> = pairs
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect();
            CallLog::resolve(|n| map.get(n).cloned()).map(|l| l.dir().to_path_buf())
        };
        assert_eq!(dir(&[("GW_LOG_DIR", "/x")]), Some("/x".into()));
        assert_eq!(
            dir(&[("XDG_STATE_HOME", "/s"), ("HOME", "/h")]),
            Some("/s/gw/logs".into())
        );
        assert_eq!(
            dir(&[("HOME", "/h")]),
            Some("/h/.local/state/gw/logs".into())
        );
        assert_eq!(dir(&[]), None);
    }
}
