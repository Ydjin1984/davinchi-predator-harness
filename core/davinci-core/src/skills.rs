//! Skill registry: built-in methodology skills plus user and project skills
//! discovered on disk in the Agent Skills format (a directory with SKILL.md).
//!
//! Only the catalogue (name and description) goes into the prompt; the full
//! instructions are read on demand, exactly like pi does it.

use crate::context::estimate_tokens;
use parking_lot::RwLock;
use serde::Serialize;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

/// Built-in skills are compiled into the binary and always available.
pub struct Builtin {
    pub name: &'static str,
    pub summary: &'static str,
    pub body: &'static str,
}

pub const BUILTINS: &[Builtin] = &[
    Builtin {
        name: "self-improvement",
        summary: "Как безопасно менять собственные настройки, провайдеров, MCP-серверы и профили агентов.",
        body: include_str!("../../../skills/self-improvement/SKILL.md"),
    },
    Builtin {
        name: "computer-use",
        summary: "Управление Windows через UI Automation: окна, элементы, клики, ввод и проверка результата.",
        body: include_str!("../../../skills/computer-use/SKILL.md"),
    },
    Builtin {
        name: "project-audit",
        summary: "Аудит проекта: структура, сборка, тесты, риски и отчёт.",
        body: include_str!("../../../skills/project-audit/SKILL.md"),
    },
];

pub const SELF_IMPROVEMENT_GUIDE: &str = r#"=== САМОУЛУЧШЕНИЕ ===
Ты можешь менять собственную конфигурацию по просьбе пользователя:
- provider_upsert / provider_test — добавить, обновить и проверить LLM-провайдера;
- mcp_upsert / mcp_control — подключить, перезапустить или удалить MCP-сервер;
- agent_update — изменить свой системный промпт, модель, провайдера или список инструментов;
- config_set — рабочая папка, доступ ко всему диску, авто-подтверждение, язык.
Порядок: self_status (снимок) → одно изменение → self_verify и профильный тест → при ошибке вернуть прежние значения → memory_save и отчёт.
Не меняй себя без явной просьбы. Не выводи ключи и секреты в ответе. Подробная методика — skill_read("self-improvement")."#;

pub const COMPUTER_USE_GUIDE: &str = r#"=== УПРАВЛЕНИЕ КОМПЬЮТЕРОМ ===
Управляй окнами через UI Automation, а не по скриншотам:
windows_list → window_activate → ui_find / ui_read → ui_click / ui_type / ui_keys → ui_find / ui_read для проверки.
Селекторы: name (contains для подстроки), automation_id, control_type, class_name. Сначала найди элемент и прочитай его patterns, потом действуй.
ui_wait — если элемент появляется с задержкой. Скриншот — только для визуальной проверки результата.
Подробная методика — skill_read("computer-use")."#;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SkillSource {
    Builtin,
    User,
    Project,
}

#[derive(Debug, Clone, Serialize)]
pub struct SkillEntry {
    pub name: String,
    pub description: String,
    pub source: SkillSource,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    pub disable_model_invocation: bool,
    #[serde(skip)]
    pub builtin_body: Option<&'static str>,
}

impl SkillEntry {
    pub fn summary_line(&self) -> String {
        format!("- {}: {}", self.name, self.description)
    }
}

/// Cached, disk-backed skill catalogue.
pub struct SkillRegistry {
    entries: RwLock<Vec<SkillEntry>>,
    last_scan: RwLock<Option<Instant>>,
    signature: RwLock<Vec<(PathBuf, Option<SystemTime>)>>,
}

impl Default for SkillRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl SkillRegistry {
    pub fn new() -> Self {
        let entries = BUILTINS
            .iter()
            .map(|b| SkillEntry {
                name: b.name.to_string(),
                description: b.summary.to_string(),
                source: SkillSource::Builtin,
                path: None,
                disable_model_invocation: false,
                builtin_body: Some(b.body),
            })
            .collect();
        Self {
            entries: RwLock::new(entries),
            last_scan: RwLock::new(None),
            signature: RwLock::new(Vec::new()),
        }
    }

