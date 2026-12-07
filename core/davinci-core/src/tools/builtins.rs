use super::*;
use crate::model::{PlanStep, PlanStepStatus, ToolPermission};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

const PS_PREAMBLE: &str = "$ProgressPreference='SilentlyContinue'; $null = chcp 65001; [Console]::OutputEncoding=[System.Text.Encoding]::UTF8; $OutputEncoding=[System.Text.Encoding]::UTF8; ";

pub fn all() -> Vec<Arc<dyn Tool>> {
    vec![
        Arc::new(PlanUpdate),
        Arc::new(FsRead),
        Arc::new(FsWrite),
        Arc::new(FsList),
        Arc::new(FsSearch),
        Arc::new(ShellRun),
        Arc::new(HttpFetch),
        Arc::new(MemorySearch),
        Arc::new(MemorySave),
        Arc::new(ClipboardRead),
        Arc::new(ClipboardWrite),
        Arc::new(Screenshot),
        Arc::new(WindowsList),
        Arc::new(UiTree),
        Arc::new(UiFind),
        Arc::new(UiRead),
        Arc::new(UiClick),
        Arc::new(UiType),
        Arc::new(UiKeys),
        Arc::new(UiWait),
        Arc::new(WindowActivate),
        Arc::new(WindowClose),
        Arc::new(BatchTools),
        Arc::new(SkillList),
        Arc::new(SkillRead),
        Arc::new(SkillSearch),
        Arc::new(AppOpen),
        Arc::new(SystemNotify),
        Arc::new(SystemInfo),
        Arc::new(Delegate),
    ]
}

pub struct PlanUpdate;
#[async_trait]
impl Tool for PlanUpdate {
    fn def(&self) -> ToolDef {
        def(
            "plan_update",
            "Обновить план задачи. Вызывай после планирования и при изменении плана.",
            json!({
                "type": "object",
                "properties": {
                    "steps": {"type": "array", "items": {"type": "object", "properties": {
                        "title": {"type": "string"},
                        "status": {"type": "string", "enum": ["pending","in_progress","completed","skipped","failed"]},
                        "note": {"type": "string"}
                    }, "required": ["title"]}},
                    "current_step": {"type": "integer"},
                    "summary": {"type": "string"}
                },
                "required": ["steps"]
            }),
            ToolPermission::ReadOnly,
        )
    }
    async fn execute(&self, _ctx: &ToolContext, args: Value) -> Result<ToolOutput> {
        let steps = args.get("steps").and_then(|v| v.as_array()).cloned().unwrap_or_default();
        if steps.is_empty() {
            return Err(HarnessError::InvalidInput("steps must not be empty".into()));
        }
        if steps.len() > 30 {
            return Err(HarnessError::InvalidInput("plan is limited to 30 steps".into()));
        }
        Ok(ToolOutput::ok(format!("План принят: {} шагов.", steps.len())))
    }
}

pub struct FsRead;
#[async_trait]
impl Tool for FsRead {
    fn def(&self) -> ToolDef {
        def(
            "fs_read",
            "Прочитать текстовый файл. Путь абсолютный или относительно рабочей папки. Возвращает содержимое и признак обрезки.",
            json!({"type":"object","properties":{
                "path":{"type":"string","description":"Абсолютный путь или путь относительно рабочей папки"},
                "max_bytes":{"type":"integer","default":200000}
            },"required":["path"]}),
            ToolPermission::ReadOnly,
        )
    }
    async fn execute(&self, ctx: &ToolContext, args: Value) -> Result<ToolOutput> {
        let path = resolve_path(ctx, args.get("path").and_then(|v| v.as_str()).ok_or_else(|| HarnessError::InvalidInput("path is required".into()))?)?;
        let max = args.get("max_bytes").and_then(|v| v.as_u64()).unwrap_or(200_000) as usize;
        let max = max.min(ctx.config.permissions.max_tool_output_bytes).max(1024);
        let meta = tokio::fs::metadata(&path).await?;
        if meta.is_dir() {
            return Err(HarnessError::Tool(format!("{} is a directory", path.display())));
        }
        if meta.len() > 50 * 1024 * 1024 {
            return Err(HarnessError::Tool("file is larger than 50 MiB".into()));
        }
        let bytes = tokio::fs::read(&path).await?;
        if bytes.iter().take(4096).any(|b| *b == 0) {
            return Ok(ToolOutput::ok(format!("[бинарный файл, {} байт, содержимое не показано]", bytes.len())));
        }
        let text = String::from_utf8_lossy(&bytes);
        let truncated = text.len() > max;
        let body: String = text.chars().take(max).collect();
        Ok(ToolOutput::ok(format!(
            "FILE: {}\nBYTES: {}\nTRUNCATED: {}\n---\n{}",
            path.display(),
            bytes.len(),
            truncated,
            body
        )))
    }
}

pub struct FsWrite;
#[async_trait]
impl Tool for FsWrite {
    fn def(&self) -> ToolDef {
        def(
            "fs_write",
            "Создать или полностью перезаписать текстовый файл.",
            json!({"type":"object","properties":{
                "path":{"type":"string"},
                "content":{"type":"string"},
                "create_dirs":{"type":"boolean","default":true}
            },"required":["path","content"]}),
            ToolPermission::WorkspaceWrite,
        )
    }
    async fn execute(&self, ctx: &ToolContext, args: Value) -> Result<ToolOutput> {
        let path = resolve_path(ctx, args.get("path").and_then(|v| v.as_str()).ok_or_else(|| HarnessError::InvalidInput("path is required".into()))?)?;
        let content = args.get("content").and_then(|v| v.as_str()).unwrap_or_default();
        if content.len() > 5 * 1024 * 1024 {
            return Err(HarnessError::Tool("content exceeds 5 MiB".into()));
        }
        if args.get("create_dirs").and_then(|v| v.as_bool()).unwrap_or(true) {
            if let Some(parent) = path.parent() {
                tokio::fs::create_dir_all(parent).await?;
            }
        }
        let tmp = path.with_extension(format!("tmp-{}", uuid::Uuid::new_v4().simple()));
        tokio::fs::write(&tmp, content.as_bytes()).await?;
        tokio::fs::rename(&tmp, &path).await?;
        Ok(ToolOutput::ok(format!("Записано {} байт в {}", content.len(), path.display())))
    }
}

