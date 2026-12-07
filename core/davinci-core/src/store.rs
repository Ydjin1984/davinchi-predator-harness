use crate::error::{HarnessError, Result};
use crate::model::*;
use parking_lot::Mutex;
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde_json::Value;
use std::path::Path;
use std::sync::Arc;

#[derive(Clone)]
pub struct Store {
    conn: Arc<Mutex<Connection>>,
}

fn dt(v: &str) -> chrono::DateTime<chrono::Utc> {
    chrono::DateTime::parse_from_rfc3339(v)
        .map(|d| d.with_timezone(&chrono::Utc))
        .unwrap_or_else(|_| chrono::Utc::now())
}

fn opt_dt(v: Option<String>) -> Option<chrono::DateTime<chrono::Utc>> {
    v.map(|s| dt(&s))
}

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(path)?;
        Self::init(conn)
    }

    pub fn open_in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> Result<Self> {
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        conn.execute_batch(
            r#"
            PRAGMA journal_mode=WAL;
            PRAGMA foreign_keys=ON;
            PRAGMA synchronous=NORMAL;
            CREATE TABLE IF NOT EXISTS sessions (
                id TEXT PRIMARY KEY,
                title TEXT NOT NULL,
                project TEXT,
                agent_id TEXT NOT NULL,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL,
                summary TEXT,
                archived INTEGER NOT NULL DEFAULT 0
            );
            CREATE TABLE IF NOT EXISTS messages (
                id TEXT PRIMARY KEY,
                session_id TEXT NOT NULL,
                task_id TEXT,
                role TEXT NOT NULL,
                content TEXT NOT NULL,
                name TEXT,
                tool_calls TEXT NOT NULL DEFAULT '[]',
                tool_call_id TEXT,
                created_at TEXT NOT NULL,
                tokens INTEGER NOT NULL DEFAULT 0
            );
            CREATE INDEX IF NOT EXISTS idx_messages_session ON messages(session_id, created_at);
            CREATE INDEX IF NOT EXISTS idx_messages_task ON messages(task_id, created_at);
            CREATE TABLE IF NOT EXISTS tasks (
                id TEXT PRIMARY KEY,
                session_id TEXT NOT NULL,
                parent_id TEXT,
                agent_id TEXT NOT NULL,
                goal TEXT NOT NULL,
                status TEXT NOT NULL,
                mode TEXT NOT NULL DEFAULT 'deep',
                plan TEXT NOT NULL DEFAULT '[]',
                current_step INTEGER NOT NULL DEFAULT 0,
                iteration INTEGER NOT NULL DEFAULT 0,
                input_tokens INTEGER NOT NULL DEFAULT 0,
                output_tokens INTEGER NOT NULL DEFAULT 0,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL,
                started_at TEXT,
                deadline_at TEXT,
                result TEXT,
                error TEXT,
                blocked_reason TEXT,
                approval_id TEXT,
                verify_rounds INTEGER NOT NULL DEFAULT 0,
                no_progress_rounds INTEGER NOT NULL DEFAULT 0,
                last_progress_at TEXT
            );
            CREATE INDEX IF NOT EXISTS idx_tasks_session ON tasks(session_id, created_at);
            CREATE INDEX IF NOT EXISTS idx_tasks_status ON tasks(status);
            CREATE TABLE IF NOT EXISTS task_events (
                seq INTEGER PRIMARY KEY AUTOINCREMENT,
                id TEXT NOT NULL,
                task_id TEXT,
                session_id TEXT,
                kind TEXT NOT NULL,
                data TEXT NOT NULL,
                created_at TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_task_events_task ON task_events(task_id, seq);
            CREATE TABLE IF NOT EXISTS memory (
                id TEXT PRIMARY KEY,
                kind TEXT NOT NULL,
                text TEXT NOT NULL,
                source TEXT NOT NULL,
                trust TEXT NOT NULL,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL,
                uses INTEGER NOT NULL DEFAULT 0,
                embedding TEXT
            );
            CREATE INDEX IF NOT EXISTS idx_memory_trust ON memory(trust);
            CREATE VIRTUAL TABLE IF NOT EXISTS memory_fts USING fts5(
                id UNINDEXED, text, kind UNINDEXED, tokenize='unicode61 remove_diacritics 2'
            );
            CREATE TABLE IF NOT EXISTS approvals (
                id TEXT PRIMARY KEY,
                task_id TEXT NOT NULL,
                tool TEXT NOT NULL,
                call_id TEXT,
                arguments TEXT NOT NULL,
                reason TEXT NOT NULL,
                status TEXT NOT NULL,
                created_at TEXT NOT NULL,
                resolved_at TEXT,
                remember INTEGER NOT NULL DEFAULT 0
            );
            CREATE INDEX IF NOT EXISTS idx_approvals_status ON approvals(status);
            CREATE TABLE IF NOT EXISTS mcp_servers (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                transport TEXT NOT NULL,
                command TEXT,
                args TEXT NOT NULL DEFAULT '[]',
                url TEXT,
                headers TEXT NOT NULL DEFAULT '{}',
                env TEXT NOT NULL DEFAULT '{}',
                enabled INTEGER NOT NULL DEFAULT 1,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS secrets (
                name TEXT PRIMARY KEY,
                blob BLOB NOT NULL,
                updated_at TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS audit_log (
                id TEXT PRIMARY KEY,
                at TEXT NOT NULL,
                actor TEXT NOT NULL,
                action TEXT NOT NULL,
                detail TEXT NOT NULL,
                outcome TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_audit_at ON audit_log(at);
            CREATE TABLE IF NOT EXISTS settings (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS schedules (
                id TEXT PRIMARY KEY,
                title TEXT NOT NULL,
                kind TEXT NOT NULL,
                expression TEXT NOT NULL,
                payload TEXT NOT NULL,
                enabled INTEGER NOT NULL DEFAULT 1,
                next_run TEXT,
                last_run TEXT,
                created_at TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS usage_log (
                id TEXT PRIMARY KEY,
                at TEXT NOT NULL,
                provider TEXT NOT NULL,
                model TEXT NOT NULL,
                input_tokens INTEGER NOT NULL,
                output_tokens INTEGER NOT NULL,
                latency_ms INTEGER NOT NULL,
                ttft_ms INTEGER,
                task_id TEXT
            );
            "#,
        )?;
        // Lightweight migration for existing databases created before call_id
        // was added; a duplicate-column error is expected and harmless.
        let _ = conn.execute("ALTER TABLE approvals ADD COLUMN call_id TEXT", []);
        // Tasks gained an execution mode (fast/deep) after the first release.
        let _ = conn.execute("ALTER TABLE tasks ADD COLUMN mode TEXT NOT NULL DEFAULT 'deep'", []);
        // MCP servers gained an env map (API keys, tokens, proxies) in 0.4.2.
        let _ = conn.execute("ALTER TABLE mcp_servers ADD COLUMN env TEXT NOT NULL DEFAULT '{}'", []);
        // Messages form a tree so a session can be forked at any point.
        let _ = conn.execute("ALTER TABLE messages ADD COLUMN parent_id TEXT", []);
        let _ = conn.execute("ALTER TABLE sessions ADD COLUMN head_message_id TEXT", []);
        // Compaction records replace older messages in the model context while
        // the original rows stay untouched.
        conn.execute_batch(
            r#"
            CREATE TABLE IF NOT EXISTS compactions (
                id TEXT PRIMARY KEY,
                session_id TEXT NOT NULL,
                summary TEXT NOT NULL,
                first_kept_message_id TEXT,
                tokens_before INTEGER NOT NULL DEFAULT 0,
                created_at TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_compactions_session ON compactions(session_id, created_at);
            CREATE TABLE IF NOT EXISTS task_steering (
                id TEXT PRIMARY KEY,
                task_id TEXT NOT NULL,
                content TEXT NOT NULL,
                created_at TEXT NOT NULL,
                consumed INTEGER NOT NULL DEFAULT 0
            );
            CREATE INDEX IF NOT EXISTS idx_steering_task ON task_steering(task_id, consumed);
            "#,
        )?;
        Ok(Self { conn: Arc::new(Mutex::new(conn)) })
    }

    // ---------------- sessions ----------------

    pub fn create_session(&self, s: &Session) -> Result<()> {
        let c = self.conn.lock();
        c.execute(
            "INSERT INTO sessions(id,title,project,agent_id,created_at,updated_at,summary,archived)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
            params![s.id, s.title, s.project, s.agent_id, s.created_at.to_rfc3339(), s.updated_at.to_rfc3339(), s.summary, s.archived as i32],
        )?;
        Ok(())
    }

    pub fn save_session(&self, s: &Session) -> Result<()> {
        let c = self.conn.lock();
        c.execute(
            "INSERT INTO sessions(id,title,project,agent_id,created_at,updated_at,summary,archived)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8)
             ON CONFLICT(id) DO UPDATE SET title=excluded.title,project=excluded.project,agent_id=excluded.agent_id,
             updated_at=excluded.updated_at,summary=excluded.summary,archived=excluded.archived",
            params![s.id, s.title, s.project, s.agent_id, s.created_at.to_rfc3339(), s.updated_at.to_rfc3339(), s.summary, s.archived as i32],
        )?;
        Ok(())
    }

    pub fn get_session(&self, id: &str) -> Result<Option<Session>> {
        let c = self.conn.lock();
        let row = c
            .query_row(
                "SELECT id,title,project,agent_id,created_at,updated_at,summary,archived,head_message_id FROM sessions WHERE id=?1",
                params![id],
                map_session,
            )
            .optional()?;
        Ok(row)
    }

    pub fn list_sessions(&self, include_archived: bool) -> Result<Vec<Session>> {
        let c = self.conn.lock();
        let sql = if include_archived {
            "SELECT id,title,project,agent_id,created_at,updated_at,summary,archived,head_message_id FROM sessions ORDER BY updated_at DESC"
        } else {
            "SELECT id,title,project,agent_id,created_at,updated_at,summary,archived,head_message_id FROM sessions WHERE archived=0 ORDER BY updated_at DESC"
        };
        let mut stmt = c.prepare(sql)?;
        let rows = stmt.query_map([], map_session)?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    pub fn touch_session(&self, id: &str) -> Result<()> {
        let c = self.conn.lock();
        c.execute("UPDATE sessions SET updated_at=?2 WHERE id=?1", params![id, now().to_rfc3339()])?;
        Ok(())
    }

    pub fn delete_session(&self, id: &str) -> Result<()> {
        let mut c = self.conn.lock();
        let tx = c.transaction()?;
        // Approvals of the deleted tasks would otherwise stay pending forever
        // and make /api/approvals return rows that can no longer be resolved.
        tx.execute(
            "DELETE FROM approvals WHERE task_id IN (SELECT id FROM tasks WHERE session_id=?1)",
            params![id],
        )?;
        tx.execute("DELETE FROM messages WHERE session_id=?1", params![id])?;
        tx.execute("DELETE FROM task_events WHERE session_id=?1", params![id])?;
        tx.execute("DELETE FROM tasks WHERE session_id=?1", params![id])?;
        tx.execute("DELETE FROM sessions WHERE id=?1", params![id])?;
        tx.commit()?;
        Ok(())
    }

    // ---------------- messages ----------------

    pub fn add_message(&self, m: &Message) -> Result<()> {
        let c = self.conn.lock();
        // An explicit parent wins (a fork copies a path); otherwise the message
        // continues the active branch of its session: its current head.
        let parent = match &m.parent_id {
            Some(id) => Some(id.clone()),
            None => {
                let head: Option<String> = c
                    .query_row(
                        "SELECT head_message_id FROM sessions WHERE id=?1",
                        params![m.session_id],
                        |r| r.get::<_, Option<String>>(0),
                    )
                    .ok()
                    .flatten();
                head.or_else(|| {
                    c.query_row(
                        "SELECT id FROM messages WHERE session_id=?1 ORDER BY created_at DESC, rowid DESC LIMIT 1",
                        params![m.session_id],
                        |r| r.get::<_, String>(0),
                    )
                    .ok()
                })
            }
        };
        c.execute(
            "INSERT OR REPLACE INTO messages(id,session_id,parent_id,task_id,role,content,name,tool_calls,tool_call_id,created_at,tokens)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)",
            params![
                m.id, m.session_id, parent, m.task_id, role_str(m.role), m.content, m.name,
                serde_json::to_string(&m.tool_calls)?, m.tool_call_id, m.created_at.to_rfc3339(), m.tokens as i64
            ],
        )?;
        // The new message becomes the tip of the active branch.
        c.execute(
            "UPDATE sessions SET head_message_id=?1 WHERE id=?2",
            params![m.id, m.session_id],
        )?;
        Ok(())
    }

    /// Moves the active branch tip; new messages continue from there.
    pub fn set_head(&self, session_id: &str, message_id: Option<&str>) -> Result<()> {
        let c = self.conn.lock();
        if let Some(id) = message_id {
            let exists: Option<String> = c
                .query_row(
                    "SELECT id FROM messages WHERE id=?1 AND session_id=?2",
                    params![id, session_id],
                    |r| r.get(0),
                )
                .optional()?;
            if exists.is_none() {
                return Err(HarnessError::NotFound(format!("message {id}")));
            }
        }
        c.execute(
            "UPDATE sessions SET head_message_id=?1 WHERE id=?2",
            params![message_id, session_id],
        )?;
        Ok(())
    }

    pub fn list_messages(&self, session_id: &str, limit: usize) -> Result<Vec<Message>> {
        let c = self.conn.lock();
        // A session with an explicit branch tip returns that path only: moving
        // the tip back is how a user switches to another branch in place.
        let head: Option<String> = c
            .query_row(
                "SELECT head_message_id FROM sessions WHERE id=?1",
                params![session_id],
                |r| r.get::<_, Option<String>>(0),
            )
            .optional()?
            .flatten();
        if let Some(head_id) = head {
            let mut stmt = c.prepare(
                "SELECT id,session_id,parent_id,task_id,role,content,name,tool_calls,tool_call_id,created_at,tokens
                 FROM messages WHERE session_id=?1 ORDER BY created_at ASC, rowid ASC",
            )?;
            let all: Vec<Message> = stmt
                .query_map(params![session_id], map_message)?
                .collect::<std::result::Result<Vec<_>, _>>()?;
            let by_id: std::collections::HashMap<&str, &Message> =
                all.iter().map(|m| (m.id.as_str(), m)).collect();
            let mut path: Vec<Message> = Vec::new();
            let mut cursor = by_id.get(head_id.as_str()).copied();
            let mut guard = 0usize;
            while let Some(msg) = cursor {
                path.push(msg.clone());
                guard += 1;
                if guard > 10_000 {
                    break;
                }
                cursor = msg
                    .parent_id
                    .as_deref()
                    .and_then(|parent| by_id.get(parent).copied());
            }
            if !path.is_empty() {
                path.reverse();
                let start = path.len().saturating_sub(limit);
                return Ok(path[start..].to_vec());
            }
            let start = all.len().saturating_sub(limit);
            return Ok(all[start..].to_vec());
        }
        // LIMIT must keep the END of the conversation: a long session is
        // useless to both the model and the GUI if we return its first N
        // messages. Select the newest N, then restore chronological order.
        let mut stmt = c.prepare(
            "SELECT id,session_id,parent_id,task_id,role,content,name,tool_calls,tool_call_id,created_at,tokens,rid FROM (
                 SELECT rowid AS rid, id,session_id,parent_id,task_id,role,content,name,tool_calls,tool_call_id,created_at,tokens
                 FROM messages WHERE session_id=?1 ORDER BY created_at DESC, rowid DESC LIMIT ?2
             ) ORDER BY created_at ASC, rid ASC",
        )?;
        let rows = stmt.query_map(params![session_id, limit as i64], map_message)?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    pub fn messages_for_task(&self, task_id: &str) -> Result<Vec<Message>> {
        let c = self.conn.lock();
        let mut stmt = c.prepare(
            "SELECT id,session_id,parent_id,task_id,role,content,name,tool_calls,tool_call_id,created_at,tokens
             FROM messages WHERE task_id=?1 ORDER BY created_at ASC, rowid ASC",
        )?;
        let rows = stmt.query_map(params![task_id], map_message)?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    // ---------------- tasks ----------------

    pub fn save_task(&self, t: &Task) -> Result<()> {
        let c = self.conn.lock();
        c.execute(
            "INSERT INTO tasks(id,session_id,parent_id,agent_id,goal,status,mode,plan,current_step,iteration,input_tokens,output_tokens,
                created_at,updated_at,started_at,deadline_at,result,error,blocked_reason,approval_id,verify_rounds,no_progress_rounds,last_progress_at)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21,?22,?23)
             ON CONFLICT(id) DO UPDATE SET status=excluded.status,mode=excluded.mode,plan=excluded.plan,current_step=excluded.current_step,
                iteration=excluded.iteration,input_tokens=excluded.input_tokens,output_tokens=excluded.output_tokens,
                updated_at=excluded.updated_at,started_at=excluded.started_at,deadline_at=excluded.deadline_at,
                result=excluded.result,error=excluded.error,blocked_reason=excluded.blocked_reason,approval_id=excluded.approval_id,
                verify_rounds=excluded.verify_rounds,no_progress_rounds=excluded.no_progress_rounds,last_progress_at=excluded.last_progress_at",
            params![
                t.id, t.session_id, t.parent_id, t.agent_id, t.goal, t.status.as_str(),
                mode_str(t.mode),
                serde_json::to_string(&t.plan)?, t.current_step as i64, t.iteration as i64,
                t.input_tokens as i64, t.output_tokens as i64, t.created_at.to_rfc3339(), t.updated_at.to_rfc3339(),
                t.started_at.map(|d| d.to_rfc3339()), t.deadline_at.map(|d| d.to_rfc3339()),
                t.result, t.error, t.blocked_reason, t.approval_id, t.verify_rounds as i64,
                t.no_progress_rounds as i64, t.last_progress_at.map(|d| d.to_rfc3339())
            ],
        )?;
        Ok(())
    }

    // ---------------- steering ----------------

    /// Queues a message that the running task picks up before its next turn.
    pub fn add_steering(&self, task_id: &str, content: &str) -> Result<String> {
        let id = crate::model::new_id();
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO task_steering(id,task_id,content,created_at,consumed) VALUES(?1,?2,?3,?4,0)",
            params![id, task_id, content, crate::model::now().to_rfc3339()],
        )?;
        Ok(id)
    }

    /// Takes every pending message for the task and marks it consumed.
    pub fn take_steering(&self, task_id: &str) -> Result<Vec<String>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT id,content FROM task_steering WHERE task_id=?1 AND consumed=0 ORDER BY created_at ASC",
        )?;
        let rows: Vec<(String, String)> = stmt
            .query_map(params![task_id], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        for (id, _) in &rows {
            conn.execute("UPDATE task_steering SET consumed=1 WHERE id=?1", params![id])?;
        }
        Ok(rows.into_iter().map(|(_, content)| content).collect())
    }

    pub fn pending_steering(&self, task_id: &str) -> Result<usize> {
        let conn = self.conn.lock();
        let count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM task_steering WHERE task_id=?1 AND consumed=0",
            params![task_id],
            |r| r.get(0),
        )?;
        Ok(count as usize)
    }

    // ---------------- branches ----------------

    /// Creates a new session holding the branch that ends at the given message.
    /// The original session is untouched, so both alternatives stay available.
    pub fn fork_session(&self, session_id: &str, at_message_id: &str, title: &str) -> Result<Session> {
        let original = self
            .get_session(session_id)?
            .ok_or_else(|| HarnessError::NotFound(format!("session {session_id}")))?;
        let messages = self.list_messages(session_id, 10_000)?;
        let Some(position) = messages.iter().position(|m| m.id == at_message_id) else {
            return Err(HarnessError::NotFound(format!("message {at_message_id}")));
        };

        // Follow parent links when the chain is intact; older rows may lack
        // them, in which case the chronological prefix is the branch.
        let by_id: std::collections::HashMap<&str, &Message> =
            messages.iter().map(|m| (m.id.as_str(), m)).collect();
        let mut path: Vec<Message> = Vec::new();
        let mut cursor: Option<&Message> = Some(&messages[position]);
        let mut guard = 0;
        while let Some(msg) = cursor {
            path.push(msg.clone());
            guard += 1;
            if guard > 10_000 {
                break;
            }
            cursor = msg
                .parent_id
                .as_deref()
                .and_then(|parent| by_id.get(parent).copied());
        }
        if path.len() == 1 && position > 0 {
            path = messages[..=position].to_vec();
        }
        path.reverse();

        let mut session = Session::new(title, &original.agent_id);
        self.create_session(&session)?;
        let mut parent: Option<String> = None;
        for message in path {
            let mut copy = message.clone();
            copy.id = new_id();
            copy.session_id = session.id.clone();
            copy.parent_id = parent.clone();
            copy.task_id = None;
            self.add_message(&copy)?;
            parent = Some(copy.id.clone());
        }
        session.updated_at = now();
        self.touch_session(&session.id)?;
        Ok(session)
    }

    // ---------------- compactions ----------------

    pub fn save_compaction(&self, c: &Compaction) -> Result<()> {
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO compactions(id,session_id,summary,first_kept_message_id,tokens_before,created_at)
             VALUES(?1,?2,?3,?4,?5,?6)",
            params![
                c.id,
                c.session_id,
                c.summary,
                c.first_kept_message_id,
                c.tokens_before as i64,
                c.created_at.to_rfc3339()
            ],
        )?;
        Ok(())
    }

    pub fn latest_compaction(&self, session_id: &str) -> Result<Option<Compaction>> {
        let conn = self.conn.lock();
        let row = conn.query_row(
            "SELECT id,session_id,summary,first_kept_message_id,tokens_before,created_at
             FROM compactions WHERE session_id=?1 ORDER BY created_at DESC LIMIT 1",
            params![session_id],
            |r| {
                Ok(Compaction {
                    id: r.get(0)?,
                    session_id: r.get(1)?,
                    summary: r.get(2)?,
                    first_kept_message_id: r.get(3)?,
                    tokens_before: r.get::<_, i64>(4)? as usize,
                    created_at: dt(&r.get::<_, String>(5)?),
                })
            },
        )
        .optional()?;
        Ok(row)
    }

    pub fn get_task(&self, id: &str) -> Result<Option<Task>> {
        let c = self.conn.lock();
        let row = c
            .query_row("SELECT * FROM tasks WHERE id=?1", params![id], map_task)
            .optional()?;
        Ok(row)
    }

    pub fn list_tasks(&self, limit: usize) -> Result<Vec<Task>> {
        let c = self.conn.lock();
        let mut stmt = c.prepare("SELECT * FROM tasks ORDER BY created_at DESC LIMIT ?1")?;
        let rows = stmt.query_map(params![limit as i64], map_task)?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    pub fn count_children(&self, parent_id: &str) -> Result<usize> {
        let c = self.conn.lock();
        let n: i64 = c.query_row("SELECT COUNT(*) FROM tasks WHERE parent_id=?1", params![parent_id], |r| r.get(0))?;
        Ok(n as usize)
    }

    pub fn active_tasks(&self) -> Result<Vec<Task>> {
        let c = self.conn.lock();
        let mut stmt = c.prepare(
            "SELECT * FROM tasks WHERE status IN ('CREATED','PLANNING','RUNNING','VERIFYING','WAITING_APPROVAL','PAUSED') ORDER BY created_at ASC",
        )?;
        let rows = stmt.query_map([], map_task)?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    // ---------------- events ----------------

    pub fn add_event(&self, e: &TaskEvent) -> Result<()> {
        let c = self.conn.lock();
        c.execute(
            "INSERT INTO task_events(id,task_id,session_id,kind,data,created_at) VALUES(?1,?2,?3,?4,?5,?6)",
            params![e.id, e.task_id, e.session_id, e.kind, serde_json::to_string(&e.data)?, e.created_at.to_rfc3339()],
        )?;
        Ok(())
    }

    pub fn list_events(&self, task_id: &str, after_seq: i64, limit: usize) -> Result<Vec<(i64, TaskEvent)>> {
        let c = self.conn.lock();
        let mut stmt = c.prepare(
            "SELECT seq,id,task_id,session_id,kind,data,created_at FROM task_events WHERE task_id=?1 AND seq>?2 ORDER BY seq ASC LIMIT ?3",
        )?;
        let rows = stmt.query_map(params![task_id, after_seq, limit as i64], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                TaskEvent {
                    id: r.get(1)?,
                    task_id: r.get(2)?,
                    session_id: r.get(3)?,
                    kind: r.get(4)?,
                    data: serde_json::from_str(&r.get::<_, String>(5)?).unwrap_or(Value::Null),
                    created_at: dt(&r.get::<_, String>(6)?),
                },
            ))
        })?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    /// All persisted runtime events of one session, oldest first. Used by the
    /// GUI to rebuild the action feed when a saved conversation is opened.
    pub fn list_session_events(&self, session_id: &str, limit: usize) -> Result<Vec<(i64, TaskEvent)>> {
        let c = self.conn.lock();
        let mut stmt = c.prepare(
            "SELECT seq,id,task_id,session_id,kind,data,created_at FROM task_events
             WHERE session_id=?1 ORDER BY seq ASC LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![session_id, limit as i64], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                TaskEvent {
                    id: r.get(1)?,
                    task_id: r.get(2)?,
                    session_id: r.get(3)?,
                    kind: r.get(4)?,
                    data: serde_json::from_str(&r.get::<_, String>(5)?).unwrap_or(Value::Null),
                    created_at: dt(&r.get::<_, String>(6)?),
                },
            ))
        })?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    // ---------------- memory ----------------

    pub fn upsert_memory(&self, m: &MemoryRecord) -> Result<()> {
        let mut c = self.conn.lock();
        let tx = c.transaction()?;
        tx.execute(
            "INSERT INTO memory(id,kind,text,source,trust,created_at,updated_at,uses)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8)
             ON CONFLICT(id) DO UPDATE SET kind=excluded.kind,text=excluded.text,source=excluded.source,
                trust=excluded.trust,updated_at=excluded.updated_at,uses=excluded.uses,
                embedding=CASE WHEN memory.text=excluded.text THEN memory.embedding ELSE NULL END",
            params![m.id, m.kind, m.text, m.source, m.trust.as_str(), m.created_at.to_rfc3339(), m.updated_at.to_rfc3339(), m.uses as i64],
        )?;
        tx.execute("DELETE FROM memory_fts WHERE id=?1", params![m.id])?;
        tx.execute(
            "INSERT INTO memory_fts(id,text,kind) VALUES(?1,?2,?3)",
            params![m.id, m.text, m.kind],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn set_memory_embedding(&self, id: &str, embedding: &[f32]) -> Result<()> {
        let c = self.conn.lock();
        c.execute("UPDATE memory SET embedding=?2 WHERE id=?1", params![id, serde_json::to_string(embedding)?])?;
        Ok(())
    }

    pub fn get_memory(&self, id: &str) -> Result<Option<MemoryRecord>> {
        let c = self.conn.lock();
        Ok(c.query_row(
            "SELECT id,kind,text,source,trust,created_at,updated_at,uses FROM memory WHERE id=?1",
            params![id],
            map_memory,
        )
        .optional()?)
    }

    pub fn list_memory(&self, limit: usize) -> Result<Vec<MemoryRecord>> {
        let c = self.conn.lock();
        let mut stmt = c.prepare(
            "SELECT id,kind,text,source,trust,created_at,updated_at,uses FROM memory ORDER BY updated_at DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit as i64], map_memory)?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    pub fn delete_memory(&self, id: &str) -> Result<()> {
        let mut c = self.conn.lock();
        let tx = c.transaction()?;
        tx.execute("DELETE FROM memory WHERE id=?1", params![id])?;
        tx.execute("DELETE FROM memory_fts WHERE id=?1", params![id])?;
        tx.commit()?;
        Ok(())
    }

    pub fn update_memory_trust(&self, id: &str, trust: TrustLevel) -> Result<()> {
        let c = self.conn.lock();
        c.execute(
            "UPDATE memory SET trust=?2, updated_at=?3 WHERE id=?1",
            params![id, trust.as_str(), now().to_rfc3339()],
        )?;
        Ok(())
    }

    pub fn search_memory_fts(&self, query: &str, limit: usize) -> Result<Vec<MemoryRecord>> {
        let c = self.conn.lock();
        let fts_query = sanitize_fts(query);
        if fts_query.is_empty() {
            return Ok(Vec::new());
        }
        let mut stmt = c.prepare(
            "SELECT m.id,m.kind,m.text,m.source,m.trust,m.created_at,m.updated_at,m.uses
             FROM memory_fts f JOIN memory m ON m.id=f.id
             WHERE memory_fts MATCH ?1 ORDER BY bm25(memory_fts) LIMIT ?2",
        )?;
        let result = match stmt.query_map(params![fts_query, limit as i64], map_memory) {
            Ok(rows) => Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?),
            Err(_) => {
                let like = format!("%{}%", query.replace('%', ""));
                let mut stmt2 = c.prepare(
                    "SELECT id,kind,text,source,trust,created_at,updated_at,uses FROM memory WHERE text LIKE ?1 ORDER BY updated_at DESC LIMIT ?2",
                )?;
                let rows = stmt2.query_map(params![like, limit as i64], map_memory)?;
                Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
            }
        };
        result
    }

    pub fn memory_with_embeddings(&self, limit: usize) -> Result<Vec<(MemoryRecord, Vec<f32>)>> {
        let c = self.conn.lock();
        let mut stmt = c.prepare(
            "SELECT id,kind,text,source,trust,created_at,updated_at,uses,embedding FROM memory
             WHERE embedding IS NOT NULL ORDER BY updated_at DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit as i64], |r| {
            let m = map_memory(r)?;
            let emb: Option<String> = r.get(8)?;
            let vec = emb
                .and_then(|s| serde_json::from_str::<Vec<f32>>(&s).ok())
                .unwrap_or_default();
            Ok((m, vec))
        })?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    // ---------------- approvals ----------------

    pub fn create_approval(&self, a: &ApprovalRequest) -> Result<()> {
        let c = self.conn.lock();
        c.execute(
            "INSERT INTO approvals(id,task_id,tool,call_id,arguments,reason,status,created_at,resolved_at,remember)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
            params![
                a.id, a.task_id, a.tool, a.call_id, serde_json::to_string(&a.arguments)?, a.reason,
                approval_str(a.status), a.created_at.to_rfc3339(), a.resolved_at.map(|d| d.to_rfc3339()), a.remember as i32
            ],
        )?;
        Ok(())
    }

    pub fn get_approval(&self, id: &str) -> Result<Option<ApprovalRequest>> {
        let c = self.conn.lock();
        Ok(c.query_row(
            "SELECT id,task_id,tool,arguments,reason,status,created_at,resolved_at,remember,call_id FROM approvals WHERE id=?1",
            params![id],
            map_approval,
        )
        .optional()?)
    }

    pub fn resolve_approval(&self, id: &str, approved: bool, remember: bool) -> Result<()> {
        let c = self.conn.lock();
        c.execute(
            "UPDATE approvals SET status=?2,resolved_at=?3,remember=?4 WHERE id=?1",
            params![
                id,
                if approved { "approved" } else { "denied" },
                now().to_rfc3339(),
                remember as i32
            ],
        )?;
        Ok(())
    }

    pub fn pending_approvals(&self) -> Result<Vec<ApprovalRequest>> {
        let c = self.conn.lock();
        let mut stmt = c.prepare(
            "SELECT id,task_id,tool,arguments,reason,status,created_at,resolved_at,remember,call_id FROM approvals WHERE status='pending' ORDER BY created_at ASC",
        )?;
        let rows = stmt.query_map([], map_approval)?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    // ---------------- audit ----------------

    pub fn audit(&self, actor: &str, action: &str, detail: Value, outcome: &str) -> Result<()> {
        let c = self.conn.lock();
        c.execute(
            "INSERT INTO audit_log(id,at,actor,action,detail,outcome) VALUES(?1,?2,?3,?4,?5,?6)",
            params![new_id(), now().to_rfc3339(), actor, action, serde_json::to_string(&detail)?, outcome],
        )?;
        Ok(())
    }

    pub fn list_audit(&self, limit: usize) -> Result<Vec<Value>> {
        let c = self.conn.lock();
        let mut stmt = c.prepare("SELECT at,actor,action,detail,outcome FROM audit_log ORDER BY at DESC LIMIT ?1")?;
        let rows = stmt.query_map(params![limit as i64], |r| {
            let detail: String = r.get(3)?;
            Ok(serde_json::json!({
                "at": r.get::<_, String>(0)?,
                "actor": r.get::<_, String>(1)?,
                "action": r.get::<_, String>(2)?,
                "detail": serde_json::from_str::<Value>(&detail).unwrap_or(Value::Null),
                "outcome": r.get::<_, String>(4)?,
            }))
        })?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    // ---------------- mcp / secrets / settings ----------------

    pub fn list_mcp_servers(&self) -> Result<Vec<Value>> {
        let c = self.conn.lock();
        let mut stmt = c.prepare("SELECT id,name,transport,command,args,url,headers,env,enabled FROM mcp_servers ORDER BY name")?;
        let rows = stmt.query_map([], |r| {
            Ok(serde_json::json!({
                "id": r.get::<_, String>(0)?,
                "name": r.get::<_, String>(1)?,
                "transport": r.get::<_, String>(2)?,
                "command": r.get::<_, Option<String>>(3)?,
                "args": serde_json::from_str::<Value>(&r.get::<_, String>(4)?).unwrap_or(Value::Array(vec![])),
                "url": r.get::<_, Option<String>>(5)?,
                "headers": serde_json::from_str::<Value>(&r.get::<_, String>(6)?).unwrap_or(Value::Object(Default::default())),
                "env": serde_json::from_str::<Value>(&r.get::<_, String>(7)?).unwrap_or(Value::Object(Default::default())),
                "enabled": r.get::<_, i64>(8)? != 0,
            }))
        })?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    pub fn put_mcp_server(
        &self,
        id: &str,
        name: &str,
        transport: &str,
        command: Option<&str>,
        args: &Value,
        url: Option<&str>,
        headers: &Value,
        env: &Value,
    ) -> Result<()> {
        let c = self.conn.lock();
        c.execute(
            "INSERT INTO mcp_servers(id,name,transport,command,args,url,headers,env,enabled,created_at,updated_at)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,1,?9,?9)
             ON CONFLICT(id) DO UPDATE SET name=excluded.name,transport=excluded.transport,command=excluded.command,
             args=excluded.args,url=excluded.url,headers=excluded.headers,env=excluded.env,updated_at=excluded.updated_at",
            params![id, name, transport, command, serde_json::to_string(args)?, url, serde_json::to_string(headers)?, serde_json::to_string(env)?, now().to_rfc3339()],
        )?;
        Ok(())
    }

    pub fn set_mcp_enabled(&self, id: &str, enabled: bool) -> Result<()> {
        let c = self.conn.lock();
        c.execute("UPDATE mcp_servers SET enabled=?2, updated_at=?3 WHERE id=?1", params![id, enabled as i32, now().to_rfc3339()])?;
        Ok(())
    }

    pub fn delete_mcp_server(&self, id: &str) -> Result<()> {
        let c = self.conn.lock();
        c.execute("DELETE FROM mcp_servers WHERE id=?1", params![id])?;
        Ok(())
    }

    pub fn set_secret(&self, name: &str, blob: &[u8]) -> Result<()> {
        let c = self.conn.lock();
        c.execute(
            "INSERT INTO secrets(name,blob,updated_at) VALUES(?1,?2,?3)
             ON CONFLICT(name) DO UPDATE SET blob=excluded.blob,updated_at=excluded.updated_at",
            params![name, blob, now().to_rfc3339()],
        )?;
        Ok(())
    }

    pub fn get_secret(&self, name: &str) -> Result<Option<Vec<u8>>> {
        let c = self.conn.lock();
        Ok(c.query_row("SELECT blob FROM secrets WHERE name=?1", params![name], |r| r.get(0))
            .optional()?)
    }

    pub fn delete_secret(&self, name: &str) -> Result<()> {
        let c = self.conn.lock();
        c.execute("DELETE FROM secrets WHERE name=?1", params![name])?;
        Ok(())
    }

    pub fn set_setting(&self, key: &str, value: &str) -> Result<()> {
        let c = self.conn.lock();
        c.execute(
            "INSERT INTO settings(key,value) VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    pub fn get_setting(&self, key: &str) -> Result<Option<String>> {
        let c = self.conn.lock();
        Ok(c.query_row("SELECT value FROM settings WHERE key=?1", params![key], |r| r.get(0)).optional()?)
    }

    // ---------------- schedules ----------------

    pub fn put_schedule(&self, s: &crate::scheduler::Schedule) -> Result<()> {
        let c = self.conn.lock();
        c.execute(
            "INSERT INTO schedules(id,title,kind,expression,payload,enabled,next_run,last_run,created_at)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)
             ON CONFLICT(id) DO UPDATE SET title=excluded.title,kind=excluded.kind,expression=excluded.expression,
             payload=excluded.payload,enabled=excluded.enabled,next_run=excluded.next_run,last_run=excluded.last_run",
            params![
                s.id, s.title, s.kind, s.expression, serde_json::to_string(&s.payload)?, s.enabled as i32,
                s.next_run.map(|d| d.to_rfc3339()), s.last_run.map(|d| d.to_rfc3339()), s.created_at.to_rfc3339()
            ],
        )?;
        Ok(())
    }

    pub fn list_schedules(&self) -> Result<Vec<crate::scheduler::Schedule>> {
        let c = self.conn.lock();
        let mut stmt = c.prepare("SELECT id,title,kind,expression,payload,enabled,next_run,last_run,created_at FROM schedules ORDER BY created_at DESC")?;
        let rows = stmt.query_map([], map_schedule)?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    pub fn due_schedules(&self, at: chrono::DateTime<chrono::Utc>) -> Result<Vec<crate::scheduler::Schedule>> {
        let c = self.conn.lock();
        let mut stmt = c.prepare(
            "SELECT id,title,kind,expression,payload,enabled,next_run,last_run,created_at FROM schedules
             WHERE enabled=1 AND next_run IS NOT NULL AND next_run<=?1 ORDER BY next_run ASC",
        )?;
        let rows = stmt.query_map(params![at.to_rfc3339()], map_schedule)?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    pub fn mark_schedule_run(&self, id: &str, last: chrono::DateTime<chrono::Utc>, next: Option<chrono::DateTime<chrono::Utc>>) -> Result<()> {
        let c = self.conn.lock();
        c.execute(
            "UPDATE schedules SET last_run=?2,next_run=?3,enabled=CASE WHEN ?3 IS NULL THEN 0 ELSE enabled END WHERE id=?1",
            params![id, last.to_rfc3339(), next.map(|d| d.to_rfc3339())],
        )?;
        Ok(())
    }

    pub fn set_schedule_enabled(&self, id: &str, enabled: bool) -> Result<()> {
        let c = self.conn.lock();
        c.execute("UPDATE schedules SET enabled=?2 WHERE id=?1", params![id, enabled as i32])?;
        Ok(())
    }

    pub fn delete_schedule(&self, id: &str) -> Result<()> {
        let c = self.conn.lock();
        c.execute("DELETE FROM schedules WHERE id=?1", params![id])?;
        Ok(())
    }

    // ---------------- usage / metrics ----------------

    pub fn log_usage(&self, provider: &str, model: &str, input: u64, output: u64, latency_ms: u64, ttft_ms: Option<u64>, task_id: Option<&str>) -> Result<()> {
        let c = self.conn.lock();
        c.execute(
            "INSERT INTO usage_log(id,at,provider,model,input_tokens,output_tokens,latency_ms,ttft_ms,task_id)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)",
            params![new_id(), now().to_rfc3339(), provider, model, input as i64, output as i64, latency_ms as i64, ttft_ms.map(|v| v as i64), task_id],
        )?;
        Ok(())
    }

    pub fn usage_summary(&self) -> Result<Value> {
        let c = self.conn.lock();
        let (calls, input, output): (i64, i64, i64) = c.query_row(
            "SELECT COUNT(*), COALESCE(SUM(input_tokens),0), COALESCE(SUM(output_tokens),0) FROM usage_log",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        let avg_ttft: Option<f64> = c.query_row(
            "SELECT AVG(ttft_ms) FROM usage_log WHERE ttft_ms IS NOT NULL", [], |r| r.get(0)
        ).optional()?.flatten();
        Ok(serde_json::json!({
            "calls": calls,
            "input_tokens": input,
            "output_tokens": output,
            "avg_ttft_ms": avg_ttft,
        }))
    }

    pub fn counts(&self) -> Result<Value> {
        let c = self.conn.lock();
        let sessions: i64 = c.query_row("SELECT COUNT(*) FROM sessions", [], |r| r.get(0))?;
        let tasks: i64 = c.query_row("SELECT COUNT(*) FROM tasks", [], |r| r.get(0))?;
        let active: i64 = c.query_row("SELECT COUNT(*) FROM tasks WHERE status IN ('CREATED','PLANNING','RUNNING','VERIFYING','WAITING_APPROVAL')", [], |r| r.get(0))?;
        let memory: i64 = c.query_row("SELECT COUNT(*) FROM memory", [], |r| r.get(0))?;
        let pending: i64 = c.query_row("SELECT COUNT(*) FROM approvals WHERE status='pending'", [], |r| r.get(0))?;
        Ok(serde_json::json!({
            "sessions": sessions, "tasks": tasks, "active_tasks": active,
            "memory": memory, "pending_approvals": pending
        }))
    }
}

fn sanitize_fts(q: &str) -> String {
    let tokens: Vec<String> = q
        .split(|c: char| !c.is_alphanumeric() && c != '_' && c != '-')
        .filter(|t| t.chars().count() >= 2)
        .take(12)
        .map(|t| format!("\"{}\"", t.replace('"', "")))
        .collect();
    tokens.join(" OR ")
}

fn role_str(r: Role) -> &'static str {
    match r {
        Role::System => "system",
        Role::User => "user",
        Role::Assistant => "assistant",
        Role::Tool => "tool",
    }
}
fn parse_role(s: &str) -> Role {
    match s {
        "system" => Role::System,
        "assistant" => Role::Assistant,
        "tool" => Role::Tool,
        _ => Role::User,
    }
}
fn approval_str(s: ApprovalStatus) -> &'static str {
    match s {
        ApprovalStatus::Pending => "pending",
        ApprovalStatus::Approved => "approved",
        ApprovalStatus::Denied => "denied",
        ApprovalStatus::Expired => "expired",
    }
}
fn parse_approval(s: &str) -> ApprovalStatus {
    match s {
        "approved" => ApprovalStatus::Approved,
        "denied" => ApprovalStatus::Denied,
        "expired" => ApprovalStatus::Expired,
        _ => ApprovalStatus::Pending,
    }
}
fn parse_trust(s: &str) -> TrustLevel {
    match s {
        "trusted" => TrustLevel::Trusted,
        "validated" => TrustLevel::Validated,
        _ => TrustLevel::Candidate,
    }
}

fn map_session(r: &Row<'_>) -> rusqlite::Result<Session> {
    Ok(Session {
        id: r.get(0)?,
        title: r.get(1)?,
        project: r.get(2)?,
        agent_id: r.get(3)?,
        created_at: dt(&r.get::<_, String>(4)?),
        updated_at: dt(&r.get::<_, String>(5)?),
        summary: r.get(6)?,
        archived: r.get::<_, i64>(7)? != 0,
        head_message_id: r.get("head_message_id").ok().flatten(),
    })
}

fn map_message(r: &Row<'_>) -> rusqlite::Result<Message> {
    let tc: String = r.get("tool_calls")?;
    Ok(Message {
        id: r.get("id")?,
        session_id: r.get("session_id")?,
        parent_id: r.get("parent_id").ok().flatten(),
        task_id: r.get("task_id")?,
        role: parse_role(&r.get::<_, String>("role")?),
        content: r.get("content")?,
        name: r.get("name")?,
        tool_calls: serde_json::from_str(&tc).unwrap_or_default(),
        tool_call_id: r.get("tool_call_id")?,
        created_at: dt(&r.get::<_, String>("created_at")?),
        tokens: r.get::<_, i64>("tokens")? as usize,
    })
}

fn mode_str(mode: TaskMode) -> &'static str {
    match mode {
        TaskMode::Fast => "fast",
        TaskMode::Deep => "deep",
    }
}

fn map_task(r: &Row<'_>) -> rusqlite::Result<Task> {
    let plan: String = r.get("plan")?;
    Ok(Task {
        id: r.get("id")?,
        session_id: r.get("session_id")?,
        parent_id: r.get("parent_id")?,
        agent_id: r.get("agent_id")?,
        goal: r.get("goal")?,
        status: match r.get::<_, String>("status")?.as_str() {
            "PLANNING" => TaskStatus::Planning,
            "RUNNING" => TaskStatus::Running,
            "VERIFYING" => TaskStatus::Verifying,
            "COMPLETED" => TaskStatus::Completed,
            "PAUSED" => TaskStatus::Paused,
            "WAITING_APPROVAL" => TaskStatus::WaitingApproval,
            "FAILED" => TaskStatus::Failed,
            "BLOCKED" => TaskStatus::Blocked,
            "CANCELLED" => TaskStatus::Cancelled,
            _ => TaskStatus::Created,
        },
        mode: match r.get::<_, Option<String>>("mode")?.as_deref() {
            Some("fast") => TaskMode::Fast,
            _ => TaskMode::Deep,
        },
        plan: serde_json::from_str(&plan).unwrap_or_default(),
        current_step: r.get::<_, i64>("current_step")? as usize,
        iteration: r.get::<_, i64>("iteration")? as u32,
        input_tokens: r.get::<_, i64>("input_tokens")? as u64,
        output_tokens: r.get::<_, i64>("output_tokens")? as u64,
        created_at: dt(&r.get::<_, String>("created_at")?),
        updated_at: dt(&r.get::<_, String>("updated_at")?),
        started_at: opt_dt(r.get("started_at")?),
        deadline_at: opt_dt(r.get("deadline_at")?),
        result: r.get("result")?,
        error: r.get("error")?,
        blocked_reason: r.get("blocked_reason")?,
        approval_id: r.get("approval_id")?,
        verify_rounds: r.get::<_, i64>("verify_rounds")? as u32,
        no_progress_rounds: r.get::<_, i64>("no_progress_rounds")? as u32,
        last_progress_at: opt_dt(r.get("last_progress_at")?),
    })
}

fn map_memory(r: &Row<'_>) -> rusqlite::Result<MemoryRecord> {
    Ok(MemoryRecord {
        id: r.get(0)?,
        kind: r.get(1)?,
        text: r.get(2)?,
        source: r.get(3)?,
        trust: parse_trust(&r.get::<_, String>(4)?),
        created_at: dt(&r.get::<_, String>(5)?),
        updated_at: dt(&r.get::<_, String>(6)?),
        uses: r.get::<_, i64>(7)? as u64,
        score: None,
    })
}

fn map_schedule(r: &Row<'_>) -> rusqlite::Result<crate::scheduler::Schedule> {
    let payload: String = r.get(4)?;
    Ok(crate::scheduler::Schedule {
        id: r.get(0)?,
        title: r.get(1)?,
        kind: r.get(2)?,
        expression: r.get(3)?,
        payload: serde_json::from_str(&payload).unwrap_or(Value::Null),
        enabled: r.get::<_, i64>(5)? != 0,
        next_run: opt_dt(r.get(6)?),
        last_run: opt_dt(r.get(7)?),
        created_at: dt(&r.get::<_, String>(8)?),
    })
}

fn map_approval(r: &Row<'_>) -> rusqlite::Result<ApprovalRequest> {
    let args: String = r.get(3)?;
    Ok(ApprovalRequest {
        id: r.get(0)?,
        task_id: r.get(1)?,
        tool: r.get(2)?,
        call_id: r.get(9)?,
        arguments: serde_json::from_str(&args).unwrap_or(Value::Null),
        reason: r.get(4)?,
        status: parse_approval(&r.get::<_, String>(5)?),
        created_at: dt(&r.get::<_, String>(6)?),
        resolved_at: opt_dt(r.get(7)?),
        remember: r.get::<_, i64>(8)? != 0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_task_roundtrip() {
        let s = Store::open_in_memory().unwrap();
        let sess = Session::new("test", "orchestrator");
        s.create_session(&sess).unwrap();
        assert_eq!(s.list_sessions(false).unwrap().len(), 1);
        let mut t = Task::new(&sess.id, "orchestrator", "do it");
        t.status = TaskStatus::Running;
        s.save_task(&t).unwrap();
        let got = s.get_task(&t.id).unwrap().unwrap();
        assert_eq!(got.status, TaskStatus::Running);
        assert_eq!(got.goal, "do it");
        t.status = TaskStatus::Completed;
        s.save_task(&t).unwrap();
        assert_eq!(s.get_task(&t.id).unwrap().unwrap().status, TaskStatus::Completed);
    }

    #[test]
    fn list_messages_keeps_the_newest_window() {
        let s = Store::open_in_memory().unwrap();
        let sess = Session::new("long", "orchestrator");
        s.create_session(&sess).unwrap();
        for i in 0..40 {
            let m = Message::new(&sess.id, Role::User, format!("message {i}"));
            s.add_message(&m).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        let last = s.list_messages(&sess.id, 10).unwrap();
        assert_eq!(last.len(), 10);
        // Newest window, still in chronological order.
        assert_eq!(last[9].content, "message 39");
        assert_eq!(last[0].content, "message 30");
        // The unbounded read is unaffected.
        assert_eq!(s.list_messages(&sess.id, 1000).unwrap().len(), 40);
    }

    #[test]
    fn session_events_are_listed_per_session() {
        let s = Store::open_in_memory().unwrap();
        let first = Session::new("first", "orchestrator");
        let second = Session::new("second", "orchestrator");
        s.create_session(&first).unwrap();
        s.create_session(&second).unwrap();
        let mut event = TaskEvent {
            id: new_id(),
            task_id: Some("task-1".into()),
            session_id: Some(first.id.clone()),
            kind: "tool.started".into(),
            data: serde_json::json!({"tool": "shell_run", "call_id": "c1"}),
            created_at: now(),
        };
        s.add_event(&event).unwrap();
        event.id = new_id();
        event.session_id = Some(second.id.clone());
        s.add_event(&event).unwrap();

        let events = s.list_session_events(&first.id, 100).unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].1.kind, "tool.started");
        assert_eq!(events[0].1.data["call_id"], "c1");
    }

    #[test]
    fn memory_search_works() {
        let s = Store::open_in_memory().unwrap();
        let mut m = MemoryRecord {
            id: new_id(), kind: "project".into(), text: "Проект DaVinchi использует Rust".into(),
            source: "test".into(), trust: TrustLevel::Candidate,
            created_at: now(), updated_at: now(), uses: 0, score: None,
        };
        s.upsert_memory(&m).unwrap();
        let hits = s.search_memory_fts("Rust", 10).unwrap();
        assert_eq!(hits.len(), 1);
        m.trust = TrustLevel::Trusted;
        s.upsert_memory(&m).unwrap();
        s.delete_memory(&m.id).unwrap();
        assert!(s.search_memory_fts("Rust", 10).unwrap().is_empty());
    }

    #[test]
    fn approvals_roundtrip() {
        let s = Store::open_in_memory().unwrap();
        let a = ApprovalRequest {
            id: new_id(), task_id: "t".into(), tool: "shell_run".into(),
            call_id: Some("call_1".into()),
            arguments: serde_json::json!({"command":"dir"}), reason: "test".into(),
            status: ApprovalStatus::Pending, created_at: now(), resolved_at: None, remember: false,
        };
        s.create_approval(&a).unwrap();
        assert_eq!(s.pending_approvals().unwrap().len(), 1);
        s.resolve_approval(&a.id, true, true).unwrap();
        assert!(s.pending_approvals().unwrap().is_empty());
        assert_eq!(s.get_approval(&a.id).unwrap().unwrap().status, ApprovalStatus::Approved);
    }

    #[test]
    fn moving_the_head_switches_the_branch_in_place() {
        let s = Store::open_in_memory().unwrap();
        let sess = Session::new("branch", "orchestrator");
        s.create_session(&sess).unwrap();
        let m1 = Message::new(&sess.id, Role::User, "one");
        s.add_message(&m1).unwrap();
        let m2 = Message::new(&sess.id, Role::Assistant, "two");
        s.add_message(&m2).unwrap();
        let m3 = Message::new(&sess.id, Role::User, "three");
        s.add_message(&m3).unwrap();
        assert_eq!(s.list_messages(&sess.id, 100).unwrap().len(), 3);

        // Move the tip back to the first message: the path shrinks to it.
        s.set_head(&sess.id, Some(&m1.id)).unwrap();
        assert_eq!(s.list_messages(&sess.id, 100).unwrap().len(), 1);

        // A new message continues from the moved tip, not from the old end.
        let m4 = Message::new(&sess.id, Role::User, "four");
        s.add_message(&m4).unwrap();
        let path = s.list_messages(&sess.id, 100).unwrap();
        assert_eq!(path.len(), 2);
        assert_eq!(path[1].content, "four");
        assert_eq!(path[1].parent_id.as_deref(), Some(m1.id.as_str()));

        // The first branch is still in the database and can be restored.
        s.set_head(&sess.id, Some(&m3.id)).unwrap();
        let restored = s.list_messages(&sess.id, 100).unwrap();
        assert_eq!(restored.len(), 3);
        assert_eq!(restored[2].content, "three");
    }

    #[test]
    fn unknown_head_message_is_rejected() {
        let s = Store::open_in_memory().unwrap();
        let sess = Session::new("branch", "orchestrator");
        s.create_session(&sess).unwrap();
        assert!(s.set_head(&sess.id, Some("nope")).is_err());
    }

    #[test]
    fn fork_copies_the_branch_ending_at_a_message() {
        let s = Store::open_in_memory().unwrap();
        let sess = Session::new("orig", "orchestrator");
        s.create_session(&sess).unwrap();
        let m1 = Message::new(&sess.id, Role::User, "one");
        s.add_message(&m1).unwrap();
        let m2 = Message::new(&sess.id, Role::Assistant, "two");
        s.add_message(&m2).unwrap();
        let m3 = Message::new(&sess.id, Role::User, "three");
        s.add_message(&m3).unwrap();

        let fork = s.fork_session(&sess.id, &m2.id, "branch").unwrap();
        let copied = s.list_messages(&fork.id, 100).unwrap();
        assert_eq!(copied.len(), 2);
        assert_eq!(copied[0].content, "one");
        assert_eq!(copied[1].content, "two");
        assert_eq!(copied[1].parent_id.as_deref(), Some(copied[0].id.as_str()));
        assert_eq!(s.list_messages(&sess.id, 100).unwrap().len(), 3);
    }

    #[test]
    fn steering_messages_are_taken_once() {
        let s = Store::open_in_memory().unwrap();
        let sess = Session::new("steer", "orchestrator");
        s.create_session(&sess).unwrap();
        let task = Task::new(&sess.id, "orchestrator", "work");
        s.save_task(&task).unwrap();
        s.add_steering(&task.id, "first").unwrap();
        s.add_steering(&task.id, "second").unwrap();
        assert_eq!(s.pending_steering(&task.id).unwrap(), 2);
        assert_eq!(
            s.take_steering(&task.id).unwrap(),
            vec!["first".to_string(), "second".to_string()]
        );
        assert_eq!(s.pending_steering(&task.id).unwrap(), 0);
        assert!(s.take_steering(&task.id).unwrap().is_empty());
    }

    #[test]
    fn compaction_roundtrip_keeps_the_latest_boundary() {
        let s = Store::open_in_memory().unwrap();
        let sess = Session::new("cmp", "orchestrator");
        s.create_session(&sess).unwrap();
        let first = Compaction {
            id: "c1".into(),
            session_id: sess.id.clone(),
            summary: "old".into(),
            first_kept_message_id: Some("m1".into()),
            tokens_before: 100,
            created_at: now(),
        };
        s.save_compaction(&first).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(2));
        let second = Compaction {
            id: "c2".into(),
            session_id: sess.id.clone(),
            summary: "new".into(),
            first_kept_message_id: None,
            tokens_before: 200,
            created_at: now(),
        };
        s.save_compaction(&second).unwrap();
        let latest = s.latest_compaction(&sess.id).unwrap().unwrap();
        assert_eq!(latest.id, "c2");
        assert_eq!(latest.tokens_before, 200);
    }

    #[test]
    fn task_mode_survives_the_database() {
        let s = Store::open_in_memory().unwrap();
        let sess = Session::new("mode", "orchestrator");
        s.create_session(&sess).unwrap();
        let mut task = Task::new(&sess.id, "orchestrator", "fast one");
        task.mode = TaskMode::Fast;
        s.save_task(&task).unwrap();
        assert_eq!(s.get_task(&task.id).unwrap().unwrap().mode, TaskMode::Fast);
    }
}