    /// Rescans when a root directory changed or when the last scan is older
    /// than max_age. Returns the number of skills after the scan.
    pub fn ensure_fresh(&self, workspace: &Path, extra: &[PathBuf], max_age: Duration) -> usize {
        let dirs = root_dirs(workspace, extra);
        let signature = signature(&dirs);
        let fresh = self
            .last_scan
            .read()
            .map(|at| at.elapsed() < max_age)
            .unwrap_or(false);
        if fresh && *self.signature.read() == signature {
            return self.entries.read().len();
        }
        self.reload(workspace, extra)
    }

    pub fn reload(&self, workspace: &Path, extra: &[PathBuf]) -> usize {
        let dirs = root_dirs(workspace, extra);
        let mut found: Vec<SkillEntry> = Vec::new();
        let mut seen = std::collections::HashSet::new();

        // Projects first, then user, then builtins: the first name wins.
        for (dir, source) in &dirs {
            scan_dir(dir, *source, &mut found, &mut seen, 0);
            if found.len() >= MAX_SKILLS {
                break;
            }
        }
        for builtin in BUILTINS {
            if seen.insert(builtin.name.to_string()) {
                found.push(SkillEntry {
                    name: builtin.name.to_string(),
                    description: builtin.summary.to_string(),
                    source: SkillSource::Builtin,
                    path: None,
                    disable_model_invocation: false,
                    builtin_body: Some(builtin.body),
                });
            }
        }
        found.sort_by(|a, b| a.name.cmp(&b.name));
        let count = found.len();
        *self.entries.write() = found;
        *self.signature.write() = signature(&dirs);
        *self.last_scan.write() = Some(Instant::now());
        count
    }

    pub fn list(&self) -> Vec<SkillEntry> {
        self.entries.read().clone()
    }

    pub fn get(&self, name: &str) -> Option<SkillEntry> {
        let needle = name.trim();
        self.entries
            .read()
            .iter()
            .find(|s| s.name.eq_ignore_ascii_case(needle))
            .cloned()
    }

    /// Full instructions: compiled text for builtins, SKILL.md for the rest.
    pub fn read(&self, name: &str) -> Option<(String, String)> {
        let entry = self.get(name)?;
        if let Some(body) = entry.builtin_body {
            return Some((body.to_string(), "builtin".to_string()));
        }
        let path = entry.path.clone()?;
        let text = fs::read_to_string(&path).ok()?;
        let text = strip_frontmatter(&text);
        Some((clamp(&text, 60_000), path))
    }

    /// Word-overlap ranking, enough for a catalogue of hundreds of skills.
    pub fn search(&self, query: &str, limit: usize) -> Vec<SkillEntry> {
        let words: Vec<String> = query
            .to_lowercase()
            .split(|c: char| !c.is_alphanumeric() && c != '-')
            .filter(|w| w.len() >= 2)
            .map(|w| w.to_string())
            .collect();
        if words.is_empty() {
            return self.list().into_iter().take(limit).collect();
        }
        let mut scored: Vec<(f64, SkillEntry)> = self
            .entries
            .read()
            .iter()
            .map(|entry| {
                let name = entry.name.to_lowercase();
                let description = entry.description.to_lowercase();
                let mut score = 0.0;
                for word in &words {
                    if name.contains(word) {
                        score += 5.0;
                    }
                    if description.contains(word) {
                        score += 1.5;
                    }
                }
                (score, entry.clone())
            })
            .filter(|(score, _)| *score > 0.0)
            .collect();
        scored.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
        scored.into_iter().take(limit).map(|(_, e)| e).collect()
    }

    /// Catalogue for the system prompt: name and description only.
    pub fn index_block(&self, max_tokens: usize) -> String {
        let entries = self.entries.read();
        if entries.is_empty() {
            return String::new();
        }
        let mut out = String::from(
            "\n=== СКИЛЛЫ ===\nПеред сложной задачей прочитай подходящий скилл через skill_read(name) и следуй его шагам.\n",
        );
        let mut used = estimate_tokens(&out);
        let mut shown = 0usize;
        for entry in entries.iter().filter(|e| !e.disable_model_invocation) {
            let line = entry.summary_line();
            let tokens = estimate_tokens(&line) + 1;
            if used + tokens > max_tokens {
                break;
            }
            used += tokens;
            out.push_str(&line);
            out.push('\n');
            shown += 1;
        }
        let hidden = entries.iter().filter(|e| !e.disable_model_invocation).count().saturating_sub(shown);
        if hidden > 0 {
            out.push_str(&format!("…ещё {hidden} навыков; найди нужный через skill_search(query).\n"));
        }
        out
    }
}