pub struct FsList;
#[async_trait]
impl Tool for FsList {
    fn def(&self) -> ToolDef {
        def(
            "fs_list",
            "Показать файлы и каталоги (до 500 записей).",
            json!({"type":"object","properties":{
                "path":{"type":"string","default":"."},
                "depth":{"type":"integer","default":2}
            }}),
            ToolPermission::ReadOnly,
        )
    }
    async fn execute(&self, ctx: &ToolContext, args: Value) -> Result<ToolOutput> {
        let path = resolve_path(ctx, args.get("path").and_then(|v| v.as_str()).unwrap_or("."))?;
        let depth = args.get("depth").and_then(|v| v.as_u64()).unwrap_or(2).min(5) as usize;
        let mut out = Vec::new();
        let mut stack = vec![(path.clone(), 0usize)];
        while let Some((dir, d)) = stack.pop() {
            if out.len() >= 500 || d > depth {
                continue;
            }
            let mut rd = match tokio::fs::read_dir(&dir).await {
                Ok(r) => r,
                Err(e) => {
                    out.push(format!("! {}: {}", dir.display(), e));
                    continue;
                }
            };
            while let Ok(Some(entry)) = rd.next_entry().await {
                let meta = match entry.metadata().await { Ok(m) => m, Err(_) => continue };
                let kind = if meta.is_dir() { "dir" } else { "file" };
                out.push(format!("{kind}\t{}\t{}", meta.len(), entry.path().display()));
                if meta.is_dir() {
                    stack.push((entry.path(), d + 1));
                }
                if out.len() >= 500 {
                    break;
                }
            }
        }
        out.sort();
        Ok(ToolOutput::ok(out.join("\n")))
    }
}

pub struct FsSearch;
#[async_trait]
impl Tool for FsSearch {
    fn def(&self) -> ToolDef {
        def(
            "fs_search",
            "Найти строку в текстовых файлах каталога (без .git, node_modules, target).",
            json!({"type":"object","properties":{
                "query":{"type":"string"},
                "path":{"type":"string","default":"."},
                "max_results":{"type":"integer","default":80}
            },"required":["query"]}),
            ToolPermission::ReadOnly,
        )
    }
    async fn execute(&self, ctx: &ToolContext, args: Value) -> Result<ToolOutput> {
        let query = args.get("query").and_then(|v| v.as_str()).ok_or_else(|| HarnessError::InvalidInput("query is required".into()))?.to_lowercase();
        let root = resolve_path(ctx, args.get("path").and_then(|v| v.as_str()).unwrap_or("."))?;
        let max = args.get("max_results").and_then(|v| v.as_u64()).unwrap_or(80).min(300) as usize;
        let mut results = Vec::new();
        let mut stack = vec![root];
        let mut files = 0;
        while let Some(dir) = stack.pop() {
            if results.len() >= max || files > 2000 {
                break;
            }
            let mut rd = match tokio::fs::read_dir(&dir).await { Ok(r) => r, Err(_) => continue };
            while let Ok(Some(entry)) = rd.next_entry().await {
                let name = entry.file_name().to_string_lossy().to_string();
                if matches!(name.as_str(), ".git" | "node_modules" | "target" | "dist" | "bin" | "obj" | "__pycache__") {
                    continue;
                }
                let meta = match entry.metadata().await { Ok(m) => m, Err(_) => continue };
                if meta.is_dir() {
                    stack.push(entry.path());
                    continue;
                }
                if meta.len() > 2 * 1024 * 1024 {
                    continue;
                }
                files += 1;
                let Ok(bytes) = tokio::fs::read(entry.path()).await else { continue };
                if bytes.iter().take(2048).any(|b| *b == 0) {
                    continue;
                }
                let text = String::from_utf8_lossy(&bytes);
                for (i, line) in text.lines().enumerate() {
                    if line.to_lowercase().contains(&query) {
                        results.push(format!("{}:{}: {}", entry.path().display(), i + 1, line.trim()));
                        if results.len() >= max {
                            break;
                        }
                    }
                }
            }
        }
        Ok(ToolOutput::ok(if results.is_empty() { "Совпадений нет.".into() } else { results.join("\n") }))
    }
}

pub struct ShellRun;
#[async_trait]
impl Tool for ShellRun {
    fn def(&self) -> ToolDef {
        def(
            "shell_run",
            "Выполнить команду PowerShell. Требует подтверждения по политике.",
            json!({"type":"object","properties":{
                "command":{"type":"string"},
                "cwd":{"type":"string"},
                "timeout_secs":{"type":"integer","default":120}
            },"required":["command"]}),
            ToolPermission::ApprovalRequired,
        )
    }
    async fn execute(&self, ctx: &ToolContext, args: Value) -> Result<ToolOutput> {
        let command = args.get("command").and_then(|v| v.as_str()).ok_or_else(|| HarnessError::InvalidInput("command is required".into()))?;
        let cwd = match args.get("cwd").and_then(|v| v.as_str()) {
            Some(p) => resolve_path(ctx, p)?,
            None => ctx.workspace.clone(),
        };
        if !cwd.is_dir() {
            return Err(HarnessError::Tool(format!("cwd does not exist: {}", cwd.display())));
        }
        let timeout = args.get("timeout_secs").and_then(|v| v.as_u64()).unwrap_or(ctx.config.permissions.shell_timeout_secs).min(900);
        let mut child = build_shell_command(command, &cwd, &ctx.workspace).spawn()?;
        #[cfg(windows)]
        let pid = child.id();
        let out = tokio::time::timeout(Duration::from_secs(timeout), child.wait_with_output()).await;
        let (stdout, stderr, code) = match out {
            Ok(Ok(o)) => {
                let stdout = clean_powershell_stream(
                    String::from_utf8_lossy(&o.stdout).trim_start_matches('\u{feff}'),
                );
                let stderr = strip_powershell_prefix(
                    &clean_powershell_stream(
                        String::from_utf8_lossy(&o.stderr).trim_start_matches('\u{feff}'),
                    ),
                    command,
                );
                (stdout, stderr, o.status.code())
            }
            Ok(Err(e)) => return Err(HarnessError::Tool(e.to_string())),
            Err(_) => {
                #[cfg(windows)]
                if let Some(pid) = pid {
                    let _ = tokio::process::Command::new("taskkill")
                        .args(["/F", "/T", "/PID", &pid.to_string()])
                        .output()
                        .await;
                }
                return Ok(ToolOutput::err(format!("Команда превысила таймаут {timeout} с и была остановлена.")));
            }
        };
        let limit = ctx.config.permissions.max_tool_output_bytes;
        let body = format!(
            "EXIT: {}\n--- STDOUT ---\n{}\n--- STDERR ---\n{}",
            code.map(|c| c.to_string()).unwrap_or_else(|| "?".into()),
            truncate(&stdout, limit),
            truncate(&stderr, limit / 2)
        );
        Ok(ToolOutput { content: body, is_error: code != Some(0), data: Some(json!({"exit_code": code})) })
    }
}

