//! SQLite 指标库：`~/.xhsctl/xhsctl.db`。
//!
//! 表：
//! - `notes`：追踪的笔记（标题 / 作者 / xsec_token）；
//! - `note_metrics`：互动数据时间序列（点赞 / 收藏 / 评论 / 分享）；
//! - `audit_log`：写操作与关键动作的审计记录。

use std::path::Path;

use rusqlite::{Connection, params};

use crate::store::app_dir;

/// 一条互动数据快照。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MetricPoint {
    /// 采样时间（毫秒）。
    pub ts: i64,
    /// 点赞数。
    pub liked: i64,
    /// 收藏数。
    pub collected: i64,
    /// 评论数。
    pub comment: i64,
    /// 分享数。
    pub share: i64,
}

/// 追踪的笔记记录。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackedNote {
    /// 笔记 ID。
    pub note_id: String,
    /// xsec_token（重新拉取详情时用）。
    pub xsec_token: String,
    /// 标题。
    pub title: String,
    /// 作者 ID。
    pub user_id: String,
    /// 作者昵称。
    pub user_name: String,
    /// 最后更新时间（毫秒）。
    pub updated_at: i64,
}

/// 指标库。
pub struct Db {
    conn: Connection,
}

impl Db {
    /// 打开默认位置的库（`~/.xhsctl/xhsctl.db`）。
    ///
    /// # Errors
    /// 建目录或打开 / 初始化失败。
    pub fn open_default() -> Result<Self, String> {
        Self::open(&app_dir().join("xhsctl.db"))
    }

