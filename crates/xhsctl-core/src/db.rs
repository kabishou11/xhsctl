//! SQLite 指标库：`~/.xhsctl/xhsctl.db`。
//!
//! 表：
//! - `notes`：追踪的笔记（标题 / 作者 / xsec_token）；
//! - `note_metrics`：互动数据时间序列（点赞 / 收藏 / 评论 / 分享）；
//! - `audit_log`：写操作与关键动作的审计记录。

use std::path::{Path, PathBuf};

use rusqlite::{Connection, OpenFlags, params};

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

/// 一条审计记录。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuditEntry {
    /// 自增 ID。
    pub id: i64,
    /// 时间（毫秒）。
    pub ts: i64,
    /// 动作名（如 `creator_publish` / `im_send` / `risk_clear`）。
    pub action: String,
    /// 目标（标题 / 接收方 / 路径等）。
    pub target: String,
    /// 参数摘要（JSON 文本）。
    pub args: String,
    /// 状态：`attempt` / `blocked` / `success` / `failed`。
    pub state: String,
    /// 是否成功（`state == "success"`）。
    pub ok: bool,
    /// 结果详情（接口 msg / 错误信息）。
    pub detail: String,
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
                detail TEXT NOT NULL DEFAULT '',
                state TEXT NOT NULL DEFAULT ''
            );",
        )
        .map_err(|err| format!("初始化数据库失败: {err}"))?;
        // 旧库迁移：audit_log 缺少 state 列时补上。
        let mut statement = conn
            .prepare("PRAGMA table_info(audit_log)")
            .map_err(|err| format!("检查 audit_log 结构失败: {err}"))?;
        let mut has_state = false;
        {
            let mut rows = statement
                .query([])
                .map_err(|err| format!("检查 audit_log 结构失败: {err}"))?;
            while let Some(row) = rows
                .next()
                .map_err(|err| format!("检查 audit_log 结构失败: {err}"))?
            {
                let name: String = row.get(1).unwrap_or_default();
                if name == "state" {
                    has_state = true;
                }
            }
        }
        if !has_state {
            conn.execute(
                "ALTER TABLE audit_log ADD COLUMN state TEXT NOT NULL DEFAULT ''",
                [],
            )
            .map_err(|err| format!("升级 audit_log 结构失败: {err}"))?;
        }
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

    /// 写一条审计记录（`state` 按 `ok` 推导为 `success` / `failed`）。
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
        let state = if ok { "success" } else { "failed" };
        self.log_audit_state(ts, action, target, args, state, detail)
    }

    /// 写一条带状态的审计记录（`attempt` / `blocked` / `success` / `failed`）。
    ///
    /// # Errors
    /// SQL 失败。
    pub fn log_audit_state(
        &self,
        ts: i64,
        action: &str,
        target: &str,
        args: &str,
        state: &str,
        detail: &str,
    ) -> Result<(), String> {
        let ok = state == "success";
        self.conn
            .execute(
                "INSERT INTO audit_log (ts, action, target, args, ok, detail, state)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![ts, action, target, args, i64::from(ok), detail, state],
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

    /// 用 `VACUUM INTO` 生成一致性的备份文件（目标已存在时拒绝覆盖）。
    ///
    /// # Errors
    /// 目标已存在、建目录失败或 SQL 执行失败。
    pub fn backup_to(&self, out: &Path) -> Result<(), String> {
        if out.exists() {
            return Err(format!("备份目标已存在，拒绝覆盖: {}", out.display()));
        }
        if let Some(parent) = out.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent).map_err(|err| format!("创建备份目录失败: {err}"))?;
        }
        let escaped = out.to_string_lossy().replace('\'', "''");
        self.conn
            .execute_batch(&format!("VACUUM INTO '{escaped}'"))
            .map_err(|err| format!("备份数据库失败: {err}"))?;
        Ok(())
    }

    /// 用备份文件替换当前数据库：先校验备份可读且完整，再把当前库自动备份到
    /// `<target>.bak-<ts>` 后覆盖。
    ///
    /// 返回自动备份的路径（当前库不存在时为 `None`）。
    ///
    /// # Errors
    /// 备份不存在 / 不是有效 SQLite、自动备份或覆盖失败。
    pub fn restore_from(backup: &Path, target: &Path) -> Result<Option<PathBuf>, String> {
        if !backup.exists() {
            return Err(format!("备份文件不存在: {}", backup.display()));
        }
        {
            let conn = Connection::open_with_flags(backup, OpenFlags::SQLITE_OPEN_READ_ONLY)
                .map_err(|err| format!("打开备份文件失败: {err}"))?;
            let check: String = conn
                .query_row("PRAGMA integrity_check", [], |row| row.get(0))
                .map_err(|err| format!("校验备份文件失败: {err}"))?;
            if !check.eq_ignore_ascii_case("ok") {
                return Err(format!("备份文件完整性校验失败: {check}"));
            }
        }
        let auto_backup = if target.exists() {
            let stamp = crate::session::now_ms();
            let backup_path = target.with_extension(format!("db.bak-{stamp}"));
            std::fs::copy(target, &backup_path)
                .map_err(|err| format!("自动备份当前库失败: {err}"))?;
            Some(backup_path)
        } else {
            None
        };
        if let Some(parent) = target.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent).map_err(|err| format!("创建目录失败: {err}"))?;
        }
        std::fs::copy(backup, target).map_err(|err| format!("恢复数据库失败: {err}"))?;
        // 清理可能残留的 WAL/SHM，避免旧日志作用到新库
        for suffix in ["-wal", "-shm"] {
            let mut sidecar = target.as_os_str().to_owned();
            sidecar.push(suffix);
            let _ = std::fs::remove_file(PathBuf::from(sidecar));
        }
        Ok(auto_backup)
    }

    /// 查询审计记录（按 ID 倒序，最新在前）。
    ///
    /// # Errors
    /// SQL 失败。
    pub fn audit_query(
        &self,
        since_ts: Option<i64>,
        action: Option<&str>,
        ok: Option<bool>,
        limit: usize,
    ) -> Result<Vec<AuditEntry>, String> {
        use rusqlite::types::Value as SqlValue;
        let mut sql = String::from(
            "SELECT id, ts, action, target, args, state, ok, detail FROM audit_log WHERE 1=1",
        );
        let mut values: Vec<SqlValue> = Vec::new();
        if let Some(since) = since_ts {
            sql.push_str(" AND ts >= ?");
            values.push(SqlValue::Integer(since));
        }
        if let Some(action) = action {
            sql.push_str(" AND action = ?");
            values.push(SqlValue::Text(action.to_owned()));
        }
        if let Some(ok) = ok {
            sql.push_str(" AND ok = ?");
            values.push(SqlValue::Integer(i64::from(ok)));
        }
        sql.push_str(" ORDER BY id DESC LIMIT ?");
        values.push(SqlValue::Integer(i64::try_from(limit).unwrap_or(i64::MAX)));
        let mut statement = self
            .conn
            .prepare(&sql)
            .map_err(|err| format!("查询 audit_log 失败: {err}"))?;
        let rows = statement
            .query_map(rusqlite::params_from_iter(values), |row| {
                Ok(AuditEntry {
                    id: row.get(0)?,
                    ts: row.get(1)?,
                    action: row.get(2)?,
                    target: row.get(3)?,
                    args: row.get(4)?,
                    state: row.get(5)?,
                    ok: row.get::<_, i64>(6)? != 0,
                    detail: row.get(7)?,
                })
            })
            .map_err(|err| format!("查询 audit_log 失败: {err}"))?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|err| format!("读取 audit_log 失败: {err}"))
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
    fn audit_log_writes_and_queries() {
        let db = Db::open_in_memory().expect("内存库");
        assert_eq!(db.audit_count().expect("count"), 0);
        db.log_audit(1, "track", "n1", "{}", true, "ok")
            .expect("audit");
        db.log_audit(2, "publish", "n2", "{}", false, "blocked")
            .expect("audit");
        db.log_audit_state(3, "creator_publish", "t3", "{}", "attempt", "starting")
            .expect("attempt");
        db.log_audit_state(4, "creator_publish", "t3", "{}", "success", "ok")
            .expect("success");
        assert_eq!(db.audit_count().expect("count"), 4);

        let all = db.audit_query(None, None, None, 10).expect("query");
        assert_eq!(all.len(), 4);
        assert_eq!(all[0].id, 4, "最新在前");
        assert_eq!(all[0].state, "success");
        assert!(all[0].ok);

        let attempts = db
            .audit_query(None, Some("creator_publish"), None, 10)
            .expect("by action");
        assert_eq!(attempts.len(), 2);
        let failed = db.audit_query(None, None, Some(false), 10).expect("failed");
        assert_eq!(failed.len(), 2, "blocked 与 attempt 的 ok 都为 false");
        let recent = db.audit_query(Some(3), None, None, 10).expect("since");
        assert_eq!(recent.len(), 2);
        let limited = db.audit_query(None, None, None, 1).expect("limit");
        assert_eq!(limited.len(), 1);
        assert_eq!(limited[0].id, 4);
    }

    #[test]
    fn backup_and_restore_roundtrip() {
        let dir = std::env::temp_dir().join(format!("xhsctl-db-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("建目录");
        let source_path = dir.join("source.db");
        let db = Db::open(&source_path).expect("打开源库");
        db.upsert_note(&TrackedNote {
            note_id: "n1".to_owned(),
            xsec_token: "tok".to_owned(),
            title: "备份标题".to_owned(),
            user_id: "u1".to_owned(),
            user_name: "作者".to_owned(),
            updated_at: 1,
        })
        .expect("写笔记");
        let backup_path = dir.join("backup.db");
        db.backup_to(&backup_path).expect("备份");
        assert!(backup_path.exists());
        assert!(db.backup_to(&backup_path).is_err(), "不覆盖已有备份");
        drop(db);

        // 修改源库后再恢复
        let db = Db::open(&source_path).expect("重开");
        db.upsert_note(&TrackedNote {
            note_id: "n2".to_owned(),
            xsec_token: "tok2".to_owned(),
            title: "新笔记".to_owned(),
            user_id: "u1".to_owned(),
            user_name: "作者".to_owned(),
            updated_at: 2,
        })
        .expect("写 n2");
        drop(db);

        let auto_backup = Db::restore_from(&backup_path, &source_path).expect("恢复");
        let auto = auto_backup.expect("应自动备份当前库");
        assert!(auto.exists());
        let restored = Db::open(&source_path).expect("打开恢复后的库");
        let notes = restored.tracked_notes().expect("查询");
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].note_id, "n1");

        // 非 SQLite 文件被拒绝
        let bogus = dir.join("bogus.db");
        std::fs::write(&bogus, b"not a database").expect("写垃圾文件");
        assert!(Db::restore_from(&bogus, &source_path).is_err());
    }

    #[test]
    fn audit_log_migrates_old_schema() {
        let conn = Connection::open_in_memory().expect("内存连接");
        conn.execute_batch(
            "CREATE TABLE audit_log (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                ts INTEGER NOT NULL,
                action TEXT NOT NULL,
                target TEXT NOT NULL DEFAULT '',
                args TEXT NOT NULL DEFAULT '',
                ok INTEGER NOT NULL,
                detail TEXT NOT NULL DEFAULT ''
            );",
        )
        .expect("旧表");
        Db::init(&conn).expect("迁移");
        conn.execute(
            "INSERT INTO audit_log (ts, action, target, args, ok, detail, state)
             VALUES (1, 'publish', 't', '{}', 1, 'ok', 'success')",
            [],
        )
        .expect("写入新列");
    }
}