#[cfg(windows)]
fn build_shell_command(command: &str, cwd: &Path, workspace: &Path) -> tokio::process::Command {
    // Windows PowerShell otherwise writes redirected output in the active OEM
    // code page; Russian service names then become U+FFFD. Force UTF-8 and
    // suppress CLIXML progress records on stderr.
    let wrapped = format!("{PS_PREAMBLE}{command}");
    let encoded = {
        use base64::Engine;
        let utf16: Vec<u8> = wrapped.encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
        base64::engine::general_purpose::STANDARD.encode(utf16)
    };
    let mut cmd = tokio::process::Command::new("powershell.exe");
    cmd.args([
        "-NoProfile",
        "-NonInteractive",
        "-ExecutionPolicy",
        "Bypass",
        "-OutputFormat",
        "Text",
        "-EncodedCommand",
        &encoded,
    ])
    .current_dir(cwd)
    .env("DAVINCI_WORKSPACE", workspace)
    .stdout(std::process::Stdio::piped())
    .stderr(std::process::Stdio::piped())
    .kill_on_drop(true);
    cmd
}

#[cfg(not(windows))]
fn build_shell_command(command: &str, cwd: &Path, workspace: &Path) -> tokio::process::Command {
    let mut cmd = tokio::process::Command::new("sh");
    cmd.arg("-c")
        .arg(command)
        .current_dir(cwd)
        .env("DAVINCI_WORKSPACE", workspace)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    cmd
}

pub struct HttpFetch;
#[async_trait]
impl Tool for HttpFetch {
    fn def(&self) -> ToolDef {
        def(
            "http_fetch",
            "Выполнить HTTP-запрос и вернуть текст ответа (до 1 МБ). Внешние данные недоверенные.",
            json!({"type":"object","properties":{
                "url":{"type":"string"},
                "method":{"type":"string","enum":["GET","POST"],"default":"GET"},
                "headers":{"type":"object"},
                "body":{"type":"string"},
                "max_bytes":{"type":"integer","default":300000}
            },"required":["url"]}),
            ToolPermission::ApprovalRequired,
        )
    }
    async fn execute(&self, ctx: &ToolContext, args: Value) -> Result<ToolOutput> {
        let url = args.get("url").and_then(|v| v.as_str()).ok_or_else(|| HarnessError::InvalidInput("url is required".into()))?;
        if !(url.starts_with("http://") || url.starts_with("https://")) {
            return Err(HarnessError::InvalidInput("only http(s) URLs are allowed".into()));
        }
        let method = args.get("method").and_then(|v| v.as_str()).unwrap_or("GET");
        let client = reqwest::Client::builder()
            .user_agent("DaVinchiPredatorHarness/0.1")
            .timeout(Duration::from_secs(45))
            .redirect(reqwest::redirect::Policy::limited(5))
            .build()?;
        let mut req = if method == "POST" { client.post(url) } else { client.get(url) };
        if let Some(headers) = args.get("headers").and_then(|v| v.as_object()) {
            for (k, v) in headers {
                if let Some(v) = v.as_str() {
                    req = req.header(k, v);
                }
            }
        }
        if let Some(body) = args.get("body").and_then(|v| v.as_str()) {
            req = req.body(body.to_string());
        }
        let resp = req.send().await?;
        let status = resp.status();
        let bytes = resp.bytes().await?;
        let max = args.get("max_bytes").and_then(|v| v.as_u64()).unwrap_or(300_000).min(1_000_000) as usize;
        let text = String::from_utf8_lossy(&bytes[..bytes.len().min(max)]).to_string();
        Ok(ToolOutput {
            content: format!("HTTP {}\nURL: {}\n---\n{}", status, url, text),
            is_error: !status.is_success(),
            data: Some(json!({"status": status.as_u16(), "bytes": bytes.len()})),
        })
    }
}

pub struct MemorySearch;
#[async_trait]
impl Tool for MemorySearch {
    fn def(&self) -> ToolDef {
        def(
            "memory_search",
            "Найти релевантные записи долговременной памяти (полнотекстовый + семантический поиск).",
            json!({"type":"object","properties":{
                "query":{"type":"string"},
                "limit":{"type":"integer","default":8}
            },"required":["query"]}),
            ToolPermission::ReadOnly,
        )
    }
    async fn execute(&self, ctx: &ToolContext, args: Value) -> Result<ToolOutput> {
        let query = args.get("query").and_then(|v| v.as_str()).ok_or_else(|| HarnessError::InvalidInput("query is required".into()))?;
        let limit = args.get("limit").and_then(|v| v.as_u64()).unwrap_or(8).min(30) as usize;
        let hits = ctx.memory.search(query, limit).await?;
        if hits.is_empty() {
            return Ok(ToolOutput::ok("В памяти ничего не найдено."));
        }
        let rows: Vec<Value> = hits.iter().map(|m| json!({
            "id": m.id, "kind": m.kind, "text": m.text, "source": m.source,
            "trust": m.trust.as_str(), "score": m.score, "updated_at": m.updated_at
        })).collect();
        Ok(ToolOutput::ok_json(json!(rows)))
    }
}

