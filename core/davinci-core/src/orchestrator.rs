//! Orchestration facade: resolves the agent roster and exposes runtime task
//! control to the API/GUI without duplicating agent-loop logic.

use crate::agent_runtime::Runtime;
use crate::error::Result;
use crate::model::{AgentProfile, AgentRole, Task, TaskStatus};
use serde::Serialize;
use std::sync::Arc;

#[derive(Clone)]
pub struct Orchestrator {
    runtime: Arc<Runtime>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AgentState {
    pub id: String,
    pub name: String,
    pub role: AgentRole,
    pub provider_id: String,
    pub model: String,
    pub active_tasks: usize,
    pub can_delegate: bool,
}

impl Orchestrator {
    pub fn new(runtime: Arc<Runtime>) -> Self {
        Self { runtime }
    }

    pub fn agents(&self) -> Vec<AgentState> {
        let cfg = self.runtime.app_config();
        let tasks = self.runtime.store.list_tasks(300).unwrap_or_default();
        cfg.agents
            .iter()
            .map(|a| AgentState {
                id: a.id.clone(),
                name: a.name.clone(),
                role: a.role,
                provider_id: a.provider_id.clone(),
                model: cfg.provider(&a.provider_id).map(|p| p.model.clone()).unwrap_or_else(|| a.model.clone()),
                active_tasks: tasks.iter().filter(|t| t.agent_id == a.id && t.status.is_active()).count(),
                can_delegate: a.can_delegate,
            })
            .collect()
    }

    pub fn profile(&self, id: &str) -> Option<AgentProfile> {
        self.runtime.app_config().agent(id).cloned()
    }

    pub async fn submit(&self, session_id: Option<String>, agent_id: &str, goal: &str) -> Result<Task> {
        self.runtime.start_task(session_id, agent_id, goal).await
    }

    pub fn active_tasks(&self) -> Vec<Task> {
        self.runtime
            .store
            .list_tasks(300)
            .unwrap_or_default()
            .into_iter()
            .filter(|t| t.status.is_active() || t.status == TaskStatus::Paused)
            .collect()
    }
}
