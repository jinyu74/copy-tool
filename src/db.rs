//! SQLite 로그 기록 유틸리티입니다.
use anyhow::Context;
use chrono::{DateTime, Utc};
use sqlx::Row;
use sqlx::sqlite::{SqliteConnectOptions, SqlitePool, SqlitePoolOptions};
use std::path::{Path, PathBuf};
use std::str::FromStr;

#[derive(Debug, Clone)]
pub struct LogEntry {
    /// AUTO_INCREMENT 키 (UI에서 번호로 사용)
    pub id: Option<i64>,
    /// 이벤트 발생 시각 (UTC)
    pub timestamp: DateTime<Utc>,
    /// 이벤트 종류 (detected/transfer/cleanup 등)
    pub event_type: String,
    /// 파일명 또는 경로
    pub file_name: String,
    /// 상태 (pending/success/error 등)
    pub status: String,
    /// 추가 메시지
    pub message: Option<String>,
}

pub async fn init_pool(db_path: &Path) -> anyhow::Result<SqlitePool> {
    let db_path = canonicalize_path(db_path)?;
    if let Some(parent) = db_path.parent() {
        if !parent.as_os_str().is_empty() {
            tokio::fs::create_dir_all(parent)
                .await
                .with_context(|| format!("Failed to create DB directory {}", parent.display()))?;
        }
    }

    let url = format!("sqlite://{}", db_path.display());
    let connect_opts = SqliteConnectOptions::from_str(&url)?.create_if_missing(true);
    let pool = SqlitePoolOptions::new()
        .max_connections(5)
        .connect_with(connect_opts)
        .await
        .with_context(|| format!("Failed to connect to SQLite at {}", db_path.display()))?;

    create_schema(&pool).await?;
    Ok(pool)
}

/// 새로 시작하기 위해 기존 DB 파일을 삭제합니다.
pub async fn reset_logs(db_path: &Path) -> anyhow::Result<()> {
    let path = canonicalize_path(db_path)?;
    if path.exists() {
        tokio::fs::remove_file(&path)
            .await
            .with_context(|| format!("Failed to remove existing DB at {}", path.display()))?;
    }
    Ok(())
}

fn canonicalize_path(path: &Path) -> anyhow::Result<PathBuf> {
    if path.is_absolute() {
        return Ok(path.to_path_buf());
    }
    let cwd = std::env::current_dir().context("Failed to get current working directory")?;
    Ok(cwd.join(path))
}

async fn create_schema(pool: &SqlitePool) -> anyhow::Result<()> {
    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS logs (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            timestamp TEXT NOT NULL,
            event_type TEXT NOT NULL,
            file_name TEXT NOT NULL,
            status TEXT NOT NULL,
            message TEXT
        );
        "#,
    )
    .execute(pool)
    .await
    .context("Failed to create logs table")?;
    Ok(())
}

pub async fn insert_log(pool: &SqlitePool, entry: &LogEntry) -> anyhow::Result<()> {
    sqlx::query(
        r#"
        INSERT INTO logs (timestamp, event_type, file_name, status, message)
        VALUES (?1, ?2, ?3, ?4, ?5)
        "#,
    )
    .bind(entry.timestamp.to_rfc3339())
    .bind(&entry.event_type)
    .bind(&entry.file_name)
    .bind(&entry.status)
    .bind(&entry.message)
    .execute(pool)
    .await
    .context("Failed to insert log entry")?;
    Ok(())
}

/// 최근 로그를 역순으로 가져옵니다(최신 우선).
pub async fn fetch_recent_logs(pool: &SqlitePool, limit: i64) -> anyhow::Result<Vec<LogEntry>> {
    let rows = sqlx::query(
        r#"
        SELECT id, timestamp, event_type, file_name, status, message
        FROM logs
        ORDER BY id DESC
        LIMIT ?1
        "#,
    )
    .bind(limit)
    .fetch_all(pool)
    .await
    .context("Failed to fetch log entries")?;

    let mut entries = Vec::with_capacity(rows.len());
    for row in rows {
        let ts: String = row.try_get("timestamp")?;
        let timestamp = ts.parse::<DateTime<Utc>>().unwrap_or_else(|_| Utc::now());
        entries.push(LogEntry {
            id: row.try_get("id").unwrap_or_default(),
            timestamp,
            event_type: row.try_get("event_type")?,
            file_name: row.try_get("file_name")?,
            status: row.try_get("status")?,
            message: row.try_get("message").ok(),
        });
    }
    Ok(entries)
}