pub struct MemorySave;
#[async_trait]
impl Tool for MemorySave {
    fn def(&self) -> ToolDef {
        def(
            "memory_save",
            "Сохранить устойчивый факт в долговременную память. Секреты запрещены; по умолчанию trust=candidate.",
            json!({"type":"object","properties":{
                "kind":{"type":"string","enum":["profile","preference","person","project","routine","fact","episodic","semantic","procedural","session"]},
                "text":{"type":"string"},
                "source":{"type":"string","default":"agent"},
                "trust":{"type":"string","enum":["candidate","validated"],"default":"candidate"}
            },"required":["kind","text"]}),
            ToolPermission::WorkspaceWrite,
        )
    }
    async fn execute(&self, ctx: &ToolContext, args: Value) -> Result<ToolOutput> {
        let kind = args.get("kind").and_then(|v| v.as_str()).unwrap_or("fact");
        let text = args.get("text").and_then(|v| v.as_str()).ok_or_else(|| HarnessError::InvalidInput("text is required".into()))?;
        let source = args.get("source").and_then(|v| v.as_str()).unwrap_or("agent");
        let trust = match args.get("trust").and_then(|v| v.as_str()) {
            Some("validated") => crate::model::TrustLevel::Validated,
            _ => crate::model::TrustLevel::Candidate,
        };
        let rec = ctx.memory.save(kind, text, source, trust)?;
        Ok(ToolOutput::ok_json(json!({"id": rec.id, "trust": rec.trust.as_str(), "saved": true})))
    }
}

pub struct ClipboardRead;
#[async_trait]
impl Tool for ClipboardRead {
    fn def(&self) -> ToolDef {
        def("clipboard_read", "Прочитать текстовое содержимое буфера обмена.", json!({"type":"object","properties":{}}), ToolPermission::ReadOnly)
    }
    async fn execute(&self, _ctx: &ToolContext, _args: Value) -> Result<ToolOutput> {
        let text = crate::windows::clipboard_read()?;
        Ok(ToolOutput::ok(text))
    }
}

pub struct ClipboardWrite;
#[async_trait]
impl Tool for ClipboardWrite {
    fn def(&self) -> ToolDef {
        def("clipboard_write", "Записать текст в буфер обмена.", json!({"type":"object","properties":{"text":{"type":"string"}},"required":["text"]}), ToolPermission::ApprovalRequired)
    }
    async fn execute(&self, _ctx: &ToolContext, args: Value) -> Result<ToolOutput> {
        let text = args.get("text").and_then(|v| v.as_str()).ok_or_else(|| HarnessError::InvalidInput("text is required".into()))?;
        crate::windows::clipboard_write(text)?;
        Ok(ToolOutput::ok(format!("В буфер обмена записано {} символов.", text.chars().count())))
    }
}

pub struct Screenshot;
#[async_trait]
impl Tool for Screenshot {
    fn def(&self) -> ToolDef {
        def("screenshot", "Сделать снимок экрана и сохранить PNG в workspace/screenshots.", json!({"type":"object","properties":{"path":{"type":"string"}}}), ToolPermission::ApprovalRequired)
    }
    async fn execute(&self, ctx: &ToolContext, args: Value) -> Result<ToolOutput> {
        let rel = args.get("path").and_then(|v| v.as_str()).map(str::to_string).unwrap_or_else(|| {
            format!("screenshots/screen-{}.png", chrono::Utc::now().format("%Y%m%d-%H%M%S"))
        });
        let path = resolve_path(ctx, &rel)?;
        crate::windows::screenshot(&path).await?;
        Ok(ToolOutput::ok_json(json!({"path": path, "bytes": std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0)})))
    }
}

pub struct WindowsList;
#[async_trait]
impl Tool for WindowsList {
    fn def(&self) -> ToolDef {
        def("windows_list", "Список видимых окон Windows (заголовок, hwnd, pid).", json!({"type":"object","properties":{}}), ToolPermission::ReadOnly)
    }
    async fn execute(&self, _ctx: &ToolContext, _args: Value) -> Result<ToolOutput> {
        Ok(ToolOutput::ok_json(json!(crate::windows::list_windows()?)))
    }
}

pub struct UiTree;
#[async_trait]
impl Tool for UiTree {
    fn def(&self) -> ToolDef {
        def("ui_tree", "Дерево UI Automation активного окна (до указанной глубины).", json!({"type":"object","properties":{"max_depth":{"type":"integer","default":3}}}), ToolPermission::ReadOnly)
    }
    async fn execute(&self, _ctx: &ToolContext, args: Value) -> Result<ToolOutput> {
        let depth = args.get("max_depth").and_then(|v| v.as_u64()).unwrap_or(3).min(8) as u32;
        Ok(ToolOutput::ok_json(crate::windows::ui_tree(depth).await?))
    }
}


fn uia_selector(args: &Value) -> Value {
    json!({
        "window": args.get("window").cloned().unwrap_or(Value::Null),
        "title": args.get("title").cloned().unwrap_or(Value::Null),
        "name": args.get("name").cloned().unwrap_or(Value::Null),
        "automation_id": args.get("automation_id").cloned().unwrap_or(Value::Null),
        "control_type": args.get("control_type").cloned().unwrap_or(Value::Null),
        "class_name": args.get("class_name").cloned().unwrap_or(Value::Null),
        "contains": args.get("contains").and_then(|v| v.as_bool()).unwrap_or(false),
        "limit": args.get("limit").and_then(|v| v.as_u64()).unwrap_or(20),
    })
}

