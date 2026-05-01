use anyhow::{Context, Result};
use rusqlite::{params, Connection};
use std::fs;
use std::path::PathBuf;

#[derive(Clone, Debug)]
pub struct PersistedDownload {
    pub id: u64,
    pub label: String,
    pub file_name: String,
    pub url: String,
    pub target_path: String,
    pub state: String,
    pub downloaded_bytes: u64,
    pub total_bytes: Option<u64>,
    pub error_message: Option<String>,
    pub _updated_at: i64,
}

fn db_path() -> PathBuf {
    crate::platform::app_support_dir().join("history.db")
}

fn connect() -> Result<Connection> {
    let path = db_path();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("创建历史目录失败: {}", parent.display()))?;
    }
    let conn = Connection::open(path).context("打开 SQLite 历史数据库失败")?;
    conn.execute_batch(
        r#"
        CREATE TABLE IF NOT EXISTS download_history (
            id INTEGER PRIMARY KEY,
            label TEXT NOT NULL,
            file_name TEXT NOT NULL,
            url TEXT NOT NULL,
            target_path TEXT NOT NULL,
            state TEXT NOT NULL,
            downloaded_bytes INTEGER NOT NULL DEFAULT 0,
            total_bytes INTEGER,
            error_message TEXT,
            updated_at INTEGER NOT NULL DEFAULT (strftime('%s','now'))
        );
        "#,
    )
    .context("初始化下载历史表失败")?;
    Ok(conn)
}

pub fn load_downloads() -> Result<Vec<PersistedDownload>> {
    let conn = connect()?;
    let mut stmt = conn
        .prepare(
            r#"
            SELECT id, label, file_name, url, target_path, state, downloaded_bytes, total_bytes, error_message, updated_at
            FROM download_history
            ORDER BY updated_at DESC, id DESC
            "#,
        )
        .context("读取下载历史失败")?;

    let rows = stmt
        .query_map([], |row| {
            Ok(PersistedDownload {
                id: row.get(0)?,
                label: row.get(1)?,
                file_name: row.get(2)?,
                url: row.get(3)?,
                target_path: row.get(4)?,
                state: row.get(5)?,
                downloaded_bytes: row.get(6)?,
                total_bytes: row.get(7)?,
                error_message: row.get(8)?,
                _updated_at: row.get(9)?,
            })
        })
        .context("映射下载历史失败")?;

    let mut items = Vec::new();
    for row in rows {
        items.push(row.context("读取下载历史行失败")?);
    }
    Ok(items)
}

pub fn upsert_download(item: &PersistedDownload) -> Result<()> {
    let conn = connect()?;
    conn.execute(
        r#"
        INSERT INTO download_history (
            id, label, file_name, url, target_path, state, downloaded_bytes, total_bytes, error_message, updated_at
        )
        VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, strftime('%s','now'))
        ON CONFLICT(id) DO UPDATE SET
            label=excluded.label,
            file_name=excluded.file_name,
            url=excluded.url,
            target_path=excluded.target_path,
            state=excluded.state,
            downloaded_bytes=excluded.downloaded_bytes,
            total_bytes=excluded.total_bytes,
            error_message=excluded.error_message,
            updated_at=strftime('%s','now')
        "#,
        params![
            item.id,
            item.label,
            item.file_name,
            item.url,
            item.target_path,
            item.state,
            item.downloaded_bytes,
            item.total_bytes,
            item.error_message,
        ],
    )
    .context("写入下载历史失败")?;
    Ok(())
}

pub fn delete_download(id: u64) -> Result<()> {
    let conn = connect()?;
    conn.execute("DELETE FROM download_history WHERE id = ?1", params![id])
        .context("删除下载历史失败")?;
    Ok(())
}

pub fn clear_downloads() -> Result<()> {
    let conn = connect()?;
    conn.execute("DELETE FROM download_history", [])
        .context("清空下载历史失败")?;
    Ok(())
}
