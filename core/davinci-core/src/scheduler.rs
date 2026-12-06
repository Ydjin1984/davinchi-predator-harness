//! Local task scheduler. Schedules are durable SQLite rows; a background loop
//! starts agent tasks when they become due.

use crate::agent_runtime::Runtime;
use crate::error::{HarnessError, Result};
use crate::events::EventBus;
use crate::model::{new_id, now};
use crate::store::Store;
use chrono::{DateTime, Duration, Local, NaiveTime, TimeZone, Utc};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Schedule {
    pub id: String,
    pub title: String,
    pub kind: String,
    pub expression: String,
    pub payload: Value,
    pub enabled: bool,
    pub next_run: Option<DateTime<Utc>>,
    pub last_run: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

pub struct Scheduler {
    store: Store,
    runtime: Arc<Runtime>,
    events: EventBus,
    cancel: Mutex<Option<CancellationToken>>,
}

impl Scheduler {
    pub fn new(store: Store, runtime: Arc<Runtime>, events: EventBus) -> Arc<Self> {
        Arc::new(Self { store, runtime, events, cancel: Mutex::new(None) })
    }

    pub fn start(self: &Arc<Self>) {
        let mut guard = self.cancel.lock();
        if guard.is_some() {
            return;
        }
        let token = CancellationToken::new();
        *guard = Some(token.clone());
        let this = self.clone();
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(std::time::Duration::from_secs(15));
            loop {
                tokio::select! {
                    _ = token.cancelled() => break,
                    _ = ticker.tick() => {
                        if let Err(e) = this.tick().await {
                            tracing::warn!(error = %e, "scheduler tick failed");
                        }
                    }
                }
            }
        });
    }

    pub fn stop(&self) {
        if let Some(t) = self.cancel.lock().take() {
            t.cancel();
        }
    }

    pub fn list(&self) -> Result<Vec<Schedule>> {
        self.store.list_schedules()
    }

    pub fn create(&self, title: &str, kind: &str, expression: &str, payload: Value) -> Result<Schedule> {
        let now = now();
        let next = compute_next(kind, expression, now)?;
        let schedule = Schedule {
            id: new_id(),
            title: title.to_string(),
            kind: kind.to_string(),
            expression: expression.to_string(),
            payload,
            enabled: true,
            next_run: next,
            last_run: None,
            created_at: now,
        };
        self.store.put_schedule(&schedule)?;
        Ok(schedule)
    }

    pub fn delete(&self, id: &str) -> Result<()> {
        self.store.delete_schedule(id)
    }

    pub fn set_enabled(&self, id: &str, enabled: bool) -> Result<()> {
        self.store.set_schedule_enabled(id, enabled)
    }

    async fn tick(&self) -> Result<()> {
        let due = self.store.due_schedules(now())?;
        for schedule in due {
            let agent_id = schedule.payload.get("agent_id").and_then(|v| v.as_str()).unwrap_or("orchestrator");
            let prompt = schedule.payload.get("prompt").and_then(|v| v.as_str()).unwrap_or(&schedule.title);
            let session_id = schedule.payload.get("session_id").and_then(|v| v.as_str()).map(str::to_string);
            match self.runtime.start_task(session_id, agent_id, prompt).await {
                Ok(task) => {
                    self.events.publish("schedule.fired", Some(task.id), None, json!({
                        "schedule_id": schedule.id, "title": schedule.title
                    }));
                }
                Err(e) => {
                    tracing::warn!(schedule = %schedule.id, error = %e, "scheduled task failed to start");
                    self.events.publish("schedule.error", None, None, json!({"schedule_id": schedule.id, "error": e.to_string()}));
                }
            }
            let next = compute_next(&schedule.kind, &schedule.expression, now()).ok().flatten();
            self.store.mark_schedule_run(&schedule.id, now(), next)?;
        }
        Ok(())
    }
}

fn compute_next(kind: &str, expression: &str, from: DateTime<Utc>) -> Result<Option<DateTime<Utc>>> {
    match kind {
        "interval" => {
            let secs: i64 = expression.parse().map_err(|_| HarnessError::InvalidInput("interval must be seconds".into()))?;
            if secs < 10 {
                return Err(HarnessError::InvalidInput("interval must be at least 10 seconds".into()));
            }
            Ok(Some(from + Duration::seconds(secs)))
        }
        "daily" => {
            let time = NaiveTime::parse_from_str(expression, "%H:%M")
                .map_err(|_| HarnessError::InvalidInput("daily expression must be HH:MM".into()))?;
            let local = Local::now();
            let mut candidate = local.date_naive().and_time(time);
            let mut candidate_utc = Local.from_local_datetime(&candidate).single().map(|d| d.with_timezone(&Utc));
            if candidate_utc.map(|d| d <= from).unwrap_or(true) {
                candidate = (local.date_naive() + Duration::days(1)).and_time(time);
                candidate_utc = Local.from_local_datetime(&candidate).single().map(|d| d.with_timezone(&Utc));
            }
            Ok(candidate_utc)
        }
        "once" => {
            let dt = DateTime::parse_from_rfc3339(expression)
                .map_err(|_| HarnessError::InvalidInput("once expression must be RFC3339".into()))?
                .with_timezone(&Utc);
            Ok(if dt > from { Some(dt) } else { None })
        }
        "manual" => Ok(None),
        other => Err(HarnessError::InvalidInput(format!("unknown schedule kind: {other}"))),
    }
}
