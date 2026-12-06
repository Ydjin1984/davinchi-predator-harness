//! Runtime logging: daily file log plus stdout, with a reloadable filter.
//!
//! The GUI can switch the backend into debug/trace mode through the local API
//! without restarting it. The same module exposes a bounded tail of the current
//! log file for the debug window.

use crate::config::AppConfig;
use parking_lot::Mutex;
use serde_json::Value;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::reload;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::{EnvFilter, Registry};

type ReloadHandle = reload::Handle<EnvFilter, Registry>;

static HANDLE: OnceLock<ReloadHandle> = OnceLock::new();
static LOG_DIR: OnceLock<PathBuf> = OnceLock::new();
static DEFAULT_LEVEL: OnceLock<String> = OnceLock::new();
static CURRENT_LEVEL: OnceLock<Mutex<String>> = OnceLock::new();
static FILE_GUARD: OnceLock<tracing_appender::non_blocking::WorkerGuard> = OnceLock::new();

/// Initialize process-wide logging. Safe to call once; later calls are ignored.
/// Returns the directory that receives the log files.
pub fn init(cfg: &AppConfig) -> Option<PathBuf> {
    if HANDLE.get().is_some() {
        return LOG_DIR.get().cloned();
    }
    let dir = PathBuf::from(&cfg.data_dir).join("logs");
    if std::fs::create_dir_all(&dir).is_err() {
        return None;
    }
    let file_appender = tracing_appender::rolling::daily(&dir, "davinci.log");
    let (file_writer, guard) = tracing_appender::non_blocking(file_appender);
    let default_level = normalize_level(&cfg.log_level);
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new(default_level.clone()));
    let (filter_layer, handle) = reload::Layer::new(filter);

    let installed = tracing_subscriber::registry()
        .with(filter_layer)
        .with(
            tracing_subscriber::fmt::layer()
                .with_writer(file_writer)
                .with_ansi(false)
                .with_target(true)
                .with_thread_ids(true),
        )
        .with(
            tracing_subscriber::fmt::layer()
                .with_writer(std::io::stdout)
                .with_ansi(false)
                .with_target(true),
        )
        .try_init()
        .is_ok();
    if !installed {
        return None;
    }
    let _ = HANDLE.set(handle);
    let _ = LOG_DIR.set(dir.clone());
    let _ = DEFAULT_LEVEL.set(default_level.clone());
    let _ = CURRENT_LEVEL.set(Mutex::new(default_level));
    let _ = FILE_GUARD.set(guard);
    tracing::info!(target: "logging", dir = %dir.display(), "file logging initialized");
    Some(dir)
}

pub fn log_dir() -> Option<PathBuf> {
    LOG_DIR.get().cloned()
}

pub fn current_log_file() -> Option<PathBuf> {
    let dir = LOG_DIR.get()?;
    latest_file(dir)
}

pub fn current_level() -> String {
    CURRENT_LEVEL
        .get()
        .map(|m| m.lock().clone())
        .unwrap_or_else(|| "info".into())
}

pub fn is_debug() -> bool {
    matches!(current_level().as_str(), "debug" | "trace")
}

/// Switch the live filter. Returns false when logging was not initialized.
pub fn set_level(level: &str) -> bool {
    let level = normalize_level(level);
    let Some(handle) = HANDLE.get() else {
        return false;
    };
    let filter = EnvFilter::new(level.clone());
    if handle.modify(|f| *f = filter).is_err() {
        return false;
    }
    if let Some(current) = CURRENT_LEVEL.get() {
        *current.lock() = level;
    }
    true
}

pub fn set_debug(enabled: bool) -> bool {
    let level = if enabled {
        "debug".to_string()
    } else {
        DEFAULT_LEVEL.get().cloned().unwrap_or_else(|| "info".into())
    };
    set_level(&level)
}

pub fn status() -> Value {
    serde_json::json!({
        "enabled": is_debug(),
        "level": current_level(),
        "log_dir": log_dir().map(|p| p.to_string_lossy().to_string()),
        "log_file": current_log_file().map(|p| p.to_string_lossy().to_string()),
    })
}

/// Bounded tail of the current daily file. The last 512 KiB are read, so a
/// multi-gigabyte log cannot block the API or allocate unbounded memory.
pub fn tail(max_lines: usize) -> (Option<PathBuf>, Vec<String>) {
    let Some(dir) = LOG_DIR.get() else {
        return (None, Vec::new());
    };
    let Some(file) = latest_file(dir) else {
        return (None, Vec::new());
    };
    let lines = read_tail(&file, max_lines.clamp(1, 2_000));
    (Some(file), lines)
}

fn read_tail(path: &Path, max_lines: usize) -> Vec<String> {
    let Ok(mut file) = File::open(path) else {
        return Vec::new();
    };
    let len = file.metadata().map(|m| m.len()).unwrap_or(0);
    let start = len.saturating_sub(512 * 1024);
    if file.seek(SeekFrom::Start(start)).is_err() {
        return Vec::new();
    }
    let mut bytes = Vec::new();
    if file.read_to_end(&mut bytes).is_err() {
        return Vec::new();
    }
    let text = String::from_utf8_lossy(&bytes);
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    if start > 0 && !lines.is_empty() {
        lines.remove(0); // likely a partial UTF-8 line
    }
    if lines.len() > max_lines {
        lines = lines.split_off(lines.len() - max_lines);
    }
    lines
}

fn latest_file(dir: &Path) -> Option<PathBuf> {
    let mut best: Option<(std::time::SystemTime, PathBuf)> = None;
    let entries = std::fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if !name.starts_with("davinci.log") || !path.is_file() {
            continue;
        }
        let modified = entry
            .metadata()
            .and_then(|m| m.modified())
            .unwrap_or(std::time::UNIX_EPOCH);
        if best.as_ref().map(|(t, _)| modified > *t).unwrap_or(true) {
            best = Some((modified, path));
        }
    }
    best.map(|(_, p)| p)
}

fn normalize_level(level: &str) -> String {
    match level.trim().to_ascii_lowercase().as_str() {
        "trace" => "trace".into(),
        "debug" => "debug".into(),
        "warn" | "warning" => "warn".into(),
        "error" => "error".into(),
        _ => "info".into(),
    }
}

/// Structured, redacted argument preview for debug logs and audit-adjacent
/// diagnostics. Never include credentials in a log line.
pub fn safe_json(value: &Value) -> String {
    let mut s = serde_json::to_string(&redact_json(value)).unwrap_or_default();
    if s.chars().count() > 1_200 {
        s = s.chars().take(1_200).collect::<String>() + "…";
    }
    s
}

pub fn redact_json(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut out = serde_json::Map::new();
            for (k, v) in map {
                let lower = k.to_ascii_lowercase();
                let sensitive = ["token", "key", "password", "secret", "authorization", "cookie"]
                    .iter()
                    .any(|needle| lower.contains(needle));
                out.insert(
                    k.clone(),
                    if sensitive { Value::String("[REDACTED]".into()) } else { redact_json(v) },
                );
            }
            Value::Object(out)
        }
        Value::Array(items) => Value::Array(items.iter().map(redact_json).collect()),
        other => other.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn redacts_nested_secrets() {
        let v = json!({
            "url": "https://example.test",
            "headers": {"Authorization": "Bearer abc", "X-Trace": "1"},
            "nested": [{"api_key": "sk-123"}]
        });
        let red = redact_json(&v);
        assert_eq!(red["headers"]["Authorization"], "[REDACTED]");
        assert_eq!(red["nested"][0]["api_key"], "[REDACTED]");
        assert_eq!(red["headers"]["X-Trace"], "1");
    }
}