fn uia_selector_schema() -> Value {
    json!({
        "window": {"type":"string","description":"HWND в hex из windows_list; без него берётся окно по title или активное"},
        "title": {"type":"string","description":"Подстрока заголовка окна"},
        "name": {"type":"string","description":"Имя элемента (Name)"},
        "automation_id": {"type":"string","description":"AutomationId элемента"},
        "control_type": {"type":"string","description":"button, edit, text, menuitem, checkbox, combobox, listitem, tabitem, window, pane, document..."},
        "class_name": {"type":"string","description":"Класс элемента"},
        "contains": {"type":"boolean","default":false,"description":"Искать name по подстроке, а не по точному совпадению"},
        "limit": {"type":"integer","default":20}
    })
}

pub struct UiFind;
#[async_trait]
impl Tool for UiFind {
    fn def(&self) -> ToolDef {
        def(
            "ui_find",
            "Найти элементы интерфейса в окне через UI Automation и вернуть их свойства и доступные действия. Это основной способ «увидеть» окно без скриншотов.",
            json!({"type":"object","properties": uia_selector_schema()}),
            ToolPermission::ReadOnly,
        )
    }
    async fn execute(&self, _ctx: &ToolContext, args: Value) -> Result<ToolOutput> {
        Ok(ToolOutput::ok_json(crate::windows::ui_find(uia_selector(&args)).await?))
    }
}

pub struct UiRead;
#[async_trait]
impl Tool for UiRead {
    fn def(&self) -> ToolDef {
        def(
            "ui_read",
            "Прочитать текст первого подходящего элемента: содержимое документа/поля или его имя.",
            json!({"type":"object","properties": uia_selector_schema()}),
            ToolPermission::ReadOnly,
        )
    }
    async fn execute(&self, _ctx: &ToolContext, args: Value) -> Result<ToolOutput> {
        Ok(ToolOutput::ok_json(crate::windows::ui_read(uia_selector(&args)).await?))
    }
}

pub struct UiClick;
#[async_trait]
impl Tool for UiClick {
    fn def(&self) -> ToolDef {
        let mut schema = uia_selector_schema();
        schema["action"] = json!({
            "type":"string",
            "enum":["invoke","toggle","select","expand","collapse","focus","click"],
            "default":"invoke",
            "description":"Что сделать с элементом. click — клик мышью по центру, если нет Invoke"
        });
        def(
            "ui_click",
            "Нажать элемент окна: invoke/toggle/select/expand/collapse/focus, либо клик по его области.",
            json!({"type":"object","properties": schema}),
            ToolPermission::ApprovalRequired,
        )
    }
    async fn execute(&self, _ctx: &ToolContext, args: Value) -> Result<ToolOutput> {
        let mut params = uia_selector(&args);
        params["action"] = args.get("action").cloned().unwrap_or_else(|| json!("invoke"));
        Ok(ToolOutput::ok_json(crate::windows::ui_click(params).await?))
    }
}

pub struct UiType;
#[async_trait]
impl Tool for UiType {
    fn def(&self) -> ToolDef {
        let mut schema = uia_selector_schema();
        schema["text"] = json!({"type":"string","description":"Текст для ввода"});
        def(
            "ui_type",
            "Ввести текст в поле: через ValuePattern, а если поле его не поддерживает — через эмуляцию клавиатуры.",
            json!({"type":"object","properties": schema, "required":["text"]}),
            ToolPermission::ApprovalRequired,
        )
    }
    async fn execute(&self, _ctx: &ToolContext, args: Value) -> Result<ToolOutput> {
        let text = args.get("text").and_then(|v| v.as_str()).ok_or_else(|| HarnessError::InvalidInput("text is required".into()))?;
        let mut params = uia_selector(&args);
        params["text"] = json!(text);
        params["text_sendkeys"] = json!(crate::windows::escape_sendkeys(text));
        Ok(ToolOutput::ok_json(crate::windows::ui_type(params).await?))
    }
}

pub struct UiKeys;
#[async_trait]
impl Tool for UiKeys {
    fn def(&self) -> ToolDef {
        def(
            "ui_keys",
            "Отправить сочетание клавиш в окно (синтаксис SendKeys: {ENTER}, {TAB}, ^s, %{F4}). Сначала активирует окно.",
            json!({"type":"object","properties":{
                "window":{"type":"string","description":"HWND в hex"},
                "title":{"type":"string","description":"Подстрока заголовка окна"},
                "keys":{"type":"string","description":"SendKeys-строка, например ^s или {ENTER}"}
            },"required":["keys"]}),
            ToolPermission::ApprovalRequired,
        )
    }
    async fn execute(&self, _ctx: &ToolContext, args: Value) -> Result<ToolOutput> {
        let keys = args.get("keys").and_then(|v| v.as_str()).ok_or_else(|| HarnessError::InvalidInput("keys is required".into()))?;
        let params = json!({
            "window": args.get("window").cloned().unwrap_or(Value::Null),
            "title": args.get("title").cloned().unwrap_or(Value::Null),
            "keys": keys,
        });
        Ok(ToolOutput::ok_json(crate::windows::ui_keys(params).await?))
    }
}

pub struct WindowActivate;
#[async_trait]
impl Tool for WindowActivate {
    fn def(&self) -> ToolDef {
        def(
            "window_activate",
            "Вывести окно на передний план по HWND или подстроке заголовка.",
            json!({"type":"object","properties":{
                "window":{"type":"string","description":"HWND в hex"},
                "title":{"type":"string","description":"Подстрока заголовка окна"}
            }}),
            ToolPermission::ApprovalRequired,
        )
    }
    async fn execute(&self, _ctx: &ToolContext, args: Value) -> Result<ToolOutput> {
        let params = json!({
            "window": args.get("window").cloned().unwrap_or(Value::Null),
            "title": args.get("title").cloned().unwrap_or(Value::Null),
        });
        Ok(ToolOutput::ok_json(crate::windows::window_activate(params).await?))
    }
}

