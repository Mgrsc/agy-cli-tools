use anyhow::{Context, Result};
use rusqlite::Connection;
use std::path::Path;
use std::time::Duration;

const SCHEMA_VERSION: i64 = 2;

const SCHEMA_SQL: &str = r#"
PRAGMA journal_mode = WAL;
PRAGMA synchronous = NORMAL;
PRAGMA foreign_keys = OFF;

CREATE TABLE IF NOT EXISTS indexed_files (
    path TEXT PRIMARY KEY,
    kind TEXT NOT NULL,
    inode INTEGER NOT NULL DEFAULT 0,
    file_size INTEGER NOT NULL DEFAULT 0,
    mtime_ns INTEGER NOT NULL DEFAULT 0,
    byte_offset INTEGER NOT NULL DEFAULT 0,
    updated_at INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS sessions (
    conversation_id TEXT PRIMARY KEY,
    title TEXT NOT NULL DEFAULT '',
    workspace_path TEXT NOT NULL DEFAULT '',
    project_name TEXT NOT NULL DEFAULT '',
    agent_name TEXT NOT NULL DEFAULT '',
    parent_conversation_id TEXT NOT NULL DEFAULT '',
    root_conversation_id TEXT NOT NULL DEFAULT '',
    nesting_depth INTEGER NOT NULL DEFAULT 0,
    status TEXT NOT NULL DEFAULT '',
    step_count INTEGER NOT NULL DEFAULT 0,
    last_modified_ts INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS requests (
    conversation_id TEXT NOT NULL,
    step_index INTEGER NOT NULL,
    created_at TEXT NOT NULL DEFAULT '',
    created_ts INTEGER NOT NULL DEFAULT 0,
    day_key TEXT NOT NULL DEFAULT '',
    hour_key TEXT NOT NULL DEFAULT '',
    model TEXT NOT NULL DEFAULT '',
    model_family TEXT NOT NULL DEFAULT '',
    model_version TEXT NOT NULL DEFAULT '',
    model_variant TEXT NOT NULL DEFAULT '',
    input_tokens INTEGER NOT NULL DEFAULT 0,
    cache_read_tokens INTEGER NOT NULL DEFAULT 0,
    output_tokens INTEGER NOT NULL DEFAULT 0,
    total_tokens INTEGER NOT NULL DEFAULT 0,
    has_tokens INTEGER NOT NULL DEFAULT 0,
    tool_count INTEGER NOT NULL DEFAULT 0,
    tools_json TEXT NOT NULL DEFAULT '[]',
    has_thinking INTEGER NOT NULL DEFAULT 0,
    status TEXT NOT NULL DEFAULT '',
    error_text TEXT NOT NULL DEFAULT '',
    account_email TEXT NOT NULL DEFAULT '',
    PRIMARY KEY (conversation_id, step_index)
);

CREATE TABLE IF NOT EXISTS request_tools (
    conversation_id TEXT NOT NULL,
    step_index INTEGER NOT NULL,
    tool_idx INTEGER NOT NULL,
    created_ts INTEGER NOT NULL DEFAULT 0,
    tool_name TEXT NOT NULL,
    args_preview TEXT NOT NULL DEFAULT '',
    is_error INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (conversation_id, step_index, tool_idx)
);

CREATE TABLE IF NOT EXISTS quota_snapshots (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    ts INTEGER NOT NULL,
    conversation_id TEXT NOT NULL DEFAULT '',
    account_email TEXT NOT NULL DEFAULT '',
    model TEXT NOT NULL DEFAULT '',
    plan_tier TEXT NOT NULL DEFAULT '',
    cache_creation_input_tokens INTEGER NOT NULL DEFAULT 0,
    pool TEXT NOT NULL,
    remaining_fraction REAL NOT NULL,
    reset_time TEXT NOT NULL DEFAULT '',
    reset_in_seconds INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS account_events (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    ts INTEGER NOT NULL,
    conversation_id TEXT NOT NULL DEFAULT '',
    account_email TEXT NOT NULL,
    plan_tier TEXT NOT NULL DEFAULT ''
);

CREATE INDEX IF NOT EXISTS idx_requests_ts ON requests(created_ts);
CREATE INDEX IF NOT EXISTS idx_requests_day ON requests(day_key);
CREATE INDEX IF NOT EXISTS idx_requests_model ON requests(model);
CREATE INDEX IF NOT EXISTS idx_requests_model_family ON requests(model_family);
CREATE INDEX IF NOT EXISTS idx_requests_conv_ts ON requests(conversation_id, created_ts);
CREATE INDEX IF NOT EXISTS idx_requests_account_ts ON requests(account_email, created_ts);
CREATE INDEX IF NOT EXISTS idx_requests_variant ON requests(model_variant);
CREATE INDEX IF NOT EXISTS idx_request_tools_name ON request_tools(tool_name);
CREATE INDEX IF NOT EXISTS idx_request_tools_ts ON request_tools(created_ts);
CREATE INDEX IF NOT EXISTS idx_request_tools_ts_name_err ON request_tools(created_ts, tool_name, is_error);
CREATE INDEX IF NOT EXISTS idx_request_tools_name_ts ON request_tools(tool_name, created_ts DESC);
CREATE INDEX IF NOT EXISTS idx_request_tools_name_err_ts ON request_tools(tool_name, is_error, created_ts DESC);
CREATE INDEX IF NOT EXISTS idx_sessions_project ON sessions(project_name);
CREATE INDEX IF NOT EXISTS idx_sessions_root ON sessions(root_conversation_id);
CREATE INDEX IF NOT EXISTS idx_sessions_parent ON sessions(parent_conversation_id);
CREATE INDEX IF NOT EXISTS idx_sessions_ws_parent_lm ON sessions(workspace_path, parent_conversation_id, last_modified_ts DESC);
CREATE INDEX IF NOT EXISTS idx_indexed_files_kind ON indexed_files(kind);
CREATE INDEX IF NOT EXISTS idx_quota_ts ON quota_snapshots(ts);
CREATE INDEX IF NOT EXISTS idx_quota_pool_ts ON quota_snapshots(pool, ts);
CREATE INDEX IF NOT EXISTS idx_quota_account_ts ON quota_snapshots(account_email, ts);
CREATE INDEX IF NOT EXISTS idx_quota_account_pool_ts_desc ON quota_snapshots(account_email, pool, ts DESC);
CREATE INDEX IF NOT EXISTS idx_account_events_ts ON account_events(ts);
CREATE INDEX IF NOT EXISTS idx_account_events_conv_ts ON account_events(conversation_id, ts);
CREATE INDEX IF NOT EXISTS idx_account_events_account_ts ON account_events(account_email, ts);
"#;

fn has_column(conn: &Connection, table: &str, column: &str) -> Result<bool> {
    let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})"))?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let name: String = row.get(1)?;
        if name == column {
            return Ok(true);
        }
    }
    Ok(false)
}

