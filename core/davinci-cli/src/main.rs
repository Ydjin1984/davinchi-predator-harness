use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand};
use davinci_core::agent_runtime::Runtime;
use davinci_core::config::AppConfig;
use davinci_core::model::{now, TaskStatus};
use davinci_core::store::Store;
use serde_json::Value;
use std::path::PathBuf;
use std::time::Duration;

#[derive(Parser)]
#[command(name = "davinci", version, about = "DaVinchi Predator Harness native Windows AI harness")]
struct Cli {
    #[arg(long, global = true)]
    config: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Start the local API runtime
    Serve,
    /// Send one message and stream the answer
    Chat {
        message: String,
        #[arg(long)]
        session: Option<String>,
        #[arg(long, default_value = "orchestrator")]
        agent: String,
    },
    /// Inspect and control tasks
    Task {
        #[command(subcommand)]
        cmd: TaskCmd,
    },
    /// Check providers, GPU, voice and storage
    Doctor,
    /// Print the resolved configuration path
    ConfigPath,
    /// Provider operations
    Provider {
        #[command(subcommand)]
        cmd: ProviderCmd,
    },
    /// Memory operations
    Memory {
        #[command(subcommand)]
        cmd: MemoryCmd,
    },
    /// Transcribe a WAV file through the configured voice engine
    Transcribe { file: PathBuf, #[arg(long)] language: Option<String> },
}

#[derive(Subcommand)]
enum TaskCmd {
    List,
    Show { id: String },
    Cancel { id: String },
    Pause { id: String },
    Resume { id: String },
}

#[derive(Subcommand)]
enum ProviderCmd {
    List,
    Test { id: String },
}

#[derive(Subcommand)]
enum MemoryCmd {
    Search { query: String },
    List,
}

fn config_path(cli: &Cli) -> PathBuf {
    cli.config.clone().unwrap_or_else(AppConfig::config_path)
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    let path = config_path(&cli);
    // Logging is configured before any command runs, but ConfigPath must not
    // create a config file as a side effect.
    let log_cfg = match &cli.command {
        Command::ConfigPath => AppConfig::default(),
        _ => AppConfig::load_or_default(&path).unwrap_or_else(|e| {
            eprintln!("cannot load config for logging: {e}");
            AppConfig::default()
        }),
    };
    let _ = davinci_core::logging::init(&log_cfg);
    match cli.command {
        Command::Serve => davinci_api::serve(path).await,
        Command::ConfigPath => {
            println!("{}", path.display());
            Ok(())
        }
        Command::Chat { message, session, agent } => chat(path, message, session, agent).await,
        Command::Task { cmd } => task_cmd(path, cmd).await,
        Command::Doctor => doctor(path).await,
        Command::Provider { cmd } => provider_cmd(path, cmd).await,
        Command::Memory { cmd } => memory_cmd(path, cmd).await,
        Command::Transcribe { file, language } => {
            let cfg = AppConfig::load_or_default(&path)?;
            let mut voice = cfg.voice.clone();
            if let Some(l) = language { voice.language = l; }
            let engine = davinci_core::voice::VoiceEngine::new(voice);
            let text = engine.transcribe_file(&file).await?;
            println!("{text}");
            Ok(())
        }
    }
}

async fn chat(path: PathBuf, message: String, session: Option<String>, agent: String) -> Result<()> {
    let runtime = Runtime::new(path).await?;
    let mut rx = runtime.events.subscribe();
    let task = runtime.start_task(session, &agent, &message).await?;
    println!("task: {}  session: {}", task.id, task.session_id);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3600);
    loop {
        tokio::select! {
            _ = tokio::time::sleep_until(deadline) => {
                println!("\n[timeout]");
                break;
            }
            ev = rx.recv() => {
                match ev {
                    Ok(ev) if ev.task_id.as_deref() == Some(task.id.as_str()) => {
                        match ev.kind.as_str() {
                            "message.delta" => {
                                if let Some(d) = ev.data.get("delta").and_then(|d| d.as_str()) {
                                    print!("{d}");
                                    use std::io::Write;
                                    std::io::stdout().flush().ok();
                                }
                            }
                            "tool.started" => {
                                println!("\n[tool] {}", ev.data.get("tool").and_then(|t| t.as_str()).unwrap_or("?"));
                            }
                            "approval.requested" => {
                                println!("\n[approval required] {}", ev.data);
                            }
                            "task.completed" | "task.failed" | "task.blocked" | "task.cancelled" => {
                                println!("\n[{}]", ev.kind);
                                break;
                            }
                            "task.status" => {
                                if let Some(s) = ev.data.get("status").and_then(|s| s.as_str()) {
                                    eprintln!("[status] {s}");
                                }
                            }
                            _ => {}
                        }
                    }
                    Ok(_) => {}
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) => eprintln!("[events lagged {n}]"),
                    Err(_) => break,
                }
            }
        }
    }
    if let Some(t) = runtime.store.get_task(&task.id)? {
        println!("\nstatus: {}  tokens: {}/{}", t.status.as_str(), t.input_tokens, t.output_tokens);
        if let Some(reason) = t.blocked_reason { println!("blocked: {reason}"); }
        if let Some(err) = t.error { println!("error: {err}"); }
    }
    Ok(())
}