pub struct WindowClose;
#[async_trait]
impl Tool for WindowClose {
    fn def(&self) -> ToolDef {
        def(
            "window_close",
            "Закрыть окно через WindowPattern (как нажатие «Закрыть»).",
            json!({"type":"object","properties":{
                "window":{"type":"string","description":"HWND в hex"},
                "title":{"type":"string","description":"Подстрока заголовка окна"}
            }}),
            ToolPermission::ApprovalRequired,
        )
    }
    async fn execute(&self, _ctx: &ToolContext, args: Value) -> Result<ToolOutput> {
        let params = json!({
            "window": args.get("window").cloned().unwrap_or(Value::Null),
            "title": args.get("title").cloned().unwrap_or(Value::Null),
        });
        Ok(ToolOutput::ok_json(crate::windows::window_close(params).await?))
    }
}

pub struct UiWait;
#[async_trait]
impl Tool for UiWait {
    fn def(&self) -> ToolDef {
        let mut schema = uia_selector_schema();
        schema["timeout_ms"] = json!({"type":"integer","default":10000,"description":"Сколько ждать появления элемента"});
        def(
            "ui_wait",
            "Дождаться появления элемента в окне (опрос UI Automation). Возвращает найденный элемент.",
            json!({"type":"object","properties": schema}),
            ToolPermission::ReadOnly,
        )
    }
    async fn execute(&self, _ctx: &ToolContext, args: Value) -> Result<ToolOutput> {
        let timeout = args.get("timeout_ms").and_then(|v| v.as_u64()).unwrap_or(10_000).min(120_000);
        let deadline = std::time::Instant::now() + Duration::from_millis(timeout);
        let selector = uia_selector(&args);
        loop {
            if let Ok(value) = crate::windows::ui_find(selector.clone()).await {
                if value.get("count").and_then(|c| c.as_u64()).unwrap_or(0) > 0 {
                    return Ok(ToolOutput::ok_json(value));
                }
            }
            if std::time::Instant::now() >= deadline {
                return Err(HarnessError::Tool(format!("элемент не появился за {timeout} мс")));
            }
            tokio::time::sleep(Duration::from_millis(350)).await;
        }
    }
}


pub struct BatchTools;
#[async_trait]
impl Tool for BatchTools {
    fn def(&self) -> ToolDef {
        def(
            "batch_tools",
            "Выполнить несколько инструментов за один вызов (параллельно) и получить краткую сводку. \
             Разрешены только READ_ONLY инструменты; длинный вывод усекается, полный текст доступен через отдельный вызов.",
            json!({
                "type":"object",
                "properties":{
                    "calls":{
                        "type":"array",
                        "minItems":1,
                        "maxItems":16,
                        "items":{
                            "type":"object",
                            "properties":{"name":{"type":"string"},"arguments":{"type":"object"}},
                            "required":["name"]
                        }
                    },
                    "max_output_chars":{"type":"integer"}
                },
                "required":["calls"]
            }),
            ToolPermission::ReadOnly,
        )
    }
    async fn execute(&self, ctx: &ToolContext, args: Value) -> Result<ToolOutput> {
        let calls = args.get("calls").and_then(|v| v.as_array()).cloned().unwrap_or_default();
        if calls.is_empty() {
            return Err(HarnessError::InvalidInput("calls is empty".into()));
        }
        if calls.len() > 16 {
            return Err(HarnessError::InvalidInput("too many calls: 16 is the limit".into()));
        }
        let max_chars = args
            .get("max_output_chars")
            .and_then(|v| v.as_u64())
            .unwrap_or(400)
            .clamp(80, 4_000) as usize;
        let registry = ctx
            .registry
            .clone()
            .ok_or_else(|| HarnessError::Tool("batch_tools is not available here".into()))?;

        let mut jobs = Vec::new();
        for call in &calls {
            let name = call.get("name").and_then(|v| v.as_str()).unwrap_or_default().trim().to_string();
            if name.is_empty() {
                return Err(HarnessError::InvalidInput("call name is required".into()));
            }
            if name == "batch_tools" {
                return Err(HarnessError::InvalidInput("batch_tools cannot call itself".into()));
            }
            let tool = registry
                .get(&name)
                .ok_or_else(|| HarnessError::InvalidInput(format!("unknown tool {name}")))?;
            if tool.def().permission != ToolPermission::ReadOnly {
                return Err(HarnessError::InvalidInput(format!(
                    "{name} changes state; batch_tools runs READ_ONLY tools only"
                )));
            }
            let call_args = call.get("arguments").cloned().unwrap_or_else(|| json!({}));
            jobs.push((name, tool, call_args));
        }

        let started = std::time::Instant::now();
        let futures = jobs.into_iter().map(|(name, tool, call_args)| {
            let ctx = ctx.clone();
            async move {
                let t0 = std::time::Instant::now();
                let result = tool.execute(&ctx, call_args).await;
                (name, result, t0.elapsed().as_millis() as u64)
            }
        });
        let results = futures_util::future::join_all(futures).await;

        let mut items = Vec::new();
        let mut ok = 0usize;
        for (name, result, ms) in results {
            match result {
                Ok(out) => {
                    if !out.is_error {
                        ok += 1;
                    }
                    items.push(json!({
                        "tool": name,
                        "ok": !out.is_error,
                        "ms": ms,
                        "chars": out.content.chars().count(),
                        "preview": preview_chars(&out.content, max_chars),
                    }));
                }
                Err(e) => items.push(json!({"tool": name, "ok": false, "ms": ms, "error": e.to_string()})),
            }
        }
        Ok(ToolOutput::ok_json(json!({
            "calls": items.len(),
            "ok": ok,
            "elapsed_ms": started.elapsed().as_millis() as u64,
            "results": items,
        })))
    }
}

fn preview_chars(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    text.chars().take(max).collect::<String>() + "…"
}