fn ensure_column(conn: &Connection, table: &str, column: &str, def: &str) -> Result<()> {
    if !has_column(conn, table, column)? {
        conn.execute(&format!("ALTER TABLE {table} ADD COLUMN {column} {def}"), [])
            .with_context(|| format!("failed adding column {table}.{column}"))?;
    }
    Ok(())
}

fn migrate_schema(conn: &Connection) -> Result<()> {
    conn.execute_batch(SCHEMA_SQL)
        .context("failed to initialize stats db schema")?;
    ensure_column(conn, "requests", "account_email", "TEXT NOT NULL DEFAULT ''")?;
    ensure_column(conn, "requests", "model_version", "TEXT NOT NULL DEFAULT ''")?;
    ensure_column(conn, "requests", "model_variant", "TEXT NOT NULL DEFAULT ''")?;
    ensure_column(
        conn,
        "quota_snapshots",
        "account_email",
        "TEXT NOT NULL DEFAULT ''",
    )?;
    conn.execute_batch(
        "DROP INDEX IF EXISTS idx_requests_conv;
         DELETE FROM quota_snapshots WHERE id NOT IN (
             SELECT MIN(id) FROM quota_snapshots GROUP BY ts, account_email, pool, conversation_id
         );
         CREATE UNIQUE INDEX IF NOT EXISTS uq_quota_snapshots_key
             ON quota_snapshots(ts, account_email, pool, conversation_id);
         DELETE FROM account_events WHERE id NOT IN (
             SELECT MIN(id) FROM account_events GROUP BY ts, account_email, conversation_id
         );
         CREATE UNIQUE INDEX IF NOT EXISTS uq_account_events_key
             ON account_events(ts, account_email, conversation_id);",
    )
    .context("failed to apply stats db v2 index migrations")?;
    conn.pragma_update(None, "user_version", SCHEMA_VERSION)?;
    Ok(())
}

pub fn open_stats_db(path: &Path) -> Result<Connection> {
    crate::fs_atomic::ensure_parent_dir(path)?;
    let conn = Connection::open(path)
        .with_context(|| format!("failed to open stats db {}", path.display()))?;
    let _ = crate::fs_atomic::enforce_private_file_perms(path);
    conn.busy_timeout(Duration::from_secs(5))?;
    let current_ver: i64 = conn.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if current_ver < SCHEMA_VERSION {
        migrate_schema(&conn)?;
    }
    Ok(conn)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn schema_migration_sets_user_version_and_creates_composite_indexes() {
        let dir = std::env::temp_dir().join(format!("agy-db-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("stats.db");

        let conn = open_stats_db(&db_path).unwrap();
        let ver: i64 = conn
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(ver, SCHEMA_VERSION);

        let plan_req: String = conn
            .query_row(
                "EXPLAIN QUERY PLAN SELECT * FROM requests WHERE account_email = 'a@b.com' AND created_ts >= 100",
                [],
                |r| r.get(3),
            )
            .unwrap();
        assert!(
            plan_req.contains("idx_requests_account_ts"),
            "expected composite index in plan, got: {plan_req}"
        );

        let plan_quota: String = conn
            .query_row(
                "EXPLAIN QUERY PLAN SELECT ts, remaining_fraction FROM quota_snapshots WHERE account_email = 'a@b.com' AND pool = 'claude' ORDER BY ts DESC LIMIT 1",
                [],
                |r| r.get(3),
            )
            .unwrap();
        assert!(
            plan_quota.contains("idx_quota_account_pool_ts_desc"),
            "expected quota index in plan, got: {plan_quota}"
        );

        drop(conn);
        let reopened = open_stats_db(&db_path).unwrap();
        let ver2: i64 = reopened
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(ver2, SCHEMA_VERSION);

        let _ = fs::remove_dir_all(&dir);
    }
}
