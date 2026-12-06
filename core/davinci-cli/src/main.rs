use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use davinci_core::agent_runtime::Runtime;
use davinci_core::config::AppConfig;
use davinci_core::model::TaskStatus;
use davinci_core::store::Store;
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
        TaskCmd::Cancel { id } => {
            let runtime = Runtime::new(path).await?;
            let found = runtime.cancel_task(&id);
            println!("cancel requested (control={found})");
        }
        TaskCmd::Resume { id } => {
            let runtime = Runtime::new(path).await?;
            let t = runtime.resume_task(&id).await?;
            println!("resumed: {}", t.id);
        }
    }
    Ok(())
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
