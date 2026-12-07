use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

pub fn new_id() -> String {
    Uuid::new_v4().to_string()
}

pub fn now() -> DateTime<Utc> {
    Utc::now()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum TaskStatus {
    Created,
    Planning,
    Running,
    Verifying,
    Completed,
    Paused,
    WaitingApproval,
    Failed,
    Blocked,
    Cancelled,
}

impl TaskStatus {
    pub fn is_terminal(self) -> bool {
        matches!(
            self,
            TaskStatus::Completed | TaskStatus::Failed | TaskStatus::Blocked | TaskStatus::Cancelled
        )
    }
    pub fn is_active(self) -> bool {
        matches!(
            self,
            TaskStatus::Created
                | TaskStatus::Planning
                | TaskStatus::Running
                | TaskStatus::Verifying
                | TaskStatus::WaitingApproval
        )
    }
    pub fn as_str(self) -> &'static str {
        match self {
            TaskStatus::Created => "CREATED",
            TaskStatus::Planning => "PLANNING",
            TaskStatus::Running => "RUNNING",
            TaskStatus::Verifying => "VERIFYING",
            TaskStatus::Completed => "COMPLETED",
            TaskStatus::Paused => "PAUSED",
            TaskStatus::WaitingApproval => "WAITING_APPROVAL",
            TaskStatus::Failed => "FAILED",
            TaskStatus::Blocked => "BLOCKED",
            TaskStatus::Cancelled => "CANCELLED",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    System,
    #[default]
    User,
    Assistant,
    Tool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub arguments: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Message {
    pub id: String,
    pub session_id: String,
    /// Previous message on this branch; a fork copies the path, not the whole session.
    #[serde(default)]
    pub parent_id: Option<String>,
    pub task_id: Option<String>,
    pub role: Role,
    pub content: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub tool_calls: Vec<ToolCall>,
    #[serde(default)]
    pub tool_call_id: Option<String>,
    pub created_at: DateTime<Utc>,
    #[serde(default)]
    pub tokens: usize,
}

impl Message {
    pub fn new(session_id: impl Into<String>, role: Role, content: impl Into<String>) -> Self {
        Self {
            id: new_id(),
            session_id: session_id.into(),
            parent_id: None,
            task_id: None,
            role,
            content: content.into(),
            name: None,
            tool_calls: Vec::new(),
            tool_call_id: None,
            created_at: now(),
            tokens: 0,
        }
    }

    pub fn with_task(mut self, task_id: impl Into<String>) -> Self {
        self.task_id = Some(task_id.into());
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanStepStatus {
    Pending,
    InProgress,
    Completed,
    Skipped,
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlanStep {
    pub index: usize,
    pub title: String,
    pub status: PlanStepStatus,
    #[serde(default)]
    pub note: Option<String>,
}

/// How much process the runtime puts around one request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum TaskMode {
    /// pi-style: answer directly, no plan requirement, no review pass.
    Fast,
    /// Full harness: plan, tools, independent verification.
    #[default]
    Deep,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Task {
    pub id: String,
    pub session_id: String,
    pub parent_id: Option<String>,
    pub agent_id: String,
    pub goal: String,
    pub status: TaskStatus,
    /// Default keeps tasks created before modes existed on the deep path.
    #[serde(default)]
    pub mode: TaskMode,
    #[serde(default)]
    pub plan: Vec<PlanStep>,
    #[serde(default)]
    pub current_step: usize,
    pub iteration: u32,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub started_at: Option<DateTime<Utc>>,
    pub deadline_at: Option<DateTime<Utc>>,
    pub result: Option<String>,
    pub error: Option<String>,
    pub blocked_reason: Option<String>,
    pub approval_id: Option<String>,
    #[serde(default)]
    pub verify_rounds: u32,
    #[serde(default)]
    pub no_progress_rounds: u32,
    #[serde(default)]
    pub last_progress_at: Option<DateTime<Utc>>,
}

impl Task {
    pub fn new(
        session_id: impl Into<String>,
        agent_id: impl Into<String>,
        goal: impl Into<String>,
    ) -> Self {
        let now = now();
        Self {
            id: new_id(),
            session_id: session_id.into(),
            parent_id: None,
            agent_id: agent_id.into(),
            goal: goal.into(),
            status: TaskStatus::Created,
            mode: TaskMode::Deep,
            plan: Vec::new(),
            current_step: 0,
            iteration: 0,
            input_tokens: 0,
            output_tokens: 0,
            created_at: now,
            updated_at: now,
            started_at: None,
            deadline_at: None,
            result: None,
            error: None,
            blocked_reason: None,
            approval_id: None,
            verify_rounds: 0,
            no_progress_rounds: 0,
            last_progress_at: Some(now),
        }
    }
}

/// A stored summary that replaces older messages in the model context.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Compaction {
    pub id: String,
    pub session_id: String,
    pub summary: String,
    /// First message that stays verbatim after the summary.
    pub first_kept_message_id: Option<String>,
    pub tokens_before: usize,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Session {
    pub id: String,
    pub title: String,
    pub project: Option<String>,
    pub agent_id: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub summary: Option<String>,
    #[serde(default)]
    pub archived: bool,
    /// Tip of the active branch. New messages continue from here, so moving it
    /// back to an earlier message creates another branch in the same session.
    #[serde(default)]
    pub head_message_id: Option<String>,
}

impl Session {
    pub fn new(title: impl Into<String>, agent_id: impl Into<String>) -> Self {
        let now = now();
        Self {
            id: new_id(),
            title: title.into(),
            project: None,
            agent_id: agent_id.into(),
            created_at: now,
            updated_at: now,
            summary: None,
            archived: false,
            head_message_id: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentRole {
    Orchestrator,
    Planner,
    Developer,
    Researcher,
    Reviewer,
    Memory,
    Worker,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentProfile {
    pub id: String,
    pub name: String,
    pub role: AgentRole,
    pub description: String,
    pub system_prompt: String,
    pub provider_id: String,
    pub model: String,
    #[serde(default)]
    pub allowed_tools: Vec<String>,
    /// Kept for configuration compatibility; a task is never stopped because
    /// of it. The only hard limit is the model context window (compaction).
    #[serde(default)]
    pub max_iterations: u32,
    /// Same: a lifetime token budget is not enforced, only the context window.
    #[serde(default)]
    pub max_tokens: u64,
    pub max_output_tokens: u64,
    pub temperature: f32,
    pub timeout_secs: u64,
    pub can_delegate: bool,
    #[serde(default)]
    pub max_delegations: u32,
}

impl AgentProfile {
    pub fn orchestrator(default_provider: &str, model: &str) -> Self {
        Self {
            id: "orchestrator".into(),
            name: "Orchestrator".into(),
            role: AgentRole::Orchestrator,
            description: "Управляет задачей, планом и делегированием".into(),
            system_prompt: crate::config::DEFAULT_ORCHESTRATOR_PROMPT.into(),
            provider_id: default_provider.into(),
            model: model.into(),
            allowed_tools: vec!["*".into()],
            max_iterations: 24,
            max_tokens: 200_000,
            max_output_tokens: 8_192,
            temperature: 0.2,
            timeout_secs: 3600,
            can_delegate: true,
            max_delegations: 5,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderConfig {
    pub id: String,
    pub name: String,
    pub kind: ProviderKind,
    pub base_url: String,
    #[serde(default)]
    pub api_key_secret: Option<String>,
    pub model: String,
    pub context_window: usize,
    pub max_output_tokens: u32,
    pub temperature: f32,
    pub top_p: f32,
    pub stream: bool,
    pub tool_calling: bool,
    #[serde(default)]
    pub reasoning_effort: Option<String>,
    pub timeout_secs: u64,
    pub max_retries: u32,
    pub retry_base_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderKind {
    OpenAiCompatible,
    OpenAi,
    Anthropic,
    DeepSeek,
    Ollama,
    LlamaCpp,
    LmStudio,
    Custom,
}

impl ProviderKind {
    pub fn default_base_url(self) -> &'static str {
        match self {
            ProviderKind::OpenAiCompatible => "http://127.0.0.1:8083/v1",
            ProviderKind::OpenAi => "https://api.openai.com/v1",
            ProviderKind::Anthropic => "https://api.anthropic.com/v1",
            ProviderKind::DeepSeek => "https://api.deepseek.com/v1",
            ProviderKind::Ollama => "http://127.0.0.1:11434/v1",
            ProviderKind::LlamaCpp => "http://127.0.0.1:8080/v1",
            ProviderKind::LmStudio => "http://127.0.0.1:1234/v1",
            ProviderKind::Custom => "http://127.0.0.1:8000/v1",
        }
    }
    pub fn uses_anthropic_wire(self) -> bool {
        matches!(self, ProviderKind::Anthropic)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolDef {
    pub name: String,
    pub description: String,
    pub input_schema: Value,
    #[serde(default)]
    pub output_schema: Option<Value>,
    pub permission: ToolPermission,
    pub source: ToolSource,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolSource {
    Builtin,
    Mcp,
    Plugin,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ToolPermission {
    ReadOnly,
    WorkspaceWrite,
    ApprovalRequired,
    Denied,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApprovalRequest {
    pub id: String,
    pub task_id: String,
    pub tool: String,
    /// Original assistant tool_call id, so the approved result is paired with
    /// the call that requested it instead of a synthetic approval id.
    #[serde(default)]
    pub call_id: Option<String>,
    pub arguments: Value,
    pub reason: String,
    pub status: ApprovalStatus,
    pub created_at: DateTime<Utc>,
    pub resolved_at: Option<DateTime<Utc>>,
    pub remember: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalStatus {
    Pending,
    Approved,
    Denied,
    Expired,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrustLevel {
    Candidate,
    Validated,
    Trusted,
}

impl TrustLevel {
    pub fn as_str(self) -> &'static str {
        match self {
            TrustLevel::Candidate => "candidate",
            TrustLevel::Validated => "validated",
            TrustLevel::Trusted => "trusted",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemoryRecord {
    pub id: String,
    pub kind: String,
    pub text: String,
    pub source: String,
    pub trust: TrustLevel,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub uses: u64,
    #[serde(default)]
    pub score: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Usage {
    pub input_tokens: u64,
    pub output_tokens: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskEvent {
    pub id: String,
    pub task_id: Option<String>,
    pub session_id: Option<String>,
    pub kind: String,
    pub data: Value,
    pub created_at: DateTime<Utc>,
}
