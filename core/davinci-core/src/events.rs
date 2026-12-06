use crate::model::{new_id, now, TaskEvent};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use tokio::sync::broadcast;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Event {
    pub seq: u64,
    pub kind: String,
    pub task_id: Option<String>,
    pub session_id: Option<String>,
    pub data: Value,
    pub at: String,
}

#[derive(Clone)]
pub struct EventBus {
    tx: broadcast::Sender<Event>,
    seq: Arc<AtomicU64>,
}

impl Default for EventBus {
    fn default() -> Self {
        Self::new(2048)
    }
}

impl EventBus {
    pub fn new(capacity: usize) -> Self {
        let (tx, _) = broadcast::channel(capacity.max(16));
        Self { tx, seq: Arc::new(AtomicU64::new(1)) }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Event> {
        self.tx.subscribe()
    }

    pub fn publish(&self, kind: impl Into<String>, task_id: Option<String>, session_id: Option<String>, data: Value) -> Event {
        let ev = Event {
            seq: self.seq.fetch_add(1, Ordering::Relaxed),
            kind: kind.into(),
            task_id,
            session_id,
            data,
            at: now().to_rfc3339(),
        };
        let _ = self.tx.send(ev.clone());
        ev
    }

    pub fn to_task_event(&self, ev: &Event) -> TaskEvent {
        TaskEvent {
            id: new_id(),
            task_id: ev.task_id.clone(),
            session_id: ev.session_id.clone(),
            kind: ev.kind.clone(),
            data: ev.data.clone(),
            created_at: now(),
        }
    }
}
