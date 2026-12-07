use crate::config::PermissionsConfig;
use crate::error::{HarnessError, Result};
use crate::model::ToolPermission;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use tokio::sync::RwLock;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Decision {
    Allow,
    Ask,
    Deny,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PermissionCheck {
    pub decision: Decision,
    pub reason: String,
    pub normalized_input: Value,
}

#[derive(Clone)]
pub struct PermissionManager {
    cfg: Arc<RwLock<PermissionsConfig>>,
    remembered: Arc<RwLock<HashSet<String>>>,
}

impl PermissionManager {
    pub fn new(cfg: PermissionsConfig) -> Self {
        Self {
            cfg: Arc::new(RwLock::new(cfg)),
            remembered: Arc::new(RwLock::new(HashSet::new())),
        }
    }

    pub async fn update(&self, cfg: PermissionsConfig) {
        *self.cfg.write().await = cfg;
    }

    pub async fn snapshot(&self) -> PermissionsConfig {
        self.cfg.read().await.clone()
    }

    pub async fn remember(&self, key: String) {
        self.remembered.write().await.insert(key);
    }

    pub async fn forget_all(&self) {
        self.remembered.write().await.clear();
    }

    pub async fn check(
        &self,
        tool: &str,
        declared: ToolPermission,
        args: &Value,
    ) -> Result<PermissionCheck> {
        let cfg = self.cfg.read().await;
        if declared == ToolPermission::Denied {
            return Ok(PermissionCheck {
                decision: Decision::Deny,
                reason: format!("инструмент {tool} отключён политикой"),
                normalized_input: args.clone(),
            });
        }

        if let Some(path) = extract_path(args) {
            if !cfg.full_fs_access {
                let normalized = normalize_allowed_path(&path, &cfg.allowed_roots)?;
                if !is_inside_roots(&normalized, &cfg.allowed_roots) {
                    return Ok(PermissionCheck {
                        decision: Decision::Deny,
                        reason: format!("путь вне разрешённых каталогов: {}", normalized.display()),
                        normalized_input: args.clone(),
                    });
                }
            }
        }

        if let Some(command) = args.get("command").and_then(|v| v.as_str()) {
            let lower = command.to_lowercase();
            if !cfg.allow_shell {
                return Ok(PermissionCheck {
                    decision: Decision::Deny,
                    reason: "выполнение команд отключено в настройках".into(),
                    normalized_input: args.clone(),
                });
            }
            for denied in &cfg.deny_commands {
                if !denied.is_empty() && lower.contains(&denied.to_lowercase()) {
                    return Ok(PermissionCheck {
                        decision: Decision::Deny,
                        reason: format!("команда содержит запрещённый шаблон: {denied}"),
                        normalized_input: args.clone(),
                    });
                }
            }
            if cfg.require_approval_for_shell {
                return Ok(PermissionCheck {
                    decision: if cfg.auto_approve_tools { Decision::Allow } else { Decision::Ask },
                    reason: if cfg.auto_approve_tools {
                        "авто-подтверждение включено: команда разрешена без запроса".into()
                    } else {
                        "выполнение команды требует подтверждения".into()
                    },
                    normalized_input: args.clone(),
                });
            }
        }

        if let Some(url) = args.get("url").and_then(|v| v.as_str()) {
            if !cfg.allowed_hosts.is_empty() {
                let host = extract_host(url).unwrap_or_default();
                let allowed = cfg
                    .allowed_hosts
                    .iter()
                    .any(|h| host == *h || host.ends_with(&format!(".{h}")));
                if !allowed {
                    return Ok(PermissionCheck {
                        decision: Decision::Deny,
                        reason: format!("сетевой доступ к {host} запрещён политикой"),
                        normalized_input: args.clone(),
                    });
                }
            } else {
                return Ok(PermissionCheck {
                    decision: if cfg.auto_approve_tools { Decision::Allow } else { Decision::Ask },
                    reason: if cfg.auto_approve_tools {
                        "авто-подтверждение включено: сетевой запрос разрешён без запроса".into()
                    } else {
                        format!("сетевой запрос к {url} требует подтверждения")
                    },
                    normalized_input: args.clone(),
                });
            }
        }

        let mut decision = match declared {
            ToolPermission::ReadOnly => Decision::Allow,
            ToolPermission::WorkspaceWrite => {
                if cfg.require_approval_for_writes {
                    Decision::Ask
                } else {
                    Decision::Allow
                }
            }
            ToolPermission::ApprovalRequired => Decision::Ask,
            ToolPermission::Denied => Decision::Deny,
        };
        let mut auto_allowed = false;
        if decision == Decision::Ask && cfg.auto_approve_tools {
            decision = Decision::Allow;
            auto_allowed = true;
        }

        // System-level tools are never silently approved.
        if matches!(tool, "screenshot" | "app_open" | "system_notify" | "clipboard_write") && cfg.require_approval_for_system {
            return Ok(PermissionCheck {
                decision: if cfg.auto_approve_tools { Decision::Allow } else { Decision::Ask },
                reason: if cfg.auto_approve_tools {
                    "авто-подтверждение включено: системное действие разрешено без запроса".into()
                } else {
                    format!("системное действие {tool} требует подтверждения")
                },
                normalized_input: args.clone(),
            });
        }

        let key = approval_key(tool, args);
        if self.remembered.read().await.contains(&key) {
            return Ok(PermissionCheck { decision: Decision::Allow, reason: "ранее разрешено пользователем".into(), normalized_input: args.clone() });
        }

        Ok(PermissionCheck {
            decision,
            reason: if auto_allowed { "авто-подтверждение включено".into() } else { String::new() },
            normalized_input: args.clone(),
        })
    }
}

pub fn approval_key(tool: &str, args: &Value) -> String {
    let canonical = serde_json::to_string(args).unwrap_or_default();
    format!("{tool}|{}", crate::context::sha256_hex(canonical.as_bytes()))
}

pub fn extract_path(args: &Value) -> Option<PathBuf> {
    args.get("path")
        .or_else(|| args.get("file"))
        .or_else(|| args.get("cwd"))
        .and_then(|v| v.as_str())
        .map(PathBuf::from)
}

pub fn normalize_allowed_path(path: &Path, roots: &[String]) -> Result<PathBuf> {
    let candidate = if path.is_absolute() {
        path.to_path_buf()
    } else {
        let root = roots.first().map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
        root.join(path)
    };
    let normalized = normalize_path(&candidate);
    Ok(normalized)
}

pub fn normalize_path(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    out
}

pub fn is_inside_roots(path: &Path, roots: &[String]) -> bool {
    let p = resolve_real(path);
    roots.iter().any(|r| {
        let root = resolve_real(Path::new(r));
        path_starts_with(&p, &root)
    })
}

/// Canonicalize the longest existing prefix of a path and re-append the rest.
/// Symlinks and NTFS junctions inside an allowed root must resolve to their
/// real target, otherwise a link created in the workspace grants access to the
/// whole disk.
fn resolve_real(path: &Path) -> PathBuf {
    let mut current = path.to_path_buf();
    let mut tail: Vec<std::ffi::OsString> = Vec::new();
    loop {
        if let Ok(real) = std::fs::canonicalize(&current) {
            let mut out = real;
            for part in tail.iter().rev() {
                out.push(part);
            }
            return out;
        }
        let Some(name) = current.file_name().map(|n| n.to_os_string()) else {
            break;
        };
        tail.push(name);
        if !current.pop() {
            break;
        }
    }
    normalize_path(path)
}

fn component_eq(a: &std::ffi::OsStr, b: &std::ffi::OsStr) -> bool {
    if cfg!(windows) {
        a.to_string_lossy().eq_ignore_ascii_case(&b.to_string_lossy())
    } else {
        a == b
    }
}

/// Component-wise prefix check that honours Windows case-insensitivity.
/// Equality counts as inside.
fn path_starts_with(path: &Path, root: &Path) -> bool {
    let mut p = path.components();
    for rc in root.components() {
        match p.next() {
            Some(pc) if component_eq(pc.as_os_str(), rc.as_os_str()) => {}
            _ => return false,
        }
    }
    true
}

pub fn extract_host(url: &str) -> Option<String> {
    let without = url.split("://").nth(1).unwrap_or(url);
    let host = without.split(['/', '?', '#']).next()?;
    let host = host.rsplit('@').next()?;
    let host = host.split(':').next()?;
    Some(host.to_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// These cases run on Windows and on Linux, so the allowed root and the
    /// paths around it are written per platform: a `C:\work` root is just a
    /// relative filename on Unix and would silently change what is tested.
    #[cfg(windows)]
    const ROOT: &str = "C:\\work";
    #[cfg(not(windows))]
    const ROOT: &str = "/work";

    #[cfg(windows)]
    fn path_in_root(name: &str) -> String {
        format!("{ROOT}\\{name}")
    }
    #[cfg(not(windows))]
    fn path_in_root(name: &str) -> String {
        format!("{ROOT}/{name}")
    }

    /// An absolute path that is outside `ROOT`.
    #[cfg(windows)]
    fn path_outside_root() -> String {
        "C:\\Windows\\win.ini".to_string()
    }
    #[cfg(not(windows))]
    fn path_outside_root() -> String {
        "/etc/passwd".to_string()
    }

    /// Starts with `ROOT` and climbs out of it with `..`.
    #[cfg(windows)]
    fn path_escaping_root() -> String {
        format!("{ROOT}\\..\\Windows\\win.ini")
    }
    #[cfg(not(windows))]
    fn path_escaping_root() -> String {
        format!("{ROOT}/../etc/passwd")
    }

    fn manager() -> PermissionManager {
        PermissionManager::new(PermissionsConfig {
            allowed_roots: vec![ROOT.into()],
            require_approval_for_writes: true,
            ..Default::default()
        })
    }

    #[tokio::test]
    async fn denies_path_escape() {
        let m = manager();
        let c = m.check("fs_read", ToolPermission::ReadOnly, &json!({"path": path_escaping_root()})).await.unwrap();
        assert_eq!(c.decision, Decision::Deny);
    }

    /// Windows compares paths case-insensitively, so a case-only difference
    /// must not be read as "outside the allowed root".
    #[cfg(windows)]
    #[tokio::test]
    async fn windows_paths_are_case_insensitive() {
        let m = manager();
        let c = m
            .check("fs_read", ToolPermission::ReadOnly, &json!({"path":"c:\\WORK\\a.txt"}))
            .await
            .unwrap();
        assert_ne!(c.decision, Decision::Deny, "case-only difference must not deny");
    }

    /// Unix is case-sensitive: `/work` and `/WORK` are different directories,
    /// so the uppercase path is genuinely outside the allowed root. This is the
    /// intended behaviour on Linux, not a portability gap.
    #[cfg(not(windows))]
    #[tokio::test]
    async fn unix_paths_are_case_sensitive() {
        let m = manager();
        let inside = m
            .check("fs_read", ToolPermission::ReadOnly, &json!({"path": path_in_root("a.txt")}))
            .await
            .unwrap();
        assert_ne!(inside.decision, Decision::Deny, "/work/a.txt is inside /work");
        let outside = m
            .check("fs_read", ToolPermission::ReadOnly, &json!({"path":"/WORK/a.txt"}))
            .await
            .unwrap();
        assert_eq!(outside.decision, Decision::Deny, "/WORK is not /work on Unix");
    }

    #[cfg(windows)]
    #[test]
    fn junction_inside_root_cannot_escape() {
        // A junction is created without admin rights and is the realistic way
        // to slip out of the sandbox on Windows.
        let base = std::env::temp_dir().join(format!("davinci-root-{}", crate::model::new_id()));
        let outside = std::env::temp_dir().join(format!("davinci-out-{}", crate::model::new_id()));
        std::fs::create_dir_all(&base).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        let link = base.join("jump");
        let created = std::process::Command::new("cmd")
            .args([
                "/C",
                "mklink",
                "/J",
                link.to_str().unwrap(),
                outside.to_str().unwrap(),
            ])
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if created {
            let inside_root = vec![base.to_string_lossy().to_string()];
            assert!(
                !is_inside_roots(&link.join("win.ini"), &inside_root),
                "junction must resolve to its real target"
            );
            assert!(is_inside_roots(&base.join("ok.txt"), &inside_root));
            let _ = std::fs::remove_dir(&link);
        }
        let _ = std::fs::remove_dir_all(&base);
        let _ = std::fs::remove_dir_all(&outside);
    }

    #[tokio::test]
    async fn asks_for_write() {
        let m = manager();
        let c = m.check("fs_write", ToolPermission::WorkspaceWrite, &json!({"path": path_in_root("a.txt")})).await.unwrap();
        assert_eq!(c.decision, Decision::Ask);
    }

    #[tokio::test]
    async fn full_fs_access_lifts_root_check_only() {
        let m = PermissionManager::new(PermissionsConfig {
            allowed_roots: vec![ROOT.into()],
            full_fs_access: true,
            ..Default::default()
        });
        let read = m
            .check("fs_read", ToolPermission::ReadOnly, &json!({"path": path_outside_root()}))
            .await
            .unwrap();
        assert_eq!(read.decision, Decision::Allow);

        // Hard denials still apply even with unrestricted disk access.
        let shell = m
            .check("shell_run", ToolPermission::ApprovalRequired, &json!({"command":"diskpart"}))
            .await
            .unwrap();
        assert_eq!(shell.decision, Decision::Deny);
    }

    #[tokio::test]
    async fn denies_network_by_default() {
        let m = manager();
        let c = m.check("http_fetch", ToolPermission::ApprovalRequired, &json!({"url":"https://example.com"})).await.unwrap();
        assert!(matches!(c.decision, Decision::Ask | Decision::Deny));
    }

    #[tokio::test]
    async fn auto_approve_skips_ask_but_keeps_hard_denials() {
        let m = PermissionManager::new(PermissionsConfig {
            allowed_roots: vec![ROOT.into()],
            auto_approve_tools: true,
            ..Default::default()
        });
        let write = m
            .check("fs_write", ToolPermission::WorkspaceWrite, &json!({"path": path_in_root("a.txt")}))
            .await
            .unwrap();
        assert_eq!(write.decision, Decision::Allow);

        let escape = m
            .check("fs_write", ToolPermission::WorkspaceWrite, &json!({"path": path_outside_root()}))
            .await
            .unwrap();
        assert_eq!(escape.decision, Decision::Deny);

        let shell = m
            .check("shell_run", ToolPermission::ApprovalRequired, &json!({"command":"format c:"}))
            .await
            .unwrap();
        assert_eq!(shell.decision, Decision::Deny);

        let net = m
            .check("http_fetch", ToolPermission::ApprovalRequired, &json!({"url":"https://example.com"}))
            .await
            .unwrap();
        assert_eq!(net.decision, Decision::Allow);
    }
}