async fn task_cmd(path: PathBuf, cmd: TaskCmd) -> Result<()> {
    let cfg = AppConfig::load_or_default(&path)?;
    let store = Store::open(&PathBuf::from(&cfg.data_dir).join("davinci.sqlite3"))?;
    match cmd {
        TaskCmd::List => {
            for t in store.list_tasks(100)? {
                println!("{}  {:<16}  {:<12}  {}", t.id, t.status.as_str(), t.agent_id, t.goal.chars().take(80).collect::<String>());
            }
        }
        TaskCmd::Show { id } => {
            let t = store.get_task(&id)?.context("task not found")?;
            println!("{}", serde_json::to_string_pretty(&t)?);
            for m in store.messages_for_task(&id)? {
                println!("--- {:?} ---\n{}", m.role, m.content);
            }
        }
        TaskCmd::Cancel { id } => cancel(&cfg, &store, &id).await?,
        TaskCmd::Pause { id } => pause(&cfg, &id).await?,
        TaskCmd::Resume { id } => resume(&cfg, &id).await?,
    }
    Ok(())
}

/// Result of one call to the runtime's local HTTP API.
enum ApiOutcome {
    /// 2xx, with the parsed body (or `Null` when the body is not JSON).
    Ok(Value),
    /// The runtime answered with a refusal; the status code and body are the
    /// server's own words, so the CLI never invents a different reason.
    Http(u16, String),
    /// Nothing answered: no runtime owns the agent loop right now.
    Unreachable(String),
}

/// Minimal client for the loopback API.
///
/// Task control has to happen inside the process that runs the agent loop: a
/// `RunControl` (the cancel token and the pause flag) lives in its in-memory
/// map and is not visible to another process. Building a second `Runtime` here
/// instead would be actively harmful, because `Runtime::new` runs recovery and
/// would rewrite every active task of the live instance as PAUSED.
struct ApiClient {
    base: String,
    token: String,
}

impl ApiClient {
    fn from_config(cfg: &AppConfig) -> Self {
        Self { base: format!("http://{}:{}", cfg.api.host, cfg.api.port), token: cfg.api.token.clone() }
    }

