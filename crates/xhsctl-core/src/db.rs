//! SQLite 指标库：`~/.xhsctl/xhsctl.db`。
//!
//! 表：
//! - `notes`：追踪的笔记（标题 / 作者 / xsec_token）；
//! - `note_metrics`：互动数据时间序列（点赞 / 收藏 / 评论 / 分享）；
//! - `audit_log`：写操作与关键动作的审计记录；
//! - `topics`：选题库 / 内容日历；
//! - `benchmarks`：对标账号清单；
//! - `assets`：素材库（图片 / 视频路径、尺寸、体积、封面缓存）；
//! - `publish_history`：发布历史（含上传产物，供失败重试与去重检查）。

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

/// 选题库条目（`topics` 表）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Topic {
    /// 自增 ID。
    pub id: i64,
    /// 选题关键词。
    pub keyword: String,
    /// 调研结论 / 备注。
    pub conclusion: String,
    /// 关联笔记 ID（可选）。
    pub note_id: String,
    /// 关联笔记标题（可选）。
    pub note_title: String,
    /// 状态：`idea` / `planned` / `drafted` / `published` / `dropped`。
    pub status: String,
    /// 计划发布时间（`YYYY-MM-DD` 或空）。
    pub plan_date: String,
    /// 创建时间（毫秒）。
    pub created_at: i64,
    /// 更新时间（毫秒）。
    pub updated_at: i64,
}

/// 对标账号条目（`benchmarks` 表）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Benchmark {
    /// 对标账号 user_id。
    pub user_id: String,
    /// 昵称。
    pub user_name: String,
    /// 备注（为什么对标 / 关注点）。
    pub note: String,
    /// 标签（逗号分隔）。
    pub tags: String,
    /// 创建时间（毫秒）。
    pub created_at: i64,
    /// 更新时间（毫秒）。
    pub updated_at: i64,
}

/// 发布历史条目（`publish_history` 表）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublishRecord {
    /// 自增 ID。
    pub id: i64,
    /// 创建时间（毫秒）。
    pub created_at: i64,
    /// 更新时间（毫秒）。
    pub updated_at: i64,
    /// 标题。
    pub title: String,
    /// 正文。
    pub desc: String,
    /// 话题 JSON 数组。
    pub topics: String,
    /// 媒体类型：`image` / `video`。
    pub media_kind: String,
    /// 媒体数量。
    pub media_count: i64,
    /// 媒体路径 JSON 数组。
    pub media_paths: String,
    /// 状态：`attempt` / `success` / `failed`。
    pub status: String,
    /// 服务端返回的笔记 ID（若有）。
    pub note_id: String,
    /// 失败原因（若有）。
    pub error: String,
    /// 已上传媒体的 file_ids / video_id（JSON 数组，提交失败时可复用）。
    pub uploads: String,
    /// 发布选项 JSON（privacy_type / location / post_time）。
    pub options: String,
}

/// 新增发布历史的输入。
#[derive(Debug, Clone, Copy)]
pub struct NewPublish<'a> {
    /// 标题。
    pub title: &'a str,
    /// 正文。
    pub desc: &'a str,
    /// 话题 JSON 数组。
    pub topics: &'a str,
    /// 媒体类型。
    pub media_kind: &'a str,
    /// 媒体数量。
    pub media_count: i64,
    /// 媒体路径 JSON 数组。
    pub media_paths: &'a str,
    /// 状态。
    pub status: &'a str,
    /// 笔记 ID。
    pub note_id: &'a str,
    /// 失败原因。
    pub error: &'a str,
    /// 已上传媒体 JSON 数组。
    pub uploads: &'a str,
    /// 发布选项 JSON。
    pub options: &'a str,
    /// 时间（毫秒）。
    pub ts: i64,
}

/// 素材库条目（`assets` 表）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asset {
    /// 自增 ID。
    pub id: i64,
    /// 文件路径（唯一）。
    pub path: String,
    /// 类型：`image` / `video`。
    pub kind: String,
    /// 宽（视频取元数据宽，未知为 0）。
    pub width: i64,
    /// 高。
    pub height: i64,
    /// 字节数。
    pub bytes: i64,
    /// 标签（逗号分隔）。
    pub tags: String,
    /// 视频封面缓存路径（图片为空）。
    pub cover_path: String,
    /// 登记时间（毫秒）。
    pub created_at: i64,
    /// 最近使用时间（毫秒，0 表示未使用）。
    pub last_used_at: i64,
}

#[cfg(unix)]
fn set_private_permissions(path: &Path) {
    use std::os::unix::fs::PermissionsExt as _;
    let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
}

#[cfg(unix)]
fn ensure_private_file_and_dir(path: &Path) -> Result<(), String> {
    use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
    if let Some(parent) = path.parent() {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(parent)
            .map_err(|err| format!("创建目录失败: {err}"))?;
    }
    match std::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(path)
    {
        Ok(_) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
        Err(err) => Err(format!("初始化数据库文件失败: {err}")),
    }
}

#[cfg(not(unix))]
fn set_private_permissions(_path: &Path) {}

