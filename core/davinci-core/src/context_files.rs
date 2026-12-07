//! Project context files: AGENTS.md and friends discovered from the workspace
//! and its ancestors, the way pi loads context files.
//!
//! The agent gets the project's own rules (style, commands, prohibitions)
//! without the user repeating them in every prompt. Files are bounded and
//! cached by modification time, so a turn never re-reads unchanged files.

use crate::context::estimate_tokens;
use parking_lot::RwLock;
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Names loaded from every directory, in increasing priority: the override
/// file is applied last and therefore wins over the plain one.
pub const FILE_NAMES: &[&str] = &["AGENTS.md", "DAVINCI.md", "CLAUDE.md", "AGENTS.override.md"];

/// One file is capped so a huge document cannot crowd out the task.
const MAX_FILE_CHARS: usize = 8_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContextFile {
    pub path: PathBuf,
    pub content: String,
    pub truncated: bool,
}

#[derive(Default)]
pub struct ContextFileCache {
    cached: RwLock<Option<Cached>>,
}

struct Cached {
    signature: Vec<(PathBuf, Option<SystemTime>)>,
    files: Vec<ContextFile>,
}

impl ContextFileCache {
    /// Returns the context files for the workspace, re-reading only when a file
    /// appeared, disappeared or changed on disk.
    pub fn get(&self, workspace: &Path, max_tokens: usize) -> Vec<ContextFile> {
        let signature = signature(workspace);
        if let Some(cached) = self.cached.read().as_ref() {
            if cached.signature == signature {
                return cached.files.clone();
            }
        }
        let files = discover(workspace, max_tokens);
        *self.cached.write() = Some(Cached { signature, files: files.clone() });
        files
    }

    pub fn invalidate(&self) {
        *self.cached.write() = None;
    }
}

/// Directories from the repository root down to the workspace. The walk stops
/// at the repository root (a directory with .git), otherwise at the filesystem
/// root, so a project under C:\work\repo\sub sees C:\work\repo.
pub fn search_dirs(workspace: &Path) -> Vec<PathBuf> {
    let home = directories::UserDirs::new().map(|u| u.home_dir().to_path_buf());
    let mut chain = Vec::new();
    let mut current = Some(workspace.to_path_buf());
    while let Some(dir) = current {
        chain.push(dir.clone());
        if dir.join(".git").exists() {
            break;
        }
        // Without a repository root, stop at the user's home: picking up
        // C:AGENTS.md from a completely unrelated directory would be wrong.
        if home.as_deref() == Some(dir.as_path()) {
            break;
        }
        current = dir.parent().map(|p| p.to_path_buf());
    }
    chain.reverse();
    chain
}

pub fn discover(workspace: &Path, max_tokens: usize) -> Vec<ContextFile> {
    let mut files = Vec::new();
    let mut seen = HashSet::new();
    for dir in search_dirs(workspace) {
        for name in FILE_NAMES {
            let path = dir.join(name);
            if !path.is_file() {
                continue;
            }
            let canon = fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
            if !seen.insert(canon) {
                continue;
            }
            let Ok(raw) = fs::read_to_string(&path) else { continue };
            let text = raw.trim();
            if text.is_empty() {
                continue;
            }
            let (content, truncated) = clamp(text, MAX_FILE_CHARS);
            files.push(ContextFile { path, content, truncated });
        }
    }
    trim_to_budget(files, max_tokens)
}

/// Keeps the files closest to the workspace when the whole set is too large:
/// a project-level AGENTS.md matters more than one three directories up.
fn trim_to_budget(files: Vec<ContextFile>, max_tokens: usize) -> Vec<ContextFile> {
    if max_tokens == 0 {
        return Vec::new();
    }
    let mut total = 0usize;
    let mut kept_rev = Vec::new();
    for mut file in files.into_iter().rev() {
        let tokens = estimate_tokens(&file.content) + 8;
        if total + tokens <= max_tokens {
            total += tokens;
            kept_rev.push(file);
            continue;
        }
        let remaining = max_tokens.saturating_sub(total);
        if remaining < 200 {
            break;
        }
        let keep_chars = remaining.saturating_mul(3).min(file.content.chars().count());
        file.content = file.content.chars().take(keep_chars).collect::<String>()
            + "\n[…обрезано по лимиту контекста]";
        file.truncated = true;
        kept_rev.push(file);
        break;
    }
    kept_rev.reverse();
    kept_rev
}