    /// 打开指定路径的库（不存在时创建并建表）。
    ///
    /// # Errors
    /// 建目录或打开 / 初始化失败。
    pub fn open(path: &Path) -> Result<Self, String> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|err| format!("创建目录失败: {err}"))?;
        }
        let conn = Connection::open(path).map_err(|err| format!("打开数据库失败: {err}"))?;
        Self::init(&conn)?;
        Ok(Self { conn })
    }

    /// 内存库（测试用）。
    ///
    /// # Errors
    /// 初始化失败。
    pub fn open_in_memory() -> Result<Self, String> {
        let conn = Connection::open_in_memory().map_err(|err| format!("打开内存库失败: {err}"))?;
        Self::init(&conn)?;
        Ok(Self { conn })
    }

    fn init(conn: &Connection) -> Result<(), String> {
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS notes (
                note_id TEXT PRIMARY KEY,
                xsec_token TEXT NOT NULL DEFAULT '',
                title TEXT NOT NULL DEFAULT '',
                user_id TEXT NOT NULL DEFAULT '',
                user_name TEXT NOT NULL DEFAULT '',
                updated_at INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS note_metrics (
                note_id TEXT NOT NULL,
                ts INTEGER NOT NULL,
                liked INTEGER NOT NULL DEFAULT 0,
                collected INTEGER NOT NULL DEFAULT 0,
                comment INTEGER NOT NULL DEFAULT 0,
                share INTEGER NOT NULL DEFAULT 0,
                PRIMARY KEY (note_id, ts)
            );
            CREATE TABLE IF NOT EXISTS audit_log (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                ts INTEGER NOT NULL,
                action TEXT NOT NULL,
                target TEXT NOT NULL DEFAULT '',
                args TEXT NOT NULL DEFAULT '',
                ok INTEGER NOT NULL,
                detail TEXT NOT NULL DEFAULT ''
            );",
        )
        .map_err(|err| format!("初始化数据库失败: {err}"))?;
        Ok(())
    }

    /// 写入 / 更新笔记记录。
    ///
    /// # Errors
    /// SQL 失败。
    pub fn upsert_note(&self, note: &TrackedNote) -> Result<(), String> {
        self.conn
            .execute(
                "INSERT INTO notes (note_id, xsec_token, title, user_id, user_name, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(note_id) DO UPDATE SET
                   xsec_token = excluded.xsec_token,
                   title = excluded.title,
                   user_id = excluded.user_id,
                   user_name = excluded.user_name,
                   updated_at = excluded.updated_at",
                params![
                    note.note_id,
                    note.xsec_token,
                    note.title,
                    note.user_id,
                    note.user_name,
                    note.updated_at
                ],
            )
            .map_err(|err| format!("写入 notes 失败: {err}"))?;
        Ok(())
    }

    /// 记录一条互动快照（同 `(note_id, ts)` 覆盖）。
    ///
    /// # Errors
    /// SQL 失败。
    pub fn record_metrics(&self, note_id: &str, point: &MetricPoint) -> Result<(), String> {
        self.conn
            .execute(
                "INSERT INTO note_metrics (note_id, ts, liked, collected, comment, share)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(note_id, ts) DO UPDATE SET
                   liked = excluded.liked, collected = excluded.collected,
                   comment = excluded.comment, share = excluded.share",
                params![
                    note_id,
                    point.ts,
                    point.liked,
                    point.collected,
                    point.comment,
                    point.share
                ],
            )
            .map_err(|err| format!("写入 note_metrics 失败: {err}"))?;
        Ok(())
    }

    /// 全部追踪笔记（按更新时间倒序）。
    ///
    /// # Errors
    /// SQL 失败。
    pub fn tracked_notes(&self) -> Result<Vec<TrackedNote>, String> {
        let mut statement = self
            .conn
            .prepare(
                "SELECT note_id, xsec_token, title, user_id, user_name, updated_at
                 FROM notes ORDER BY updated_at DESC",
            )
            .map_err(|err| format!("查询 notes 失败: {err}"))?;
        let rows = statement
            .query_map([], |row| {
                Ok(TrackedNote {
                    note_id: row.get(0)?,
                    xsec_token: row.get(1)?,
                    title: row.get(2)?,
                    user_id: row.get(3)?,
                    user_name: row.get(4)?,
                    updated_at: row.get(5)?,
                })
            })
            .map_err(|err| format!("查询 notes 失败: {err}"))?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|err| format!("读取 notes 失败: {err}"))
    }

    /// 某笔记从 `since_ts`（含）起的全部快照，按时间升序。
    ///
    /// # Errors
    /// SQL 失败。
    pub fn metrics_between(
        &self,
        note_id: &str,
        since_ts: i64,
    ) -> Result<Vec<MetricPoint>, String> {
        let mut statement = self
            .conn
            .prepare(
                "SELECT ts, liked, collected, comment, share FROM note_metrics
                 WHERE note_id = ?1 AND ts >= ?2 ORDER BY ts ASC",
            )
            .map_err(|err| format!("查询 note_metrics 失败: {err}"))?;
        let rows = statement
            .query_map(params![note_id, since_ts], |row| {
                Ok(MetricPoint {
                    ts: row.get(0)?,
                    liked: row.get(1)?,
                    collected: row.get(2)?,
                    comment: row.get(3)?,
                    share: row.get(4)?,
                })
            })
            .map_err(|err| format!("查询 note_metrics 失败: {err}"))?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|err| format!("读取 note_metrics 失败: {err}"))
    }

    /// 某笔记的最新快照。
    ///
    /// # Errors
    /// SQL 失败。
    pub fn latest_metrics(&self, note_id: &str) -> Result<Option<MetricPoint>, String> {
        let mut statement = self
            .conn
            .prepare(
                "SELECT ts, liked, collected, comment, share FROM note_metrics
                 WHERE note_id = ?1 ORDER BY ts DESC LIMIT 1",
            )
            .map_err(|err| format!("查询 note_metrics 失败: {err}"))?;
        let mut rows = statement
            .query_map(params![note_id], |row| {
                Ok(MetricPoint {
                    ts: row.get(0)?,
                    liked: row.get(1)?,
                    collected: row.get(2)?,
                    comment: row.get(3)?,
                    share: row.get(4)?,
                })
            })
            .map_err(|err| format!("查询 note_metrics 失败: {err}"))?;
        match rows.next() {
            Some(row) => row
                .map(Some)
                .map_err(|err| format!("读取 note_metrics 失败: {err}")),
            None => Ok(None),
        }
    }

    /// 写一条审计记录。
    ///
    /// # Errors
    /// SQL 失败。
    pub fn log_audit(
        &self,
        ts: i64,
        action: &str,
        target: &str,
        args: &str,
        ok: bool,
        detail: &str,
    ) -> Result<(), String> {
        self.conn
            .execute(
                "INSERT INTO audit_log (ts, action, target, args, ok, detail)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![ts, action, target, args, i64::from(ok), detail],
            )
            .map_err(|err| format!("写入 audit_log 失败: {err}"))?;
        Ok(())
    }

    /// 审计记录条数。
    ///
    /// # Errors
    /// SQL 失败。
    pub fn audit_count(&self) -> Result<i64, String> {
        self.conn
            .query_row("SELECT COUNT(*) FROM audit_log", [], |row| row.get(0))
            .map_err(|err| format!("统计 audit_log 失败: {err}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn point(ts: i64, liked: i64) -> MetricPoint {
        MetricPoint {
            ts,
            liked,
            collected: liked / 2,
            comment: 3,
            share: 1,
        }
    }

    #[test]
    fn notes_and_metrics_roundtrip() {
        let db = Db::open_in_memory().expect("内存库");
        let note = TrackedNote {
            note_id: "n1".to_owned(),
            xsec_token: "tok".to_owned(),
            title: "标题".to_owned(),
            user_id: "u1".to_owned(),
            user_name: "作者".to_owned(),
            updated_at: 1000,
        };
        db.upsert_note(&note).expect("upsert");
        // 再写一次更新标题
        let mut updated = note.clone();
        updated.title = "新标题".to_owned();
        updated.updated_at = 2000;
        db.upsert_note(&updated).expect("upsert2");
        let tracked = db.tracked_notes().expect("tracked");
        assert_eq!(tracked.len(), 1);
        assert_eq!(tracked[0].title, "新标题");
        assert_eq!(tracked[0].updated_at, 2000);

        db.record_metrics("n1", &point(100, 10)).expect("m1");
        db.record_metrics("n1", &point(200, 20)).expect("m2");
        db.record_metrics("n1", &point(300, 30)).expect("m3");
        // 同 ts 覆盖
        db.record_metrics("n1", &point(300, 33)).expect("m3b");
        let series = db.metrics_between("n1", 0).expect("series");
        assert_eq!(series.len(), 3);
        assert_eq!(series[2].liked, 33);
        let between = db.metrics_between("n1", 200).expect("between");
        assert_eq!(between.len(), 2);
        let latest = db.latest_metrics("n1").expect("latest").expect("Some");
        assert_eq!(latest.ts, 300);
        assert_eq!(latest.liked, 33);
        assert!(db.latest_metrics("nope").expect("latest").is_none());
    }

    #[test]
    fn audit_log_writes() {
        let db = Db::open_in_memory().expect("内存库");
        assert_eq!(db.audit_count().expect("count"), 0);
        db.log_audit(1, "track", "n1", "{}", true, "ok")
            .expect("audit");
        db.log_audit(2, "publish", "n2", "{}", false, "blocked")
            .expect("audit");
        assert_eq!(db.audit_count().expect("count"), 2);
    }
}