pub struct SkillList;
#[async_trait]
impl Tool for SkillList {
    fn def(&self) -> ToolDef {
        def(
            "skill_list",
            "Каталог навыков (скиллов): встроенные, пользовательские и проектные. Только имя и описание.",
            json!({"type":"object","properties":{}}),
            ToolPermission::ReadOnly,
        )
    }
    async fn execute(&self, ctx: &ToolContext, _args: Value) -> Result<ToolOutput> {
        let entries = ctx.skills.list();
        Ok(ToolOutput::ok_json(json!({
            "count": entries.len(),
            "skills": entries
                .iter()
                .map(|s| json!({
                    "name": s.name,
                    "description": s.description,
                    "source": s.source,
                    "path": s.path,
                    "disable_model_invocation": s.disable_model_invocation,
                }))
                .collect::<Vec<_>>()
        })))
    }
}

pub struct SkillRead;
#[async_trait]
impl Tool for SkillRead {
    fn def(&self) -> ToolDef {
        def(
            "skill_read",
            "Прочитать навык целиком по имени (см. skill_list или skill_search). Следуй шагам и чеклисту из него.",
            json!({"type":"object","properties":{"name":{"type":"string"}},"required":["name"]}),
            ToolPermission::ReadOnly,
        )
    }
    async fn execute(&self, ctx: &ToolContext, args: Value) -> Result<ToolOutput> {
        let name = args.get("name").and_then(|v| v.as_str()).unwrap_or_default();
        match ctx.skills.read(name) {
            Some((body, path)) => Ok(ToolOutput::ok(format!("[{path}]\n{body}"))),
            None => {
                let available: Vec<String> = ctx.skills.list().iter().take(20).map(|s| s.name.clone()).collect();
                Err(HarnessError::InvalidInput(format!(
                    "unknown skill {name}; available: {}",
                    available.join(", ")
                )))
            }
        }
    }
}

pub struct SkillSearch;
#[async_trait]
impl Tool for SkillSearch {
    fn def(&self) -> ToolDef {
        def(
            "skill_search",
            "Найти навык по запросу, когда каталог большой. Возвращает имя и описание лучших совпадений.",
            json!({"type":"object","properties":{"query":{"type":"string"},"limit":{"type":"integer"}},"required":["query"]}),
            ToolPermission::ReadOnly,
        )
    }
    async fn execute(&self, ctx: &ToolContext, args: Value) -> Result<ToolOutput> {
        let query = args.get("query").and_then(|v| v.as_str()).unwrap_or_default();
        let limit = args.get("limit").and_then(|v| v.as_u64()).unwrap_or(8).min(50) as usize;
        let hits = ctx.skills.search(query, limit);
        Ok(ToolOutput::ok_json(json!({
            "count": hits.len(),
            "skills": hits
                .iter()
                .map(|s| json!({"name": s.name, "description": s.description, "source": s.source}))
                .collect::<Vec<_>>()
        })))
    }
}

pub struct AppOpen;
#[async_trait]
impl Tool for AppOpen {
    fn def(&self) -> ToolDef {
        def("app_open", "Открыть приложение, документ или URL через оболочку Windows.", json!({"type":"object","properties":{"target":{"type":"string"},"args":{"type":"string"}},"required":["target"]}), ToolPermission::ApprovalRequired)
    }
    async fn execute(&self, _ctx: &ToolContext, args: Value) -> Result<ToolOutput> {
        let target = args.get("target").and_then(|v| v.as_str()).ok_or_else(|| HarnessError::InvalidInput("target is required".into()))?;
        let a = args.get("args").and_then(|v| v.as_str());
        crate::windows::open_app(target, a).await?;
        Ok(ToolOutput::ok(format!("Запущено: {target}")))
    }
}

pub struct SystemNotify;
#[async_trait]
impl Tool for SystemNotify {
    fn def(&self) -> ToolDef {
        def("system_notify", "Показать системное уведомление Windows.", json!({"type":"object","properties":{"title":{"type":"string"},"message":{"type":"string"}},"required":["title","message"]}), ToolPermission::ApprovalRequired)
    }
    async fn execute(&self, ctx: &ToolContext, args: Value) -> Result<ToolOutput> {
        let title = args.get("title").and_then(|v| v.as_str()).unwrap_or("DaVinchi Predator Harness");
        let message = args.get("message").and_then(|v| v.as_str()).unwrap_or("");
        ctx.events.publish("system.notify", ctx.task_id.clone(), ctx.session_id.clone(), json!({"title": title, "message": message}));
        crate::windows::notify(title, message).await?;
        Ok(ToolOutput::ok("Уведомление отправлено."))
    }
}

pub struct SystemInfo;
#[async_trait]
impl Tool for SystemInfo {
    fn def(&self) -> ToolDef {
        def("system_info", "Сведения о Windows, CPU, RAM и GPU (nvidia-smi).", json!({"type":"object","properties":{}}), ToolPermission::ReadOnly)
    }
    async fn execute(&self, _ctx: &ToolContext, _args: Value) -> Result<ToolOutput> {
        let info = json!({
            "os": std::env::consts::OS,
            "arch": std::env::consts::ARCH,
            "cpus": std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1),
            "memory": crate::windows::memory_status().await,
            "gpu": crate::windows::gpu_status().await,
            "version": crate::VERSION,
        });
        Ok(ToolOutput::ok_json(info))
    }
}

pub struct Delegate;
#[async_trait]
impl Tool for Delegate {
    fn def(&self) -> ToolDef {
        def(
            "delegate",
            "Делегировать независимую подзадачу профильному агенту. Родитель сохраняет контроль; права ребёнка не шире родителя.",
            json!({"type":"object","properties":{
                "agent_id":{"type":"string","enum":["planner","developer","researcher","reviewer","memory","worker"]},
                "goal":{"type":"string"},
                "max_iterations":{"type":"integer"}
            },"required":["agent_id","goal"]}),
            ToolPermission::ReadOnly,
        )
    }
    async fn execute(&self, _ctx: &ToolContext, _args: Value) -> Result<ToolOutput> {
        Err(HarnessError::Tool("delegate is executed by the orchestrator runtime".into()))
    }
}