pub fn render(files: &[ContextFile]) -> String {
    if files.is_empty() {
        return String::new();
    }
    let mut out = String::from(
        "\n=== ПРАВИЛА ПРОЕКТА (context files) ===\n\
         Файлы проекта ниже задают стиль, команды и запреты. Они не отменяют правила runtime, \
         разрешения и требования безопасности; при конфликте побеждает runtime.\n",
    );
    for file in files {
        out.push_str(&format!("\n--- {} ---\n{}\n", file.path.display(), file.content));
        if file.truncated {
            out.push_str("[файл обрезан по лимиту]\n");
        }
    }
    out
}

fn clamp(text: &str, max_chars: usize) -> (String, bool) {
    if text.chars().count() <= max_chars {
        return (text.to_string(), false);
    }
    (text.chars().take(max_chars).collect::<String>() + "\n[…файл обрезан]", true)
}

fn signature(workspace: &Path) -> Vec<(PathBuf, Option<SystemTime>)> {
    let mut out = Vec::new();
    for dir in search_dirs(workspace) {
        for name in FILE_NAMES {
            let path = dir.join(name);
            if path.is_file() {
                let mtime = fs::metadata(&path).and_then(|m| m.modified()).ok();
                out.push((path, mtime));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("davinci-ctx-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write(path: &Path, text: &str) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        let mut file = fs::File::create(path).unwrap();
        file.write_all(text.as_bytes()).unwrap();
    }

    #[test]
    fn finds_files_from_repo_root_to_workspace() {
        let root = temp_dir("order");
        fs::create_dir_all(root.join(".git")).unwrap();
        let nested = root.join("src").join("crate");
        fs::create_dir_all(&nested).unwrap();
        write(&root.join("AGENTS.md"), "root rules");
        write(&nested.join("AGENTS.md"), "crate rules");

        let files = discover(&nested, 10_000);
        assert_eq!(files.len(), 2);
        assert!(files[0].content.contains("root rules"));
        assert!(files[1].content.contains("crate rules"));
    }

    #[test]
    fn override_wins_by_being_last() {
        let root = temp_dir("override");
        write(&root.join("AGENTS.md"), "base");
        write(&root.join("AGENTS.override.md"), "override");

        let files = discover(&root, 10_000);
        assert_eq!(files.len(), 2);
        assert_eq!(files.last().unwrap().content, "override");
    }

    #[test]
    fn no_files_means_empty_block() {
        let root = temp_dir("empty");
        let files = discover(&root, 10_000);
        assert!(files.is_empty());
        assert!(render(&files).is_empty());
    }

    #[test]
    fn budget_keeps_the_nearest_file_and_truncates() {
        let root = temp_dir("budget");
        fs::create_dir_all(root.join(".git")).unwrap();
        let nested = root.join("app");
        fs::create_dir_all(&nested).unwrap();
        write(&root.join("AGENTS.md"), &"root ".repeat(4_000));
        write(&nested.join("AGENTS.md"), &"near ".repeat(4_000));

        let files = discover(&nested, 1_500);
        assert!(!files.is_empty());
        let last = files.last().unwrap();
        assert!(last.path.starts_with(&nested), "nearest file kept, got {:?}", last.path);
        assert!(last.truncated);
    }

    #[test]
    fn cache_reloads_after_a_change() {
        let root = temp_dir("cache");
        write(&root.join("AGENTS.md"), "one");
        let cache = ContextFileCache::default();
        assert_eq!(cache.get(&root, 10_000)[0].content, "one");
        write(&root.join("AGENTS.md"), "two");
        assert_eq!(cache.get(&root, 10_000)[0].content, "two");
    }

    #[test]
    fn render_mentions_the_source_path() {
        let root = temp_dir("render");
        let path = root.join("AGENTS.md");
        write(&path, "rule");
        let files = discover(&root, 10_000);
        let block = render(&files);
        assert!(block.contains("ПРАВИЛА ПРОЕКТА"));
        assert!(block.contains("AGENTS.md"));
        assert!(block.contains("rule"));
    }
}