#[cfg(not(unix))]
fn ensure_private_file_and_dir(path: &Path) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|err| format!("创建目录失败: {err}"))?;
    }
    Ok(())
}

/// 当前库结构版本（`PRAGMA user_version`）。改表时必须递增。
const SCHEMA_VERSION: i64 = 1;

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
        ensure_private_file_and_dir(path)?;
        let conn = Connection::open(path).map_err(|err| format!("打开数据库失败: {err}"))?;
        conn.busy_timeout(std::time::Duration::from_secs(5))
            .map_err(|err| format!("设置数据库 busy_timeout 失败: {err}"))?;
        set_private_permissions(path);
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

    #[expect(clippy::too_many_lines, reason = "建表与迁移语句集中在一处")]
    fn init(conn: &Connection) -> Result<(), String> {
        // 已是最新版本：跳过建表与结构检查（每次 open 省去一批 DDL / PRAGMA 开销）。
        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .map_err(|err| format!("读取数据库版本失败: {err}"))?;
        if version >= SCHEMA_VERSION {
            return Ok(());
        }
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
            );
            CREATE TABLE IF NOT EXISTS topics (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                keyword TEXT NOT NULL,
                conclusion TEXT NOT NULL DEFAULT '',
                note_id TEXT NOT NULL DEFAULT '',
                note_title TEXT NOT NULL DEFAULT '',
                status TEXT NOT NULL DEFAULT 'idea',
                plan_date TEXT NOT NULL DEFAULT '',
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS benchmarks (
                user_id TEXT PRIMARY KEY,
                user_name TEXT NOT NULL DEFAULT '',
                note TEXT NOT NULL DEFAULT '',
                tags TEXT NOT NULL DEFAULT '',
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS assets (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                path TEXT NOT NULL UNIQUE,
                kind TEXT NOT NULL DEFAULT 'image',
                width INTEGER NOT NULL DEFAULT 0,
                height INTEGER NOT NULL DEFAULT 0,
                bytes INTEGER NOT NULL DEFAULT 0,
                tags TEXT NOT NULL DEFAULT '',
                cover_path TEXT NOT NULL DEFAULT '',
                created_at INTEGER NOT NULL,
                last_used_at INTEGER NOT NULL DEFAULT 0
            );
            CREATE TABLE IF NOT EXISTS publish_history (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL,
                title TEXT NOT NULL,
                desc TEXT NOT NULL DEFAULT '',
                topics TEXT NOT NULL DEFAULT '[]',
                media_kind TEXT NOT NULL DEFAULT 'image',
                media_count INTEGER NOT NULL DEFAULT 0,
                media_paths TEXT NOT NULL DEFAULT '[]',
                status TEXT NOT NULL DEFAULT 'attempt',
                note_id TEXT NOT NULL DEFAULT '',
                error TEXT NOT NULL DEFAULT '',
                uploads TEXT NOT NULL DEFAULT '[]',
                options TEXT NOT NULL DEFAULT '{}'
            );
            CREATE INDEX IF NOT EXISTS idx_audit_ts ON audit_log(ts);
            CREATE INDEX IF NOT EXISTS idx_topics_status_plan ON topics(status, plan_date);
            CREATE INDEX IF NOT EXISTS idx_publish_history_created ON publish_history(created_at);
            CREATE INDEX IF NOT EXISTS idx_assets_last_used ON assets(last_used_at);",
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
        // 旧库迁移：publish_history 缺少 options 列时补上。
        let mut statement = conn
            .prepare("PRAGMA table_info(publish_history)")
            .map_err(|err| format!("检查 publish_history 结构失败: {err}"))?;
        let mut has_options = false;
        {
            let mut rows = statement
                .query([])
                .map_err(|err| format!("检查 publish_history 结构失败: {err}"))?;
            while let Some(row) = rows
                .next()
                .map_err(|err| format!("检查 publish_history 结构失败: {err}"))?
            {
                let name: String = row.get(1).unwrap_or_default();
                if name == "options" {
                    has_options = true;
                }
            }
        }
        if !has_options {
            conn.execute(
                "ALTER TABLE publish_history ADD COLUMN options TEXT NOT NULL DEFAULT '{}'",
                [],
            )
            .map_err(|err| format!("升级 publish_history 结构失败: {err}"))?;
        }
        conn.pragma_update(None, "user_version", SCHEMA_VERSION)
            .map_err(|err| format!("写入数据库版本失败: {err}"))?;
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

    /// 查询已追踪笔记保存的 `xsec_token`（不存在返回 `None`）。
    ///
    /// # Errors
    /// SQL 失败。
    pub fn xsec_token_for(&self, note_id: &str) -> Result<Option<String>, String> {
        use rusqlite::OptionalExtension as _;
        self.conn
            .query_row(
                "SELECT xsec_token FROM notes WHERE note_id = ?1",
                params![note_id],
                |row| row.get::<_, String>(0),
            )
            .optional()
            .map_err(|err| format!("查询 notes 失败: {err}"))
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
            .prepare_cached(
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
            .prepare_cached(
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
        set_private_permissions(out);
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
            set_private_permissions(&backup_path);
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
        set_private_permissions(target);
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

    /// 新增一条选题，返回自增 ID。
    ///
    /// # Errors
    /// SQL 失败。
    #[allow(clippy::too_many_arguments, reason = "选题字段与表列一一对应")]
    pub fn insert_topic(
        &self,
        keyword: &str,
        conclusion: &str,
        note_id: &str,
        note_title: &str,
        status: &str,
        plan_date: &str,
        ts: i64,
    ) -> Result<i64, String> {
        self.conn
            .execute(
                "INSERT INTO topics
                   (keyword, conclusion, note_id, note_title, status, plan_date, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)",
                params![
                    keyword,
                    conclusion,
                    note_id,
                    note_title,
                    status,
                    plan_date,
                    ts
                ],
            )
            .map_err(|err| format!("写入 topics 失败: {err}"))?;
        Ok(self.conn.last_insert_rowid())
    }

    /// 查询选题（按更新时间倒序；`status` / `keyword` 为可选过滤）。
    ///
    /// # Errors
    /// SQL 失败。
    pub fn list_topics(
        &self,
        status: Option<&str>,
        keyword: Option<&str>,
        limit: usize,
    ) -> Result<Vec<Topic>, String> {
        use rusqlite::types::Value as SqlValue;
        let mut sql = String::from(
            "SELECT id, keyword, conclusion, note_id, note_title, status, plan_date, created_at, updated_at
             FROM topics WHERE 1=1",
        );
        let mut values: Vec<SqlValue> = Vec::new();
        if let Some(status) = status {
            sql.push_str(" AND status = ?");
            values.push(SqlValue::Text(status.to_owned()));
        }
        if let Some(keyword) = keyword {
            sql.push_str(" AND keyword LIKE ?");
            values.push(SqlValue::Text(format!("%{keyword}%")));
        }
        sql.push_str(" ORDER BY updated_at DESC, id DESC LIMIT ?");
        values.push(SqlValue::Integer(i64::try_from(limit).unwrap_or(i64::MAX)));
        let mut statement = self
            .conn
            .prepare(&sql)
            .map_err(|err| format!("查询 topics 失败: {err}"))?;
        let rows = statement
            .query_map(rusqlite::params_from_iter(values), |row| {
                Ok(Topic {
                    id: row.get(0)?,
                    keyword: row.get(1)?,
                    conclusion: row.get(2)?,
                    note_id: row.get(3)?,
                    note_title: row.get(4)?,
                    status: row.get(5)?,
                    plan_date: row.get(6)?,
                    created_at: row.get(7)?,
                    updated_at: row.get(8)?,
                })
            })
            .map_err(|err| format!("查询 topics 失败: {err}"))?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|err| format!("读取 topics 失败: {err}"))
    }

    /// 运行 SQLite `PRAGMA integrity_check`，返回数据库是否完整。
    ///
    /// # Errors
    /// SQL 失败。
    pub fn integrity_check(&self) -> Result<bool, String> {
        let result: String = self
            .conn
            .query_row("PRAGMA integrity_check", [], |row| row.get(0))
            .map_err(|err| format!("数据库完整性检查失败: {err}"))?;
        Ok(result == "ok")
    }

    /// 按 ID 查询单条选题。
    ///
    /// # Errors
    /// SQL 失败。
    pub fn get_topic(&self, id: i64) -> Result<Option<Topic>, String> {
        use rusqlite::OptionalExtension as _;
        let mut statement = self
            .conn
            .prepare(
                "SELECT id, keyword, conclusion, note_id, note_title, status, plan_date, created_at, updated_at
                 FROM topics WHERE id = ?1",
            )
            .map_err(|err| format!("查询 topics 失败: {err}"))?;
        let topic = statement
            .query_row(params![id], |row| {
                Ok(Topic {
                    id: row.get(0)?,
                    keyword: row.get(1)?,
                    conclusion: row.get(2)?,
                    note_id: row.get(3)?,
                    note_title: row.get(4)?,
                    status: row.get(5)?,
                    plan_date: row.get(6)?,
                    created_at: row.get(7)?,
                    updated_at: row.get(8)?,
                })
            })
            .optional()
            .map_err(|err| format!("查询 topics 失败: {err}"))?;
        Ok(topic)
    }

    /// 更新一条选题（只更新给出的字段），返回是否命中。
    ///
    /// # Errors
    /// SQL 失败。
    #[allow(clippy::too_many_arguments, reason = "选题更新字段与表列一一对应")]
    pub fn update_topic(
        &self,
        id: i64,
        status: Option<&str>,
        conclusion: Option<&str>,
        plan_date: Option<&str>,
        note_id: Option<&str>,
        note_title: Option<&str>,
        ts: i64,
    ) -> Result<bool, String> {
        let mut sets: Vec<&str> = Vec::new();
        let mut values: Vec<rusqlite::types::Value> = Vec::new();
        if let Some(status) = status {
            sets.push("status = ?");
            values.push(rusqlite::types::Value::Text(status.to_owned()));
        }
        if let Some(conclusion) = conclusion {
            sets.push("conclusion = ?");
            values.push(rusqlite::types::Value::Text(conclusion.to_owned()));
        }
        if let Some(plan_date) = plan_date {
            sets.push("plan_date = ?");
            values.push(rusqlite::types::Value::Text(plan_date.to_owned()));
        }
        if let Some(note_id) = note_id {
            sets.push("note_id = ?");
            values.push(rusqlite::types::Value::Text(note_id.to_owned()));
        }
        if let Some(note_title) = note_title {
            sets.push("note_title = ?");
            values.push(rusqlite::types::Value::Text(note_title.to_owned()));
        }
        if sets.is_empty() {
            return Ok(false);
        }
        sets.push("updated_at = ?");
        values.push(rusqlite::types::Value::Integer(ts));
        values.push(rusqlite::types::Value::Integer(id));
        let sql = format!("UPDATE topics SET {} WHERE id = ?", sets.join(", "));
        let changed = self
            .conn
            .execute(&sql, rusqlite::params_from_iter(values))
            .map_err(|err| format!("更新 topics 失败: {err}"))?;
        Ok(changed > 0)
    }

    /// 删除一条选题，返回是否命中。
    ///
    /// # Errors
    /// SQL 失败。
    pub fn delete_topic(&self, id: i64) -> Result<bool, String> {
        let changed = self
            .conn
            .execute("DELETE FROM topics WHERE id = ?1", params![id])
            .map_err(|err| format!("删除 topics 失败: {err}"))?;
        Ok(changed > 0)
    }

    /// 新增 / 更新对标账号（按 `user_id` 覆盖；空字段保留原值）。
    ///
    /// # Errors
    /// SQL 失败。
    pub fn upsert_benchmark(
        &self,
        user_id: &str,
        user_name: &str,
        note: &str,
        tags: &str,
        ts: i64,
    ) -> Result<(), String> {
        self.conn
            .execute(
                "INSERT INTO benchmarks (user_id, user_name, note, tags, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?5)
                 ON CONFLICT(user_id) DO UPDATE SET
                   user_name = CASE WHEN excluded.user_name <> '' THEN excluded.user_name ELSE benchmarks.user_name END,
                   note = CASE WHEN excluded.note <> '' THEN excluded.note ELSE benchmarks.note END,
                   tags = CASE WHEN excluded.tags <> '' THEN excluded.tags ELSE benchmarks.tags END,
                   updated_at = excluded.updated_at",
                params![user_id, user_name, note, tags, ts],
            )
            .map_err(|err| format!("写入 benchmarks 失败: {err}"))?;
        Ok(())
    }

    /// 查询对标账号（按更新时间倒序；`tag` 为可选子串过滤）。
    ///
    /// # Errors
    /// SQL 失败。
    pub fn list_benchmarks(
        &self,
        tag: Option<&str>,
        limit: usize,
    ) -> Result<Vec<Benchmark>, String> {
        use rusqlite::types::Value as SqlValue;
        let mut sql = String::from(
            "SELECT user_id, user_name, note, tags, created_at, updated_at FROM benchmarks WHERE 1=1",
        );
        let mut values: Vec<SqlValue> = Vec::new();
        if let Some(tag) = tag {
            sql.push_str(" AND tags LIKE ?");
            values.push(SqlValue::Text(format!("%{tag}%")));
        }
        sql.push_str(" ORDER BY updated_at DESC LIMIT ?");
        values.push(SqlValue::Integer(i64::try_from(limit).unwrap_or(i64::MAX)));
        let mut statement = self
            .conn
            .prepare(&sql)
            .map_err(|err| format!("查询 benchmarks 失败: {err}"))?;
        let rows = statement
            .query_map(rusqlite::params_from_iter(values), |row| {
                Ok(Benchmark {
                    user_id: row.get(0)?,
                    user_name: row.get(1)?,
                    note: row.get(2)?,
                    tags: row.get(3)?,
                    created_at: row.get(4)?,
                    updated_at: row.get(5)?,
                })
            })
            .map_err(|err| format!("查询 benchmarks 失败: {err}"))?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|err| format!("读取 benchmarks 失败: {err}"))
    }

    /// 删除一个对标账号，返回是否命中。
    ///
    /// # Errors
    /// SQL 失败。
    pub fn delete_benchmark(&self, user_id: &str) -> Result<bool, String> {
        let changed = self
            .conn
            .execute(
                "DELETE FROM benchmarks WHERE user_id = ?1",
                params![user_id],
            )
            .map_err(|err| format!("删除 benchmarks 失败: {err}"))?;
        Ok(changed > 0)
    }

    /// 新增一条发布历史，返回自增 ID。
    ///
    /// # Errors
    /// SQL 失败。
    pub fn insert_publish(&self, new: &NewPublish<'_>) -> Result<i64, String> {
        self.conn
            .execute(
                "INSERT INTO publish_history
                   (created_at, updated_at, title, desc, topics, media_kind, media_count,
                    media_paths, status, note_id, error, uploads, options)
                 VALUES (?1, ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
                params![
                    new.ts,
                    new.title,
                    new.desc,
                    new.topics,
                    new.media_kind,
                    new.media_count,
                    new.media_paths,
                    new.status,
                    new.note_id,
                    new.error,
                    new.uploads,
                    new.options
                ],
            )
            .map_err(|err| format!("写入 publish_history 失败: {err}"))?;
        Ok(self.conn.last_insert_rowid())
    }

    /// 更新发布历史的状态 / 笔记 ID / 失败原因 / 上传产物。
    ///
    /// # Errors
    /// SQL 失败。
    pub fn update_publish(
        &self,
        id: i64,
        status: &str,
        note_id: &str,
        error: &str,
        uploads: &str,
        ts: i64,
    ) -> Result<(), String> {
        self.conn
            .execute(
                "UPDATE publish_history SET
                   status = ?2,
                   note_id = CASE WHEN ?3 <> '' THEN ?3 ELSE note_id END,
                   error = ?4,
                   uploads = CASE WHEN ?5 <> '' THEN ?5 ELSE uploads END,
                   updated_at = ?6
                 WHERE id = ?1",
                params![id, status, note_id, error, uploads, ts],
            )
            .map_err(|err| format!("更新 publish_history 失败: {err}"))?;
        Ok(())
    }

    /// 列出发布历史（最新在前）。
    ///
    /// # Errors
    /// SQL 失败。
    pub fn list_publish(&self, limit: usize) -> Result<Vec<PublishRecord>, String> {
        let mut statement = self
            .conn
            .prepare(
                "SELECT id, created_at, updated_at, title, desc, topics, media_kind,
                        media_count, media_paths, status, note_id, error, uploads, options
                 FROM publish_history ORDER BY id DESC LIMIT ?1",
            )
            .map_err(|err| format!("查询 publish_history 失败: {err}"))?;
        let rows = statement
            .query_map(params![i64::try_from(limit).unwrap_or(i64::MAX)], |row| {
                Ok(PublishRecord {
                    id: row.get(0)?,
                    created_at: row.get(1)?,
                    updated_at: row.get(2)?,
                    title: row.get(3)?,
                    desc: row.get(4)?,
                    topics: row.get(5)?,
                    media_kind: row.get(6)?,
                    media_count: row.get(7)?,
                    media_paths: row.get(8)?,
                    status: row.get(9)?,
                    note_id: row.get(10)?,
                    error: row.get(11)?,
                    uploads: row.get(12)?,
                    options: row.get(13)?,
                })
            })
            .map_err(|err| format!("查询 publish_history 失败: {err}"))?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|err| format!("读取 publish_history 失败: {err}"))
    }

    /// 按 ID 读取发布历史。
    ///
    /// # Errors
    /// SQL 失败。
    pub fn get_publish(&self, id: i64) -> Result<Option<PublishRecord>, String> {
        let mut statement = self
            .conn
            .prepare(
                "SELECT id, created_at, updated_at, title, desc, topics, media_kind,
                        media_count, media_paths, status, note_id, error, uploads, options
                 FROM publish_history WHERE id = ?1",
            )
            .map_err(|err| format!("查询 publish_history 失败: {err}"))?;
        let mut rows = statement
            .query_map(params![id], |row| {
                Ok(PublishRecord {
                    id: row.get(0)?,
                    created_at: row.get(1)?,
                    updated_at: row.get(2)?,
                    title: row.get(3)?,
                    desc: row.get(4)?,
                    topics: row.get(5)?,
                    media_kind: row.get(6)?,
                    media_count: row.get(7)?,
                    media_paths: row.get(8)?,
                    status: row.get(9)?,
                    note_id: row.get(10)?,
                    error: row.get(11)?,
                    uploads: row.get(12)?,
                    options: row.get(13)?,
                })
            })
            .map_err(|err| format!("查询 publish_history 失败: {err}"))?;
        match rows.next() {
            Some(row) => row
                .map(Some)
                .map_err(|err| format!("读取 publish_history 失败: {err}")),
            None => Ok(None),
        }
    }

    /// 按标题查最近一条未失败的发布记录（发布前重复检查用）。
    ///
    /// # Errors
    /// SQL 失败。
    pub fn find_publish_by_title(&self, title: &str) -> Result<Option<PublishRecord>, String> {
        let mut statement = self
            .conn
            .prepare(
                "SELECT id, created_at, updated_at, title, desc, topics, media_kind,
                        media_count, media_paths, status, note_id, error, uploads, options
                 FROM publish_history
                 WHERE title = ?1 AND status IN ('attempt', 'success')
                 ORDER BY id DESC LIMIT 1",
            )
            .map_err(|err| format!("查询 publish_history 失败: {err}"))?;
        let mut rows = statement
            .query_map(params![title], |row| {
                Ok(PublishRecord {
                    id: row.get(0)?,
                    created_at: row.get(1)?,
                    updated_at: row.get(2)?,
                    title: row.get(3)?,
                    desc: row.get(4)?,
                    topics: row.get(5)?,
                    media_kind: row.get(6)?,
                    media_count: row.get(7)?,
                    media_paths: row.get(8)?,
                    status: row.get(9)?,
                    note_id: row.get(10)?,
                    error: row.get(11)?,
                    uploads: row.get(12)?,
                    options: row.get(13)?,
                })
            })
            .map_err(|err| format!("查询 publish_history 失败: {err}"))?;
        match rows.next() {
            Some(row) => row
                .map(Some)
                .map_err(|err| format!("读取 publish_history 失败: {err}")),
            None => Ok(None),
        }
    }

    /// 登记 / 更新素材（按路径覆盖元数据，标签为空时保留原值），返回素材 ID。
    ///
    /// # Errors
    /// SQL 失败。
    #[allow(clippy::too_many_arguments, reason = "素材字段与表列一一对应")]
    pub fn upsert_asset(
        &self,
        path: &str,
        kind: &str,
        width: i64,
        height: i64,
        bytes: i64,
        tags: &str,
        cover_path: &str,
        ts: i64,
    ) -> Result<i64, String> {
        self.conn
            .execute(
                "INSERT INTO assets (path, kind, width, height, bytes, tags, cover_path, created_at, last_used_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 0)
                 ON CONFLICT(path) DO UPDATE SET
                   kind = excluded.kind,
                   width = excluded.width,
                   height = excluded.height,
                   bytes = excluded.bytes,
                   tags = CASE WHEN excluded.tags <> '' THEN excluded.tags ELSE assets.tags END,
                   cover_path = CASE WHEN excluded.cover_path <> '' THEN excluded.cover_path ELSE assets.cover_path END",
                params![path, kind, width, height, bytes, tags, cover_path, ts],
            )
            .map_err(|err| format!("写入 assets 失败: {err}"))?;
        self.conn
            .query_row(
                "SELECT id FROM assets WHERE path = ?1",
                params![path],
                |row| row.get(0),
            )
            .map_err(|err| format!("查询 assets 失败: {err}"))
    }

    /// 查询素材（可按类型 / 标签过滤，按最近使用时间倒序）。
    ///
    /// # Errors
    /// SQL 失败。
    pub fn list_assets(
        &self,
        kind: Option<&str>,
        tag: Option<&str>,
        limit: usize,
    ) -> Result<Vec<Asset>, String> {
        use rusqlite::types::Value as SqlValue;
        let mut sql = String::from(
            "SELECT id, path, kind, width, height, bytes, tags, cover_path, created_at, last_used_at
             FROM assets WHERE 1=1",
        );
        let mut values: Vec<SqlValue> = Vec::new();
        if let Some(kind) = kind {
            sql.push_str(" AND kind = ?");
            values.push(SqlValue::Text(kind.to_owned()));
        }
        if let Some(tag) = tag {
            sql.push_str(" AND tags LIKE ?");
            values.push(SqlValue::Text(format!("%{tag}%")));
        }
        sql.push_str(" ORDER BY last_used_at DESC, id DESC LIMIT ?");
        values.push(SqlValue::Integer(i64::try_from(limit).unwrap_or(i64::MAX)));
        let mut statement = self
            .conn
            .prepare(&sql)
            .map_err(|err| format!("查询 assets 失败: {err}"))?;
        let rows = statement
            .query_map(rusqlite::params_from_iter(values), |row| {
                Ok(Asset {
                    id: row.get(0)?,
                    path: row.get(1)?,
                    kind: row.get(2)?,
                    width: row.get(3)?,
                    height: row.get(4)?,
                    bytes: row.get(5)?,
                    tags: row.get(6)?,
                    cover_path: row.get(7)?,
                    created_at: row.get(8)?,
                    last_used_at: row.get(9)?,
                })
            })
            .map_err(|err| format!("查询 assets 失败: {err}"))?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|err| format!("读取 assets 失败: {err}"))
    }

    /// 按 ID 读取素材。
    ///
    /// # Errors
    /// SQL 失败。
    pub fn get_asset(&self, id: i64) -> Result<Option<Asset>, String> {
        let mut statement = self
            .conn
            .prepare(
                "SELECT id, path, kind, width, height, bytes, tags, cover_path, created_at, last_used_at
                 FROM assets WHERE id = ?1",
            )
            .map_err(|err| format!("查询 assets 失败: {err}"))?;
        let mut rows = statement
            .query_map(params![id], |row| {
                Ok(Asset {
                    id: row.get(0)?,
                    path: row.get(1)?,
                    kind: row.get(2)?,
                    width: row.get(3)?,
                    height: row.get(4)?,
                    bytes: row.get(5)?,
                    tags: row.get(6)?,
                    cover_path: row.get(7)?,
                    created_at: row.get(8)?,
                    last_used_at: row.get(9)?,
                })
            })
            .map_err(|err| format!("查询 assets 失败: {err}"))?;
        match rows.next() {
            Some(row) => row
                .map(Some)
                .map_err(|err| format!("读取 assets 失败: {err}")),
            None => Ok(None),
        }
    }

    /// 标记素材最近使用时间。
    ///
    /// # Errors
    /// SQL 失败。
    pub fn mark_asset_used(&self, id: i64, ts: i64) -> Result<(), String> {
        self.conn
            .execute(
                "UPDATE assets SET last_used_at = ?2 WHERE id = ?1",
                params![id, ts],
            )
            .map_err(|err| format!("更新 assets 失败: {err}"))?;
        Ok(())
    }

    /// 删除素材，返回是否命中。
    ///
    /// # Errors
    /// SQL 失败。
    pub fn delete_asset(&self, id: i64) -> Result<bool, String> {
        let changed = self
            .conn
            .execute("DELETE FROM assets WHERE id = ?1", params![id])
            .map_err(|err| format!("删除 assets 失败: {err}"))?;
        Ok(changed > 0)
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
        assert_eq!(
            db.xsec_token_for("n1").expect("token").as_deref(),
            Some("tok")
        );
        assert!(db.xsec_token_for("nope").expect("token").is_none());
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
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&source_path)
                .expect("meta")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600, "指标库文件权限应为 0600");
        }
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
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&backup_path)
                .expect("meta")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600, "备份库文件权限应为 0600");
        }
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
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let auto_mode = std::fs::metadata(&auto).expect("meta").permissions().mode() & 0o777;
            assert_eq!(auto_mode, 0o600, "自动备份库文件权限应为 0600");
            let restored_mode = std::fs::metadata(&source_path)
                .expect("meta")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(restored_mode, 0o600, "恢复后的库文件权限应为 0600");
        }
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
        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .expect("读版本");
        assert_eq!(version, SCHEMA_VERSION, "迁移后应写入当前结构版本");
    }

    #[test]
    fn schema_version_gate_skips_reinit_on_reopen() {
        let dir = std::env::temp_dir().join(format!("xhsctl-db-ver-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("建目录");
        let path = dir.join("ver.db");
        let db = Db::open(&path).expect("首次打开");
        let version: i64 = db
            .conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .expect("读版本");
        assert_eq!(version, SCHEMA_VERSION);
        drop(db);
        // 再次打开走版本门禁（不重建表、不报错）
        let db = Db::open(&path).expect("再次打开");
        db.upsert_note(&TrackedNote {
            note_id: "n1".to_owned(),
            xsec_token: "tok".to_owned(),
            title: "标题".to_owned(),
            user_id: "u1".to_owned(),
            user_name: "作者".to_owned(),
            updated_at: 1,
        })
        .expect("写入");
        assert_eq!(db.tracked_notes().expect("读").len(), 1);
    }

    #[test]
    fn cached_metric_queries_are_repeatable() {
        let db = Db::open_in_memory().expect("内存库");
        db.record_metrics(
            "n1",
            &MetricPoint {
                ts: 10,
                liked: 1,
                collected: 2,
                comment: 3,
                share: 4,
            },
        )
        .expect("写入 10");
        db.record_metrics(
            "n1",
            &MetricPoint {
                ts: 20,
                liked: 5,
                collected: 6,
                comment: 7,
                share: 8,
            },
        )
        .expect("写入 20");
        for _ in 0..3 {
            let series = db.metrics_between("n1", 0).expect("series");
            assert_eq!(series.len(), 2);
            assert_eq!(series[0].ts, 10);
            assert_eq!(series[1].liked, 5);
            assert_eq!(
                db.latest_metrics("n1").expect("latest").expect("some").ts,
                20
            );
            assert_eq!(db.metrics_between("n1", 15).expect("since").len(), 1);
            assert!(db.latest_metrics("missing").expect("missing").is_none());
        }
    }

    #[test]
    fn integrity_check_on_new_db() {
        let db = Db::open_in_memory().expect("内存库");
        assert!(db.integrity_check().expect("检查"));
    }

    #[test]
    fn topics_crud_and_filter() {
        let db = Db::open_in_memory().expect("内存库");
        let id1 = db
            .insert_topic(
                "咖啡探店",
                "中位点赞 100",
                "n1",
                "标题1",
                "idea",
                "2026-12-30",
                10,
            )
            .expect("插入1");
        let id2 = db
            .insert_topic("咖啡器具", "", "", "", "planned", "", 20)
            .expect("插入2");
        let all = db.list_topics(None, None, 10).expect("list");
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].id, id2, "按更新时间倒序");
        let by_status = db.list_topics(Some("idea"), None, 10).expect("status");
        assert_eq!(by_status.len(), 1);
        assert_eq!(by_status[0].keyword, "咖啡探店");
        let by_kw = db.list_topics(None, Some("器具"), 10).expect("kw");
        assert_eq!(by_kw.len(), 1);
        assert!(
            db.update_topic(
                id1,
                Some("drafted"),
                Some("新结论"),
                Some("2027-01-02"),
                None,
                None,
                30
            )
            .expect("update")
        );
        assert!(
            !db.update_topic(999, Some("idea"), None, None, None, None, 31)
                .expect("miss")
        );
        let fetched = db.get_topic(1).expect("get").expect("应存在");
        assert_eq!(fetched.keyword, "咖啡探店");
        assert_eq!(fetched.status, "drafted");
        assert!(db.get_topic(999).expect("get").is_none());
        let updated = db.list_topics(None, Some("探店"), 10).expect("list");
        assert_eq!(updated[0].status, "drafted");
        assert_eq!(updated[0].conclusion, "新结论");
        assert_eq!(updated[0].plan_date, "2027-01-02");
        assert!(db.delete_topic(id2).expect("delete"));
        assert!(!db.delete_topic(id2).expect("delete again"));
        assert_eq!(db.list_topics(None, None, 10).expect("list").len(), 1);
    }

    #[test]
    fn benchmarks_upsert_and_filter() {
        let db = Db::open_in_memory().expect("内存库");
        db.upsert_benchmark("u1", "作者A", "对标文案", "美妆,测评", 10)
            .expect("upsert");
        db.upsert_benchmark("u2", "作者B", "", "咖啡", 20)
            .expect("upsert2");
        // 覆盖时保留空字段的原值
        db.upsert_benchmark("u1", "", "更新备注", "", 30)
            .expect("upsert3");
        let all = db.list_benchmarks(None, 10).expect("list");
        assert_eq!(all.len(), 2);
        let u1 = all.iter().find(|b| b.user_id == "u1").expect("u1");
        assert_eq!(u1.user_name, "作者A");
        assert_eq!(u1.note, "更新备注");
        assert_eq!(u1.tags, "美妆,测评");
        assert_eq!(u1.created_at, 10);
        assert_eq!(u1.updated_at, 30);
        let by_tag = db.list_benchmarks(Some("美妆"), 10).expect("tag");
        assert_eq!(by_tag.len(), 1);
        assert!(db.delete_benchmark("u2").expect("delete"));
        assert!(!db.delete_benchmark("u2").expect("miss"));
    }

    #[test]
    fn assets_upsert_list_and_use() {
        let db = Db::open_in_memory().expect("内存库");
        let id = db
            .upsert_asset("/tmp/a.png", "image", 100, 50, 1000, "封面,美妆", "", 10)
            .expect("upsert");
        let same = db
            .upsert_asset("/tmp/a.png", "image", 100, 50, 1000, "", "", 20)
            .expect("upsert2");
        assert_eq!(id, same, "同路径返回同 ID");
        db.upsert_asset(
            "/tmp/b.mp4",
            "video",
            720,
            1280,
            5000,
            "视频",
            "/tmp/b.jpg",
            30,
        )
        .expect("video");
        let all = db.list_assets(None, None, 10).expect("list");
        assert_eq!(all.len(), 2);
        let image = all.iter().find(|a| a.id == id).expect("image");
        assert_eq!(image.tags, "封面,美妆", "空标签保留原值");
        let by_kind = db.list_assets(Some("video"), None, 10).expect("kind");
        assert_eq!(by_kind.len(), 1);
        assert_eq!(by_kind[0].cover_path, "/tmp/b.jpg");
        let by_tag = db.list_assets(None, Some("美妆"), 10).expect("tag");
        assert_eq!(by_tag.len(), 1);
        db.mark_asset_used(id, 99).expect("used");
        let used = db.get_asset(id).expect("get").expect("some");
        assert_eq!(used.last_used_at, 99);
        assert!(db.delete_asset(id).expect("delete"));
        assert!(db.get_asset(id).expect("get").is_none());
    }

    #[test]
    fn publish_history_roundtrip_and_duplicate_lookup() {
        let db = Db::open_in_memory().expect("内存库");
        let id = db
            .insert_publish(&NewPublish {
                title: "标题",
                desc: "正文",
                topics: r#"["话题"]"#,
                media_kind: "image",
                media_count: 1,
                media_paths: r#"["/tmp/a.png"]"#,
                status: "attempt",
                note_id: "",
                error: "",
                uploads: "[]",
                options: r#"{"privacy_type":0}"#,
                ts: 100,
            })
            .expect("insert");
        let found = db
            .find_publish_by_title("标题")
            .expect("find")
            .expect("some");
        assert_eq!(found.id, id);
        assert_eq!(found.status, "attempt");

        db.update_publish(id, "failed", "", "risk", r#"[{"file_id":"f1"}]"#, 200)
            .expect("update failed");
        assert!(
            db.find_publish_by_title("标题").expect("find").is_none(),
            "失败记录不阻止重试"
        );
        db.update_publish(id, "success", "note-1", "", "", 300)
            .expect("update success");
        let found = db
            .find_publish_by_title("标题")
            .expect("find")
            .expect("some");
        assert_eq!(found.status, "success");
        assert_eq!(found.note_id, "note-1");
        assert_eq!(
            found.uploads, r#"[{"file_id":"f1"}]"#,
            "空 uploads 保留原值"
        );
        let all = db.list_publish(10).expect("list");
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].updated_at, 300);
        let by_id = db.get_publish(id).expect("get").expect("some");
        assert_eq!(by_id.options, r#"{"privacy_type":0}"#);
        assert!(db.get_publish(999).expect("get").is_none());
    }
}
