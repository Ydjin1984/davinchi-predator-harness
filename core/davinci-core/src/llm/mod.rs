//! LLM provider abstraction. All providers emit the same event stream, so the
//! agent runtime is independent of the wire protocol.

pub mod anthropic;
pub mod openai;

use crate::config::ConfigStore;
use crate::error::{HarnessError, Result};
use crate::model::{Message, ProviderConfig, ProviderKind};
use crate::secrets::SecretVault;
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::RwLock;
use tokio::sync::mpsc::Sender;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImagePart {
    pub mime: String,
    pub data_base64: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatMessage {
    pub role: String,
    #[serde(default)]
    pub content: String,
    #[serde(default)]
    pub images: Vec<ImagePart>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub tool_calls: Vec<crate::model::ToolCall>,
    #[serde(default)]
    pub tool_call_id: Option<String>,
}

impl From<&Message> for ChatMessage {
    fn from(m: &Message) -> Self {
        Self {
            role: match m.role {
                crate::model::Role::System => "system",
                crate::model::Role::User => "user",
                crate::model::Role::Assistant => "assistant",
                crate::model::Role::Tool => "tool",
            }
            .into(),
            content: m.content.clone(),
            images: Vec::new(),
            name: m.name.clone(),
            tool_calls: m.tool_calls.clone(),
            tool_call_id: m.tool_call_id.clone(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolSpec {
    pub name: String,
    pub description: String,
    pub parameters: Value,
}

#[derive(Debug, Clone)]
pub struct ChatRequest {
    pub model: String,
    pub messages: Vec<ChatMessage>,
    pub tools: Vec<ToolSpec>,
    pub temperature: f32,
    pub top_p: f32,
    pub max_tokens: u32,
    pub stream: bool,
    pub response_format: Option<Value>,
    pub reasoning_effort: Option<String>,
}

impl ChatRequest {
    pub fn new(model: impl Into<String>, messages: Vec<ChatMessage>) -> Self {
        Self {
            model: model.into(),
            messages,
            tools: Vec::new(),
            temperature: 0.3,
            top_p: 0.95,
            max_tokens: 4096,
            stream: true,
            response_format: None,
            reasoning_effort: None,
        }
    }
}

#[derive(Debug, Clone)]
pub enum StreamEvent {
    Text(String),
    Reasoning(String),
    ToolCallStart { index: usize, id: String, name: String },
    ToolCallArguments { index: usize, delta: String },
    Usage { input_tokens: u64, output_tokens: u64 },
    Finish { reason: String },
    Error(String),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelInfo {
    pub id: String,
    #[serde(default)]
    pub owned_by: Option<String>,
    #[serde(default)]
    pub context_window: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ProviderCapabilities {
    pub streaming: bool,
    pub tool_calling: bool,
    pub structured_output: bool,
    pub embeddings: bool,
    pub models_listing: bool,
    pub reasoning: bool,
    #[serde(default)]
    pub notes: Vec<String>,
}

#[async_trait]
pub trait LlmProvider: Send + Sync {
    fn id(&self) -> &str;
    fn model(&self) -> &str;
    fn config(&self) -> &ProviderConfig;
    async fn stream(&self, req: ChatRequest, tx: Sender<Result<StreamEvent>>) -> Result<()>;
    async fn list_models(&self) -> Result<Vec<ModelInfo>>;
    async fn embed(&self, _texts: &[String]) -> Result<Vec<Vec<f32>>> {
        Err(HarnessError::Provider("embeddings are not supported by this provider".into()))
    }
    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            streaming: self.config().stream,
            tool_calling: self.config().tool_calling,
            structured_output: true,
            embeddings: false,
            models_listing: true,
            reasoning: self.config().reasoning_effort.is_some(),
            notes: vec![],
        }
    }
}

#[derive(Clone)]
pub struct ProviderRegistry {
    providers: Arc<RwLock<HashMap<String, Arc<dyn LlmProvider>>>>,
    config: ConfigStore,
    vault: SecretVault,
    http: reqwest::Client,
}

impl ProviderRegistry {
    pub async fn build(config: ConfigStore, vault: SecretVault) -> Result<Self> {
        let http = reqwest::Client::builder()
            .user_agent(format!("DaVinchiPredatorHarness/{}", crate::VERSION))
            .connect_timeout(std::time::Duration::from_secs(15))
            .build()?;
        let reg = Self { providers: Arc::new(RwLock::new(HashMap::new())), config, vault, http };
        reg.reload().await?;
        Ok(reg)
    }

    pub async fn reload(&self) -> Result<()> {
        let cfg = self.config.get();
        let mut map: HashMap<String, Arc<dyn LlmProvider>> = HashMap::new();
        for p in &cfg.providers {
            let key = match &p.api_key_secret {
                Some(name) => self.vault.get(name).ok().flatten(),
                None => None,
            };
            let provider: Arc<dyn LlmProvider> = if p.kind.uses_anthropic_wire() {
                Arc::new(anthropic::AnthropicProvider::new(p.clone(), key, self.http.clone()))
            } else {
                Arc::new(openai::OpenAiProvider::new(p.clone(), key, self.http.clone()))
            };
            map.insert(p.id.clone(), provider);
        }
        *self.providers.write().await = map;
        Ok(())
    }

    pub async fn get(&self, id: &str) -> Result<Arc<dyn LlmProvider>> {
        self.providers
            .read()
            .await
            .get(id)
            .cloned()
            .ok_or_else(|| HarnessError::Provider(format!("unknown provider: {id}")))
    }

    pub async fn list(&self) -> Vec<Arc<dyn LlmProvider>> {
        self.providers.read().await.values().cloned().collect()
    }

    pub async fn list_models(&self, id: &str) -> Result<Vec<ModelInfo>> {
        self.get(id).await?.list_models().await
    }

    pub async fn embed(&self, provider_id: &str, texts: &[String]) -> Result<Vec<Vec<f32>>> {
        self.get(provider_id).await?.embed(texts).await
    }

    pub fn http(&self) -> &reqwest::Client {
        &self.http
    }
}

pub fn tool_specs_to_openai(tools: &[ToolSpec]) -> Value {
    Value::Array(
        tools
            .iter()
            .map(|t| {
                json!({
                    "type": "function",
                    "function": {
                        "name": t.name,
                        "description": t.description,
                        "parameters": t.parameters,
                    }
                })
            })
            .collect(),
    )
}

pub fn messages_to_openai(messages: &[ChatMessage]) -> Value {
    Value::Array(
        messages
            .iter()
            .map(|m| {
                if m.role == "tool" {
                    json!({
                        "role": "tool",
                        "tool_call_id": m.tool_call_id.clone().unwrap_or_default(),
                        "content": m.content,
                    })
                } else if m.role == "assistant" && !m.tool_calls.is_empty() {
                    json!({
                        "role": "assistant",
                        "content": if m.content.is_empty() { Value::Null } else { Value::String(m.content.clone()) },
                        "tool_calls": m.tool_calls.iter().map(|c| json!({
                            "id": c.id,
                            "type": "function",
                            "function": {"name": c.name, "arguments": c.arguments.to_string()}
                        })).collect::<Vec<_>>(),
                    })
                } else if !m.images.is_empty() {
                    let mut parts: Vec<Value> = Vec::with_capacity(m.images.len() + 1);
                    if !m.content.is_empty() {
                        parts.push(json!({"type": "text", "text": m.content}));
                    }
                    for image in &m.images {
                        parts.push(json!({
                            "type": "image_url",
                            "image_url": {"url": format!("data:{};base64,{}", image.mime, image.data_base64)}
                        }));
                    }
                    json!({"role": m.role, "content": parts})
                } else {
                    json!({"role": m.role, "content": m.content})
                }
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn openai_serializes_image_parts() {
        let message = ChatMessage {
            role: "user".into(),
            content: "look".into(),
            images: vec![ImagePart { mime: "image/png".into(), data_base64: "ABC".into() }],
            name: None,
            tool_calls: vec![],
            tool_call_id: None,
        };
        let value = messages_to_openai(&[message]);
        assert_eq!(value[0]["content"][0]["type"], "text");
        assert_eq!(value[0]["content"][1]["type"], "image_url");
        assert_eq!(value[0]["content"][1]["image_url"]["url"], "data:image/png;base64,ABC");
    }
}