const MAX_SKILLS: usize = 800;
const MAX_DEPTH: usize = 3;

fn root_dirs(workspace: &Path, extra: &[PathBuf]) -> Vec<(PathBuf, SkillSource)> {
    let mut dirs: Vec<(PathBuf, SkillSource)> = Vec::new();
    dirs.extend(extra.iter().cloned().map(|d| (d, SkillSource::Project)));
    dirs.push((workspace.join(".davinci").join("skills"), SkillSource::Project));
    dirs.push((workspace.join(".agents").join("skills"), SkillSource::Project));
    if let Some(home) = directories::UserDirs::new() {
        dirs.push((home.home_dir().join(".davinci").join("skills"), SkillSource::User));
        // The DeepSeek Harness keeps an Agent Skills catalogue in ~/.dsh/skills.
        dirs.push((home.home_dir().join(".dsh").join("skills"), SkillSource::User));
    }
    dirs.into_iter().filter(|(d, _)| d.is_dir()).collect()
}

fn signature(dirs: &[(PathBuf, SkillSource)]) -> Vec<(PathBuf, Option<SystemTime>)> {
    dirs.iter()
        .map(|(d, _)| (d.clone(), fs::metadata(d).and_then(|m| m.modified()).ok()))
        .collect()
}

fn scan_dir(
    dir: &Path,
    source: SkillSource,
    out: &mut Vec<SkillEntry>,
    seen: &mut std::collections::HashSet<String>,
    depth: usize,
) {
    if depth > MAX_DEPTH || out.len() >= MAX_SKILLS {
        return;
    }
    let skill_file = dir.join("SKILL.md");
    if skill_file.is_file() {
        if let Some(entry) = parse_skill(&skill_file, dir, source) {
            if seen.insert(entry.name.clone()) {
                out.push(entry);
            }
        }
    }
    let Ok(read) = fs::read_dir(dir) else { return };
    let mut children: Vec<PathBuf> = read.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
    children.sort();
    for child in children {
        scan_dir(&child, source, out, seen, depth + 1);
    }
}

fn parse_skill(path: &Path, dir: &Path, source: SkillSource) -> Option<SkillEntry> {
    let raw = fs::read_to_string(path).ok()?;
    let text = raw.trim_start();
    let (front, body) = split_frontmatter(text);
    let name = front
        .and_then(|f| field(f, "name"))
        .or_else(|| dir.file_name().map(|n| n.to_string_lossy().to_string()))?;
    let description = front
        .and_then(|f| field(f, "description"))
        .or_else(|| first_paragraph(body))
        .unwrap_or_else(|| "описание отсутствует".to_string());
    let disable = front
        .and_then(|f| field(f, "disable-model-invocation"))
        .map(|v| v.eq_ignore_ascii_case("true"))
        .unwrap_or(false);
    Some(SkillEntry {
        name: normalize_name(&name),
        description: clamp(&description, 400),
        source,
        path: Some(path.to_string_lossy().to_string()),
        disable_model_invocation: disable,
        builtin_body: None,
    })
}

fn split_frontmatter(text: &str) -> (Option<&str>, &str) {
    let Some(rest) = text.strip_prefix("---") else { return (None, text) };
    let rest = rest.strip_prefix('\n').or_else(|| rest.strip_prefix("\r\n")).unwrap_or(rest);
    let Some(end) = rest.find("\n---") else { return (None, text) };
    let front = &rest[..end];
    let body = rest[end + 4..].trim_start_matches(['\r', '\n']);
    (Some(front), body)
}