    async fn post(&self, path: &str) -> ApiOutcome {
        let client = match reqwest::Client::builder().timeout(Duration::from_secs(30)).build() {
            Ok(c) => c,
            Err(e) => return ApiOutcome::Unreachable(e.to_string()),
        };
        let response = client
            .post(format!("{}{}", self.base, path))
            .header("x-davinci-token", &self.token)
            // The control endpoints take no arguments, but the API expects a
            // JSON content type on writes.
            .json(&serde_json::json!({}))
            .send()
            .await;
        let response = match response {
            Ok(r) => r,
            Err(e) => return ApiOutcome::Unreachable(short(&e.to_string())),
        };
        let status = response.status();
        let body = response.text().await.unwrap_or_default();
        if status.is_success() {
            ApiOutcome::Ok(serde_json::from_str(&body).unwrap_or(Value::Null))
        } else {
            ApiOutcome::Http(status.as_u16(), short(body.trim()))
        }
    }
}

/// Percent-encodes one path segment so an id can never escape its route.
///
/// Only `A-Z a-z 0-9 - _` survive verbatim: `.` is deliberately encoded too,
/// otherwise an id like `..` would be collapsed into a dot-segment by the URL
/// normalisation that every HTTP client performs before the request is sent.
fn path_segment(id: &str) -> String {
    let mut out = String::with_capacity(id.len());
    for b in id.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

async fn cancel(cfg: &AppConfig, store: &Store, id: &str) -> Result<()> {
    let api = ApiClient::from_config(cfg);
    match api.post(&format!("/api/tasks/{}/cancel", path_segment(id))).await {
        ApiOutcome::Ok(v) => {
            let controlled = v.get("running_control_found").and_then(|b| b.as_bool()).unwrap_or(false);
            if controlled {
                println!("cancel requested: {id} (the runtime stops the running task)");
            } else {
                println!("cancel recorded: {id} (the task was not running)");
            }
        }
        ApiOutcome::Http(404, _) => bail!("task not found: {id}"),
        ApiOutcome::Http(code, body) => bail!("runtime refused to cancel {id} (HTTP {code}): {body}"),
        ApiOutcome::Unreachable(why) => {
            // No runtime owns the task, so a non-terminal row is stale state
            // left over from a previous run. Closing it in the database is the
            // intended meaning of `task cancel` in that situation.
            let closed = cancel_stale(store, id)?;
            if closed {
                println!("runtime unreachable ({why}); marked stale task {id} as CANCELLED");
            } else {
                println!("task {id} was already finished; nothing to cancel");
            }
        }
    }
    Ok(())
}

async fn pause(cfg: &AppConfig, id: &str) -> Result<()> {
    let api = ApiClient::from_config(cfg);
    match api.post(&format!("/api/tasks/{}/pause", path_segment(id))).await {
        ApiOutcome::Ok(_) => println!("paused: {id}"),
        ApiOutcome::Http(409, _) => bail!("task {id} is not running: nothing to pause"),
        ApiOutcome::Http(404, _) => bail!("task not found: {id}"),
        ApiOutcome::Http(code, body) => bail!("runtime refused to pause {id} (HTTP {code}): {body}"),
        ApiOutcome::Unreachable(why) => bail!(
            "runtime API is unreachable ({why}); pause only works while the runtime owns the task — start `davinci serve` or the GUI"
        ),
    }
    Ok(())
}

async fn resume(cfg: &AppConfig, id: &str) -> Result<()> {
    let api = ApiClient::from_config(cfg);
    match api.post(&format!("/api/tasks/{}/resume", path_segment(id))).await {
        ApiOutcome::Ok(v) => {
            let status = v.get("status").and_then(|s| s.as_str()).unwrap_or("RUNNING");
            println!("resumed: {id} ({status})");
        }
        ApiOutcome::Http(404, _) => bail!("task not found: {id}"),
        ApiOutcome::Http(code, body) => bail!("cannot resume {id} (HTTP {code}): {body}"),
        ApiOutcome::Unreachable(why) => bail!(
            "runtime API is unreachable ({why}); a resumed task runs inside the process that owns the agent loop — \
             start `davinci serve` or the GUI, then retry. Starting it here would end with this command."
        ),
    }
    Ok(())
}

/// Marks a stale task (and its children) cancelled without building a `Runtime`.
///
/// Returns false when the task was already in a terminal state.
fn cancel_stale(store: &Store, id: &str) -> Result<bool> {
    let root = store.get_task(id)?.with_context(|| format!("task not found: {id}"))?;
    if root.status.is_terminal() {
        return Ok(false);
    }
    let tasks = store.list_tasks(1000)?;
    let mut stack = vec![id.to_string()];
    let mut closed = false;
    while let Some(current) = stack.pop() {
        let Some(mut target) = store.get_task(&current)? else { continue };
        if !target.status.is_terminal() {
            target.status = TaskStatus::Cancelled;
            target.updated_at = now();
            if let Some(approval_id) = target.approval_id.take() {
                let _ = store.resolve_approval(&approval_id, false, false);
            }
            store.save_task(&target)?;
            closed = true;
        }
        for child in tasks.iter().filter(|t| t.parent_id.as_deref() == Some(current.as_str())) {
            stack.push(child.id.clone());
        }
    }
    Ok(closed)
}

async fn provider_cmd(path: PathBuf, cmd: ProviderCmd) -> Result<()> {
    let runtime = Runtime::new(path).await?;
    match cmd {
        ProviderCmd::List => {
            for p in runtime.app_config().providers {
                println!("{:<12} {:<28} {}", p.id, p.model, p.base_url);
            }
        }
        ProviderCmd::Test { id } => {
            let models = runtime.providers.list_models(&id).await?;
            println!("{} models", models.len());
            for m in models.iter().take(50) {
                println!("- {}", m.id);
            }
        }
    }
    Ok(())
}

async fn memory_cmd(path: PathBuf, cmd: MemoryCmd) -> Result<()> {
    let runtime = Runtime::new(path).await?;
    match cmd {
        MemoryCmd::Search { query } => {
            for m in runtime.memory.search(&query, 10).await? {
                println!("[{:.3}] {} / {} / {}\n  {}", m.score.unwrap_or(0.0), m.kind, m.trust.as_str(), m.updated_at, m.text);
            }
        }
        MemoryCmd::List => {
            for m in runtime.memory.list(100)? {
                println!("{}  {}  {}", m.id, m.kind, m.text.chars().take(100).collect::<String>());
            }
        }
    }
    Ok(())
}

async fn doctor(path: PathBuf) -> Result<()> {
    println!("DaVinchi Predator Harness doctor\n================================");
    println!("config: {}", path.display());
    let cfg = AppConfig::load_or_default(&path)?;
    println!("data:   {}", cfg.data_dir);
    println!("workspace: {}", cfg.workspace_root);
    println!("api:    http://{}:{}", cfg.api.host, cfg.api.port);
    println!("providers:");
    let client = reqwest::Client::new();
    for p in &cfg.providers {
        let url = format!("{}/models", p.base_url.trim_end_matches('/'));
        let started = std::time::Instant::now();
        match client.get(&url).timeout(Duration::from_secs(4)).send().await {
            Ok(r) if r.status().is_success() => println!("  {:<12} OK  {} ms  {}", p.id, started.elapsed().as_millis(), p.model),
            Ok(r) => println!("  {:<12} HTTP {}  {}", p.id, r.status(), p.base_url),
            Err(e) => println!("  {:<12} FAIL  {}  ({})", p.id, p.base_url, short(&e.to_string())),
        }
    }
    let gpu = davinci_core::windows::gpu_status().await;
    println!("gpu: {}", serde_json::to_string(&gpu)?);
    println!("whisper: {}", cfg.voice.whisper_server_url);
    match client.get(cfg.voice.whisper_server_url.replace("/inference", "/")).timeout(Duration::from_secs(3)).send().await {
        Ok(r) => println!("  whisper HTTP {}", r.status()),
        Err(e) => println!("  whisper unavailable: {}", short(&e.to_string())),
    }
    let store_path = PathBuf::from(&cfg.data_dir).join("davinci.sqlite3");
    println!("db: {} (exists={})", store_path.display(), store_path.exists());
    for status in [TaskStatus::Running, TaskStatus::Paused, TaskStatus::WaitingApproval] {
        let n = Store::open(&store_path)?.list_tasks(1000)?.iter().filter(|t| t.status == status).count();
        println!("tasks {}: {}", status.as_str(), n);
    }
    Ok(())
}

fn short(s: &str) -> String {
    s.chars().take(160).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use davinci_core::model::Task;
    use std::net::TcpListener;

    fn temp_store() -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("davinci.sqlite3")).unwrap();
        (dir, store)
    }

    fn running_task(store: &Store, id: &str, parent: Option<&str>) -> Task {
        let mut task = Task::new("session", "orchestrator", "goal");
        task.id = id.to_string();
        task.status = TaskStatus::Running;
        task.parent_id = parent.map(|p| p.to_string());
        store.save_task(&task).unwrap();
        task
    }

    #[test]
    fn path_segment_cannot_escape_its_route() {
        assert_eq!(path_segment("a1b2c3"), "a1b2c3");
        assert_eq!(path_segment(".."), "%2E%2E");
        assert_eq!(path_segment("../x"), "%2E%2E%2Fx");
        assert!(!path_segment("../../etc/passwd").contains('/'));
    }

    #[test]
    fn stale_task_is_cancelled_and_children_follow() {
        let (_dir, store) = temp_store();
        running_task(&store, "root", None);
        running_task(&store, "child", Some("root"));
        running_task(&store, "grandchild", Some("child"));

        assert!(cancel_stale(&store, "root").unwrap());
        for id in ["root", "child", "grandchild"] {
            assert_eq!(store.get_task(id).unwrap().unwrap().status, TaskStatus::Cancelled, "{id}");
        }
        // A second cancel is a no-op, not an error.
        assert!(!cancel_stale(&store, "root").unwrap());
    }

    #[test]
    fn terminal_task_is_left_alone() {
        let (_dir, store) = temp_store();
        let mut task = running_task(&store, "done", None);
        task.status = TaskStatus::Completed;
        store.save_task(&task).unwrap();

        assert!(!cancel_stale(&store, "done").unwrap());
        assert_eq!(store.get_task("done").unwrap().unwrap().status, TaskStatus::Completed);
    }

    #[test]
    fn stale_cancel_closes_the_pending_approval() {
        let (_dir, store) = temp_store();
        let mut task = running_task(&store, "waiting", None);
        task.status = TaskStatus::WaitingApproval;
        task.approval_id = Some("approval-1".into());
        store.save_task(&task).unwrap();

        assert!(cancel_stale(&store, "waiting").unwrap());
        let stored = store.get_task("waiting").unwrap().unwrap();
        assert_eq!(stored.status, TaskStatus::Cancelled);
        assert!(stored.approval_id.is_none());
    }

    #[test]
    fn unknown_task_is_reported_instead_of_silently_ignored() {
        let (_dir, store) = temp_store();
        let err = cancel_stale(&store, "nope").unwrap_err().to_string();
        assert!(err.contains("task not found"), "{err}");
    }

    /// Task control must not start a second runtime when none is listening: the
    /// old code did, which ran recovery and paused the live instance's tasks.
    #[tokio::test]
    async fn resume_without_a_runtime_explains_what_to_do() {
        let port = {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            listener.local_addr().unwrap().port()
        };
        let mut cfg = AppConfig::default();
        cfg.api.host = "127.0.0.1".into();
        cfg.api.port = port;

        let err = resume(&cfg, "task-1").await.unwrap_err().to_string();
        assert!(err.contains("runtime API is unreachable"), "{err}");
        assert!(err.contains("davinci serve"), "{err}");

        let err = pause(&cfg, "task-1").await.unwrap_err().to_string();
        assert!(err.contains("runtime API is unreachable"), "{err}");
    }
}