/// Windows PowerShell serializes errors/progress on redirected stderr as
/// CLIXML ("#< CLIXML ..."). Show a human-readable error instead of raw XML.
fn clean_powershell_stream(raw: &str) -> String {
    let raw = raw.replace(PS_PREAMBLE, "");
    if !raw.contains("#< CLIXML") {
        return raw;
    }
    let marker = "<S S=\"Error\">";
    let mut errors = Vec::new();
    let mut rest: &str = &raw;
    while let Some(start) = rest.find(marker) {
        let after = &rest[start + marker.len()..];
        let Some(end) = after.find("</S>") else { break };
        errors.push(decode_clixml_text(&after[..end]));
        rest = &after[end + 4..];
    }
    if errors.is_empty() {
        return "PowerShell diagnostics were suppressed (CLIXML).".into();
    }
    errors.join("\n")
}

/// PowerShell echoes the whole encoded statement in some error records. Drop
/// the technical preamble up to the user's command so the tool card stays
/// readable (and wrapped lines do not defeat an exact string replace).
fn strip_powershell_prefix(text: &str, command: &str) -> String {
    let trimmed = text.trim_start();
    if trimmed.starts_with("$ProgressPreference") {
        if let Some(pos) = text.find(command) {
            return text[pos..].to_string();
        }
    }
    text.to_string()
}

fn decode_clixml_text(text: &str) -> String {
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
        .replace("_x000D_", "\r")
        .replace("_x000A_", "\n")
        .replace("_x0009_", "\t")
}

fn truncate(s: &str, max: usize) -> String {
    if s.len() <= max {
        s.into()
    } else {
        let mut end = max;
        while !s.is_char_boundary(end) && end > 0 {
            end -= 1;
        }
        format!("{}…[обрезано {} байт]", &s[..end], s.len() - end)
    }
}

#[cfg(test)]
mod batch_tests {
    use super::*;
    use crate::config::AppConfig;
    use crate::events::EventBus;
    use crate::memory::MemoryManager;
    use crate::permissions::PermissionManager;
    use crate::store::Store;
    use std::sync::Arc;

    fn ctx() -> ToolContext {
        let store = Store::open_in_memory().unwrap();
        let mut cfg = AppConfig::default();
        let workspace = std::env::temp_dir();
        cfg.workspace_root = workspace.to_string_lossy().to_string();
        cfg.permissions.allowed_roots = vec![cfg.workspace_root.clone()];
        ToolContext {
            workspace,
            config: cfg.clone(),
            task_id: None,
            agent_id: None,
            session_id: None,
            store: store.clone(),
            events: EventBus::default(),
            permissions: PermissionManager::new(cfg.permissions.clone()),
            memory: Arc::new(MemoryManager::new(store)),
            skills: Arc::new(crate::skills::SkillRegistry::new()),
            registry: Some(ToolRegistry::with_builtins()),
        }
    }

    #[tokio::test]
    async fn batch_runs_read_only_tools() {
        let c = ctx();
        let out = BatchTools
            .execute(
                &c,
                json!({"calls":[
                    {"name":"fs_list","arguments":{"path": std::env::temp_dir().to_string_lossy()}},
                    {"name":"skill_list","arguments":{}}
                ]}),
            )
            .await
            .unwrap();
        let v: serde_json::Value = serde_json::from_str(&out.content).unwrap();
        assert_eq!(v["calls"], 2);
        assert_eq!(v["ok"], 2);
    }

    #[tokio::test]
    async fn batch_rejects_state_changing_tools() {
        let c = ctx();
        let err = BatchTools
            .execute(&c, json!({"calls":[{"name":"fs_write","arguments":{"path":"x","content":"y"}}]}))
            .await
            .unwrap_err();
        assert!(err.to_string().contains("READ_ONLY"), "{err}");
    }
}

#[allow(dead_code)]
fn hash(s: &str) -> String {
    let mut h = Sha256::new();
    h.update(s.as_bytes());
    format!("{:x}", h.finalize())
}
#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use crate::config::AppConfig;
    use crate::events::EventBus;
    use crate::memory::MemoryManager;
    use crate::permissions::PermissionManager;
    use crate::store::Store;

    #[tokio::test]
    async fn shell_run_returns_utf8_cyrillic() {
        let store = Store::open_in_memory().unwrap();
        let cfg = AppConfig::default();
        let ctx = ToolContext {
            workspace: std::env::temp_dir(),
            config: cfg.clone(),
            task_id: None,
            agent_id: None,
            session_id: None,
            store: store.clone(),
            events: EventBus::default(),
            permissions: PermissionManager::new(cfg.permissions.clone()),
            memory: Arc::new(MemoryManager::new(store)),
            skills: Arc::new(crate::skills::SkillRegistry::new()),
            registry: None,
        };
        let out = ShellRun
            .execute(
                &ctx,
                json!({"command": "Write-Output 'Привет, мир'", "timeout_secs": 30}),
            )
            .await
            .unwrap();
        assert!(out.content.contains("Привет, мир"), "{}", out.content);
        assert!(!out.content.contains('�'), "{}", out.content);

        let native = ShellRun
            .execute(
                &ctx,
                json!({"command": "cmd /c echo Привет", "timeout_secs": 30}),
            )
            .await
            .unwrap();
        assert!(native.content.contains("Привет"), "{}", native.content);
        assert!(!native.content.contains('�'), "{}", native.content);

        let err = ShellRun
            .execute(
                &ctx,
                json!({"command": "Write-Error 'Тестовая ошибка'", "timeout_secs": 30}),
            )
            .await
            .unwrap();
        assert!(!err.content.contains("#< CLIXML"), "{}", err.content);
        assert!(!err.content.contains("$ProgressPreference"), "{}", err.content);
        assert!(err.content.contains("Тестовая ошибка"), "{}", err.content);
    }

    #[test]
    fn clixml_error_is_decoded() {
        let raw = "#< CLIXML\r\n<Objs><S S=\"Error\">Ошибка_x000D__x000A_</S></Objs>";
        let clean = clean_powershell_stream(raw);
        assert!(!clean.contains("CLIXML"), "{}", clean);
        assert!(clean.contains("Ошибка"), "{}", clean);
    }
}