fn field(front: &str, key: &str) -> Option<String> {
    for line in front.lines() {
        let line = line.trim();
        let Some(rest) = line.strip_prefix(key) else { continue };
        let Some(value) = rest.strip_prefix(':') else { continue };
        let value = value.trim().trim_matches(['"', '\'']).trim();
        if !value.is_empty() {
            return Some(value.to_string());
        }
    }
    None
}

fn first_paragraph(body: &str) -> Option<String> {
    for line in body.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with("---") {
            continue;
        }
        return Some(line.to_string());
    }
    None
}

fn strip_frontmatter(text: &str) -> String {
    split_frontmatter(text).1.to_string()
}

fn normalize_name(name: &str) -> String {
    name.trim().to_lowercase().replace(' ', "-")
}

fn clamp(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    text.chars().take(max_chars).collect::<String>() + "…"
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("davinci-skill-{name}-{}", std::process::id()));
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
    fn builtins_are_always_present() {
        let registry = SkillRegistry::new();
        let names: Vec<String> = registry.list().into_iter().map(|s| s.name).collect();
        assert!(names.contains(&"self-improvement".to_string()));
        assert!(names.contains(&"computer-use".to_string()));
        assert!(names.contains(&"project-audit".to_string()));
        assert!(registry.read("computer-use").is_some());
    }

    #[test]
    fn disk_skill_with_frontmatter_is_loaded() {
        let root = temp_dir("frontmatter");
        write(
            &root.join("pdf-tools").join("SKILL.md"),
            "---\nname: pdf-tools\ndescription: Extract text from PDFs. Use when reading PDFs.\n---\n# PDF\nRead references first.",
        );
        let registry = SkillRegistry::new();
        registry.reload(&temp_dir("empty-workspace"), &[root.clone()]);
        let skill = registry.get("pdf-tools").expect("skill loaded");
        assert!(skill.description.starts_with("Extract text"));
        let (body, path) = registry.read("pdf-tools").unwrap();
        assert!(body.contains("Read references first"));
        assert!(path.ends_with("SKILL.md"));
    }

    #[test]
    fn fallback_uses_directory_name_and_first_paragraph() {
        let root = temp_dir("fallback");
        write(&root.join("my-skill").join("SKILL.md"), "# Title\n\nDo the thing carefully.\n");
        let registry = SkillRegistry::new();
        registry.reload(&temp_dir("empty-workspace"), &[root]);
        let skill = registry.get("my-skill").expect("skill loaded");
        assert_eq!(skill.description, "Do the thing carefully.");
    }

    #[test]
    fn disable_model_invocation_hides_from_index() {
        let root = temp_dir("hidden");
        write(
            &root.join("secret").join("SKILL.md"),
            "---\nname: secret\ndescription: hidden skill\ndisable-model-invocation: true\n---\nbody",
        );
        let registry = SkillRegistry::new();
        registry.reload(&temp_dir("empty-workspace"), &[root]);
        let index = registry.index_block(10_000);
        assert!(!index.contains("secret"));
        assert!(index.contains("computer-use"));
    }

    #[test]
    fn search_ranks_name_matches_first() {
        let root = temp_dir("search");
        write(&root.join("kafka").join("SKILL.md"), "---\nname: kafka\ndescription: streams\n---\nx");
        write(&root.join("redis").join("SKILL.md"), "---\nname: redis\ndescription: kafka mirror\n---\nx");
        let registry = SkillRegistry::new();
        registry.reload(&temp_dir("empty-workspace"), &[root]);
        let hits = registry.search("kafka", 2);
        assert_eq!(hits[0].name, "kafka");
    }

    #[test]
    fn index_respects_the_token_budget() {
        let root = temp_dir("budget");
        for i in 0..50 {
            write(
                &root.join(format!("skill-{i}")).join("SKILL.md"),
                &format!("---\nname: skill-{i}\ndescription: {}\n---\nx", "word ".repeat(40)),
            );
        }
        let registry = SkillRegistry::new();
        registry.reload(&temp_dir("empty-workspace"), &[root]);
        let index = registry.index_block(200);
        assert!(estimate_tokens(&index) <= 400, "index over budget: {}", estimate_tokens(&index));
        assert!(index.contains("ещё"));
    }
}
