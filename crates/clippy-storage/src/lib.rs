mod archive;
mod archive_format;
mod image_revisions;
mod maintenance;
mod pin_workspace;
mod service;
mod stats;
mod translation_history;
mod url_cache;

pub use archive::{
    ArchiveClipSnapshot, ArchiveGroupSnapshot, ArchiveRevisionSnapshot, ArchiveScope,
    ArchiveSnapshot, ArchiveWorkspaceContentSnapshot, ArchiveWorkspaceSnapshot, ImportSummary,
};
pub use archive_format::{read_archive, write_archive, write_new_archive, ArchiveExportResult};
pub use image_revisions::{ImageRevisionWrite, StoredImageRevision};
pub use pin_workspace::{
    PinWorkspaceGroup, PinWorkspaceItemWrite, PinWorkspacePresentation, StoredPinPlacement,
    StoredPinWorkspaceContent, StoredPinWorkspaceItem, StoredPinWorkspaceSummary,
};
pub use service::{ClipListRequest, StorageClient, StorageDispatchError, StorageRuntime};
pub use translation_history::NewTranslation;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ClipCounts {
    pub all: usize,
    pub favorites: usize,
}

#[derive(Debug, Clone)]
pub struct ClipListPage {
    pub items: Vec<ClipItem>,
    pub counts: ClipCounts,
    pub has_more: bool,
}

use clippy_core::models::{ClipItem, ContentType};
use clippy_private_files::{ensure_private_file, restrict_file};
use rusqlite::{params, Connection, OptionalExtension, Result as SqlResult};
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::time::{SystemTime, UNIX_EPOCH};
use thiserror::Error;

#[derive(Error, Debug)]
pub enum StorageError {
    #[error("数据库操作失败: {0}")]
    Database(#[from] rusqlite::Error),
    #[error("本地文件操作失败: {0}")]
    Io(#[from] std::io::Error),
    #[error("图片修订数据不一致: {0}")]
    Invariant(String),
    #[error("Pin 工作区数据不一致: {0}")]
    PinWorkspaceInvariant(String),
}

impl StorageError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Database(_) => "database",
            Self::Io(_) => "io",
            Self::Invariant(_) => "image_revision_invariant",
            Self::PinWorkspaceInvariant(_) => "pin_workspace_invariant",
        }
    }

    pub fn is_not_found(&self) -> bool {
        matches!(self, Self::Database(rusqlite::Error::QueryReturnedNoRows))
    }
}

pub struct StorageEngine {
    conn: Connection,
}

pub fn backup_database(source: &Path, destination: &Path) -> Result<(), StorageError> {
    let source = Connection::open_with_flags(source, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    ensure_private_file(destination)?;
    source.backup("main", destination, rusqlite::backup::NO_PROGRESS)?;
    std::fs::OpenOptions::new()
        .write(true)
        .open(destination)?
        .sync_all()?;
    Ok(())
}

/// 此操作只接受升级快照。保留收藏、Pin 和旧库格式，并清除临时敏感项及 SQLite 中的残留。
pub fn sanitize_upgrade_backup(path: &Path) -> Result<(), StorageError> {
    let engine = StorageEngine {
        conn: Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)?,
    };
    let conn = &engine.conn;
    conn.execute_batch("PRAGMA journal_mode = DELETE; PRAGMA secure_delete = ON; PRAGMA foreign_keys = ON; PRAGMA temp_store = MEMORY;")?;
    let tx = conn.unchecked_transaction()?;
    let has_sensitive_flag: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('clips') WHERE name = 'is_sensitive')",
        [],
        |row| row.get(0),
    )?;
    let has_table = |name: &str| {
        tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type = 'table' AND name = ?1)",
            [name],
            |row| row.get::<_, bool>(0),
        )
    };
    let has_image_revisions = has_sensitive_flag && has_table("clip_image_revisions")?;
    if has_image_revisions {
        tx.execute_batch(
            "CREATE TEMP TABLE upgrade_removed_revisions AS
                 SELECT revision_id AS id FROM clip_image_revisions JOIN clips ON clip_id = clips.id
                 WHERE is_sensitive = 1 AND is_favorite = 0
                 UNION SELECT image_revisions.id FROM image_revisions JOIN clips ON image_asset_id = asset_id
                 WHERE is_sensitive = 1 AND is_favorite = 0;
             CREATE TEMP TABLE upgrade_removed_assets AS
                 SELECT image_asset_id AS id FROM clips
                 WHERE image_asset_id IS NOT NULL AND is_sensitive = 1 AND is_favorite = 0
                 UNION SELECT asset_id FROM image_revisions WHERE id IN (SELECT id FROM upgrade_removed_revisions);",
        )?;
    }
    if has_sensitive_flag {
        tx.execute(
            "DELETE FROM clips WHERE is_sensitive = 1 AND is_favorite = 0",
            [],
        )?;
    }
    if has_table("translation_history")? {
        engine.purge_orphan_translations()?;
    }
    if has_image_revisions {
        if has_table("pin_workspace_items")? {
            tx.execute_batch(
                "DELETE FROM upgrade_removed_revisions WHERE EXISTS (
                     SELECT 1 FROM pin_workspace_items WHERE revision_id = upgrade_removed_revisions.id
                 );",
            )?;
        }
        tx.execute_batch(
            "DELETE FROM image_revisions WHERE id IN (SELECT id FROM upgrade_removed_revisions) AND NOT EXISTS (
                 SELECT 1 FROM clip_image_revisions WHERE revision_id = image_revisions.id
             );
             DELETE FROM image_assets WHERE id IN (SELECT id FROM upgrade_removed_assets) AND NOT EXISTS (
                 SELECT 1 FROM clips WHERE image_asset_id = image_assets.id
             ) AND NOT EXISTS (
                 SELECT 1 FROM image_revisions WHERE asset_id = image_assets.id
             );",
        )?;
    }
    if has_table("clips_fts")? {
        tx.execute_batch(
            "DROP TABLE IF EXISTS clips_fts;
             CREATE VIRTUAL TABLE clips_fts USING fts5(text_content);",
        )?;
        if has_sensitive_flag {
            rebuild_fts_index(&tx)?;
        } else {
            tx.execute(
                "INSERT INTO clips_fts(rowid, text_content)
                 SELECT id, text_content FROM clips
                 WHERE text_content IS NOT NULL",
                [],
            )?;
        }
    }
    tx.commit()?;
    // 普通 DELETE 即便启用 secure_delete，也无法清掉早先留在空闲页的字节。
    conn.execute_batch("VACUUM;")?;
    restrict_file(path)?;
    Ok(())
}

/// 面向受限本地识别的图片读取结果。超限 BLOB 在 SQL `CASE` 分支中保持 NULL，
/// 不会被 rusqlite 物化为 `Vec<u8>`。
#[derive(Debug, PartialEq, Eq)]
pub enum BoundedImageData {
    ClipNotFound,
    NotImage,
    Missing,
    TooLarge,
    Bytes(Vec<u8>),
}

pub struct BoundedImageSnapshot {
    pub content_hash: String,
    pub is_sensitive: bool,
    pub image: BoundedImageData,
}

/// 获取当前 Unix 时间戳（秒）
fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

fn sanitize_search_query(query: &str) -> String {
    query
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .collect::<String>()
}

fn like_pattern(query: &str) -> String {
    let mut pattern = String::with_capacity(query.len() + 2);
    pattern.push('%');
    for ch in query.chars() {
        match ch {
            '%' | '_' | '\\' => {
                pattern.push('\\');
                pattern.push(ch);
            }
            _ => pattern.push(ch),
        }
    }
    pattern.push('%');
    pattern
}

const MAX_GET_CLIPS_LIMIT: i64 = 500;

fn clamp_pagination(offset: i64, limit: i64) -> (i64, i64) {
    (offset.max(0), limit.clamp(0, MAX_GET_CLIPS_LIMIT))
}

fn combined_fts_text(text_content: Option<&str>, ocr_text: Option<&str>) -> Option<String> {
    match (text_content, ocr_text) {
        (None, None) => None,
        (Some(text), None) | (Some(text), Some("")) => Some(text.to_owned()),
        (None, Some(ocr)) | (Some(""), Some(ocr)) => Some(ocr.to_owned()),
        (Some(text), Some(ocr)) => Some(format!("{text}\n{ocr}")),
    }
}

fn build_fts_prefix_query(query: &str) -> Option<String> {
    if query
        .chars()
        .any(|ch| !ch.is_ascii_alphanumeric() && !ch.is_ascii_whitespace())
    {
        return None;
    }

    let tokens: Vec<String> = query
        .split_whitespace()
        .filter(|token| !token.is_empty())
        .map(|token| format!("{}*", token))
        .collect();

    if tokens.is_empty() {
        None
    } else {
        Some(tokens.join(" "))
    }
}

const SQLITE_AUTO_VACUUM_INCREMENTAL: i64 = 2;
const STARTUP_RECLAIM_FREELIST_THRESHOLD: i64 = 256;
pub(crate) const INCREMENTAL_VACUUM_BATCH_PAGES: u32 = 256;
pub(crate) const FULL_RECLAIM_DELETE_BATCH: usize = 32;

impl StorageEngine {
    /// 打开文件数据库并初始化表结构
    pub fn new(db_path: &Path) -> Result<Self, StorageError> {
        ensure_private_file(db_path)?;
        let conn = Connection::open(db_path)?;
        let engine = Self { conn };
        engine.init_tables()?;
        if let Err(error) = engine.ensure_incremental_auto_vacuum() {
            log::warn!("Clippy storage: 跳过本次数据库空间回收迁移: {error}");
        }
        engine.restrict_sidecar_permissions(db_path)?;
        Ok(engine)
    }

    /// 打开内存数据库并初始化表结构（用于测试）
    pub fn new_in_memory() -> Result<Self, StorageError> {
        let conn = Connection::open_in_memory()?;
        let engine = Self { conn };
        engine.init_tables()?;
        Ok(engine)
    }

    /// 创建表、FTS5 虚拟表和索引
    fn init_tables(&self) -> Result<(), StorageError> {
        // 新建数据库在建表前启用增量 auto_vacuum，避免后续删除条目形成只增不缩的 freelist。
        // 降低 SQLite 内存占用：128 页 × 4KB = 512KB cache；WAL 模式提升读写并发。
        self.conn.execute_batch(
            "
            PRAGMA auto_vacuum = INCREMENTAL;
            PRAGMA journal_mode = WAL;
            PRAGMA secure_delete = ON;
            PRAGMA foreign_keys = ON;
            PRAGMA cache_size = 128;
            PRAGMA temp_store = MEMORY;

            CREATE TABLE IF NOT EXISTS clips (
                id           INTEGER PRIMARY KEY AUTOINCREMENT,
                content_type TEXT NOT NULL,
                text_content TEXT,
                html_content TEXT,
                image_data   BLOB,
                content_hash TEXT NOT NULL UNIQUE,
                is_favorite  INTEGER DEFAULT 0,
                created_at   INTEGER NOT NULL,
                byte_size    INTEGER NOT NULL
            );

            CREATE VIRTUAL TABLE IF NOT EXISTS clips_fts USING fts5(
                text_content
            );

            CREATE INDEX IF NOT EXISTS idx_clips_created_at ON clips(created_at DESC);
            CREATE INDEX IF NOT EXISTS idx_clips_favorite   ON clips(is_favorite, created_at DESC);

            CREATE TABLE IF NOT EXISTS schema_meta (
                key   TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );
            ",
        )?;

        // 迁移：添加 ocr_text 字段（已有数据库可能缺少此列）
        let has_ocr_col: bool = self
            .conn
            .prepare("SELECT COUNT(*) FROM pragma_table_info('clips') WHERE name='ocr_text'")?
            .query_row([], |r| r.get::<_, i64>(0))
            .map(|n| n > 0)
            .unwrap_or(false);
        if !has_ocr_col {
            self.conn
                .execute("ALTER TABLE clips ADD COLUMN ocr_text TEXT", [])?;
        }

        // 迁移：添加 is_sensitive 字段（敏感内容自动检测）
        let has_sensitive_col: bool = self
            .conn
            .prepare("SELECT COUNT(*) FROM pragma_table_info('clips') WHERE name='is_sensitive'")?
            .query_row([], |r| r.get::<_, i64>(0))
            .map(|n| n > 0)
            .unwrap_or(false);
        if !has_sensitive_col {
            self.conn.execute(
                "ALTER TABLE clips ADD COLUMN is_sensitive INTEGER DEFAULT 0",
                [],
            )?;
        }

        self.migrate_use_order()?;
        self.migrate_image_revisions()?;
        self.migrate_pin_workspace()?;

        // URL 元数据缓存表
        self.conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS url_meta_cache (
                url         TEXT PRIMARY KEY,
                title       TEXT,
                description TEXT,
                favicon     TEXT,
                site_name   TEXT,
                fetched_at  INTEGER NOT NULL
            );",
        )?;

        // 翻译历史表。clip_id = 0 表示不来自剪贴板条目（选区翻译或临时文本）：
        // SQLite 的 UNIQUE 不约束 NULL，用 0 作哨兵才能对这类记录同样去重。
        self.conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS translation_history (
                id              INTEGER PRIMARY KEY AUTOINCREMENT,
                clip_id         INTEGER NOT NULL DEFAULT 0,
                provider        TEXT NOT NULL,
                source_language TEXT NOT NULL,
                target_language TEXT NOT NULL,
                source_hash     TEXT NOT NULL,
                source_text     TEXT NOT NULL,
                translated_text TEXT NOT NULL,
                created_at      INTEGER NOT NULL
            );

            CREATE UNIQUE INDEX IF NOT EXISTS idx_translation_history_unique
                ON translation_history(clip_id, provider, target_language, source_hash);
            CREATE INDEX IF NOT EXISTS idx_translation_history_created_at
                ON translation_history(created_at DESC);",
        )?;

        self.rebuild_fts_once("search_v4_ocr_no_sensitive")?;

        Ok(())
    }

    fn migrate_image_revisions(&self) -> Result<(), StorageError> {
        let tx = self.conn.unchecked_transaction()?;
        self.conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS image_assets (
                id           INTEGER PRIMARY KEY AUTOINCREMENT,
                source_hash  TEXT NOT NULL UNIQUE,
                png          BLOB NOT NULL,
                width        INTEGER NOT NULL CHECK(width > 0),
                height       INTEGER NOT NULL CHECK(height > 0),
                byte_size    INTEGER NOT NULL CHECK(byte_size >= 0),
                created_at   INTEGER NOT NULL
            );",
        )?;
        let has_asset_column: bool = self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('clips') WHERE name='image_asset_id')",
            [],
            |row| row.get(0),
        )?;
        if !has_asset_column {
            self.conn.execute(
                "ALTER TABLE clips ADD COLUMN image_asset_id INTEGER REFERENCES image_assets(id) ON DELETE RESTRICT",
                [],
            )?;
        }
        self.conn.execute_batch(
            "CREATE INDEX IF NOT EXISTS idx_clips_image_asset ON clips(image_asset_id);
             CREATE TABLE IF NOT EXISTS image_revisions (
                id               INTEGER PRIMARY KEY AUTOINCREMENT,
                asset_id         INTEGER NOT NULL REFERENCES image_assets(id) ON DELETE RESTRICT,
                renderer_version INTEGER NOT NULL,
                source_width     INTEGER NOT NULL,
                source_height    INTEGER NOT NULL,
                annotations_json TEXT NOT NULL,
                adjustments_json TEXT NOT NULL,
                document_hash    TEXT NOT NULL,
                rendered_hash    TEXT NOT NULL,
                created_at       INTEGER NOT NULL,
                UNIQUE(asset_id, document_hash)
             );
             CREATE INDEX IF NOT EXISTS idx_image_revisions_rendered_hash
                ON image_revisions(rendered_hash, id DESC);
             CREATE TABLE IF NOT EXISTS clip_image_revisions (
                clip_id      INTEGER PRIMARY KEY REFERENCES clips(id) ON DELETE CASCADE,
                revision_id  INTEGER NOT NULL REFERENCES image_revisions(id) ON DELETE RESTRICT
             );
             CREATE INDEX IF NOT EXISTS idx_clip_image_revisions_revision
                ON clip_image_revisions(revision_id);",
        )?;
        tx.commit()?;
        Ok(())
    }

    /// 用持久序号表达每次使用，而 created_at 继续保留秒级时间和敏感内容 TTL 合同。
    fn migrate_use_order(&self) -> Result<(), StorageError> {
        let tx = self.conn.unchecked_transaction()?;
        let has_column: bool = self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('clips') WHERE name='use_order')",
            [],
            |row| row.get(0),
        )?;
        if !has_column {
            self.conn.execute(
                "ALTER TABLE clips ADD COLUMN use_order INTEGER NOT NULL DEFAULT 0",
                [],
            )?;
            // 旧同秒记录的真实使用顺序不可恢复；按原时间/id 确定性回填。
            self.conn.execute_batch(
                "WITH ranked AS (
                    SELECT id, ROW_NUMBER() OVER (ORDER BY created_at ASC, id ASC) AS rank FROM clips
                 ) UPDATE clips SET use_order = (SELECT rank FROM ranked WHERE ranked.id = clips.id);"
            )?;
        }
        self.conn.execute_batch(
            "INSERT INTO schema_meta(key, value)
                VALUES ('clip_use_order', (SELECT COALESCE(MAX(use_order), 0) FROM clips))
             ON CONFLICT(key) DO UPDATE SET value = MAX(CAST(value AS INTEGER), CAST(excluded.value AS INTEGER));
             CREATE INDEX IF NOT EXISTS idx_clips_use_order ON clips(use_order DESC, id DESC);
             CREATE INDEX IF NOT EXISTS idx_clips_favorite_use_order ON clips(is_favorite, use_order DESC, id DESC);"
        )?;
        tx.commit()?;
        Ok(())
    }

    /// 必须在条目写入事务内调用：失败会连同计数回滚，清空历史也不倒退。
    fn next_use_order(&self) -> Result<i64, StorageError> {
        Ok(self.conn.query_row(
            "UPDATE schema_meta SET value = CAST(value AS INTEGER) + 1
             WHERE key = 'clip_use_order' AND CAST(value AS INTEGER) < 9223372036854775807
             RETURNING CAST(value AS INTEGER)",
            [],
            |row| row.get(0),
        )?)
    }

    fn restrict_sidecar_permissions(&self, db_path: &Path) -> Result<(), StorageError> {
        for suffix in ["-wal", "-shm"] {
            let mut sidecar_name = db_path.as_os_str().to_os_string();
            sidecar_name.push(suffix);
            let sidecar = PathBuf::from(sidecar_name);
            if sidecar.exists() {
                restrict_file(&sidecar)?;
            }
        }
        Ok(())
    }

    fn rebuild_fts_once(&self, version: &str) -> Result<(), StorageError> {
        let key = "fts_rebuild_version";
        let current = self
            .conn
            .query_row(
                "SELECT value FROM schema_meta WHERE key = ?1",
                params![key],
                |row| row.get::<_, String>(0),
            )
            .optional()?;

        if current.as_deref() != Some(version) {
            let tx = self.conn.unchecked_transaction()?;
            tx.execute_batch(
                "DROP TABLE IF EXISTS clips_fts;
                 CREATE VIRTUAL TABLE clips_fts USING fts5(text_content);",
            )?;
            rebuild_fts_index(&tx)?;
            tx.execute(
                "INSERT OR REPLACE INTO schema_meta (key, value) VALUES (?1, ?2)",
                params![key, version],
            )?;
            tx.commit()?;
            self.shrink_memory();
        }

        Ok(())
    }

    /// 在重操作后尽量释放 SQLite 页缓存、排序缓冲与空闲堆内存。
    fn shrink_memory(&self) {
        let _ = self.conn.execute_batch("PRAGMA shrink_memory;");
    }

    /// 兼容旧版 `auto_vacuum = NONE` 文件库：首次启动执行一次 `VACUUM` 开启增量回收，
    /// 若已启用增量模式且空闲页累计较大，则在启动时主动整理并截断 WAL。
    fn ensure_incremental_auto_vacuum(&self) -> Result<bool, StorageError> {
        let mode: i64 = self
            .conn
            .query_row("PRAGMA auto_vacuum;", [], |row| row.get(0))?;
        if mode != SQLITE_AUTO_VACUUM_INCREMENTAL {
            self.conn.execute_batch(
                "
                PRAGMA auto_vacuum = INCREMENTAL;
                VACUUM;
                PRAGMA wal_checkpoint(TRUNCATE);
                ",
            )?;
            self.shrink_memory();
            return Ok(true);
        }
        let freelist_count: i64 = self
            .conn
            .query_row("PRAGMA freelist_count;", [], |row| row.get(0))?;
        if freelist_count >= STARTUP_RECLAIM_FREELIST_THRESHOLD {
            self.reclaim_freelist(None, true);
            return Ok(true);
        }
        Ok(false)
    }

    /// 回收 SQLite freelist 空闲页并在需要时截断 WAL，最后释放页缓存。
    pub(crate) fn reclaim_freelist(&self, max_pages: Option<u32>, truncate_wal: bool) {
        let auto_vacuum: i64 = self
            .conn
            .query_row("PRAGMA auto_vacuum;", [], |row| row.get(0))
            .unwrap_or(0);
        let mut reclaimed = false;
        if auto_vacuum == SQLITE_AUTO_VACUUM_INCREMENTAL {
            let freelist_count: i64 = self
                .conn
                .query_row("PRAGMA freelist_count;", [], |row| row.get(0))
                .unwrap_or(0);
            if freelist_count > 0 {
                // `PRAGMA incremental_vacuum` 每释放一页返回一行，必须遍历完整结果集而非单步 execute_batch。
                let vacuum_result = match max_pages {
                    Some(pages) if pages > 0 => {
                        self.conn
                            .pragma(None, "incremental_vacuum", pages, |_| Ok(()))
                    }
                    _ => self
                        .conn
                        .pragma_query(None, "incremental_vacuum", |_| Ok(())),
                };
                reclaimed = vacuum_result.is_ok();
            }
        }
        if truncate_wal {
            let _ = self.conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
        } else if reclaimed {
            let _ = self.conn.execute_batch("PRAGMA wal_checkpoint(PASSIVE);");
        }
        self.shrink_memory();
    }

    fn search_like(
        &self,
        query: &str,
        favorites_only: bool,
        offset: i64,
        limit: i64,
    ) -> Result<Vec<ClipItem>, StorageError> {
        let pattern = like_pattern(query);
        let sql = if favorites_only {
            "SELECT id, content_type, substr(text_content, 1, 2048), NULL, NULL,
                    content_hash, is_favorite, created_at, byte_size, is_sensitive
             FROM clips
             WHERE is_favorite = 1
               AND COALESCE(is_sensitive, 0) = 0
               AND (text_content LIKE ?1 ESCAPE '\\' OR ocr_text LIKE ?1 ESCAPE '\\')
             ORDER BY use_order DESC, id DESC
             LIMIT ?2 OFFSET ?3"
        } else {
            "SELECT id, content_type, substr(text_content, 1, 2048), NULL, NULL,
                    content_hash, is_favorite, created_at, byte_size, is_sensitive
             FROM clips
             WHERE COALESCE(is_sensitive, 0) = 0
               AND (text_content LIKE ?1 ESCAPE '\\' OR ocr_text LIKE ?1 ESCAPE '\\')
             ORDER BY use_order DESC, id DESC
             LIMIT ?2 OFFSET ?3"
        };

        let mut stmt = self.conn.prepare_cached(sql)?;
        let clips = stmt
            .query_map(params![pattern, limit, offset], row_to_clip)?
            .collect::<SqlResult<Vec<_>>>()?;
        Ok(clips)
    }

    /// 回收不再被任何历史条目、修订关联或 Pin 工作区引用的孤儿图片修订与根图。
    /// 必须在调用方事务内执行，并严格按外键依赖先删 `image_revisions` 再删 `image_assets`。
    pub(crate) fn gc_orphan_image_data(&self) -> Result<(), StorageError> {
        self.conn.execute_batch(
            "DELETE FROM image_revisions
              WHERE NOT EXISTS (SELECT 1 FROM clip_image_revisions WHERE revision_id = image_revisions.id)
                AND NOT EXISTS (SELECT 1 FROM pin_workspace_items WHERE revision_id = image_revisions.id);
             DELETE FROM image_assets
              WHERE NOT EXISTS (SELECT 1 FROM clips WHERE image_asset_id = image_assets.id)
                AND NOT EXISTS (SELECT 1 FROM image_revisions WHERE asset_id = image_assets.id);",
        )?;
        Ok(())
    }

    pub(crate) fn sync_clip_fts(&self, id: i64) -> Result<(), StorageError> {
        let row = self
            .conn
            .query_row(
                "SELECT text_content, ocr_text, COALESCE(is_sensitive, 0) != 0
                   FROM clips WHERE id = ?1",
                params![id],
                |row| {
                    Ok((
                        row.get::<_, Option<String>>(0)?,
                        row.get::<_, Option<String>>(1)?,
                        row.get::<_, bool>(2)?,
                    ))
                },
            )
            .optional()?;
        let Some((text_content, ocr_text, is_sensitive)) = row else {
            return Ok(());
        };
        if is_sensitive {
            self.conn
                .execute("DELETE FROM clips_fts WHERE rowid = ?1", params![id])?;
        } else if let Some(combined) =
            combined_fts_text(text_content.as_deref(), ocr_text.as_deref())
        {
            self.conn.execute(
                "INSERT OR REPLACE INTO clips_fts(rowid, text_content) VALUES (?1, ?2)",
                params![id, combined],
            )?;
        }
        Ok(())
    }

    fn fts_has_any_match(&self, fts_query: &str) -> Result<bool, StorageError> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT EXISTS(
                SELECT 1
                  FROM clips c
                  JOIN clips_fts f ON f.rowid = c.id
                 WHERE COALESCE(c.is_sensitive, 0) = 0
                   AND clips_fts MATCH ?1
             )",
        )?;
        Ok(stmt.query_row(params![fts_query], |row| row.get(0))?)
    }

    fn search_fts(
        &self,
        fts_query: &str,
        favorites_only: bool,
        offset: i64,
        limit: i64,
    ) -> Result<Vec<ClipItem>, StorageError> {
        let sql = if favorites_only {
            "SELECT id, content_type, substr(text_content, 1, 2048), NULL, NULL,
                    content_hash, is_favorite, created_at, byte_size, is_sensitive
             FROM clips
             WHERE is_favorite = 1
               AND COALESCE(is_sensitive, 0) = 0
               AND id IN (SELECT rowid FROM clips_fts WHERE clips_fts MATCH ?1)
             ORDER BY use_order DESC, id DESC
             LIMIT ?2 OFFSET ?3"
        } else {
            "SELECT id, content_type, substr(text_content, 1, 2048), NULL, NULL,
                    content_hash, is_favorite, created_at, byte_size, is_sensitive
             FROM clips
             WHERE COALESCE(is_sensitive, 0) = 0
               AND id IN (SELECT rowid FROM clips_fts WHERE clips_fts MATCH ?1)
             ORDER BY use_order DESC, id DESC
             LIMIT ?2 OFFSET ?3"
        };

        let mut stmt = self.conn.prepare_cached(sql)?;
        let clips = stmt
            .query_map(params![fts_query, limit, offset], row_to_clip)?
            .collect::<SqlResult<Vec<_>>>()?;
        Ok(clips)
    }

    fn query_clip_counts<P: rusqlite::Params>(
        &self,
        sql: &str,
        params: P,
    ) -> Result<ClipCounts, StorageError> {
        let mut stmt = self.conn.prepare_cached(sql)?;
        let (all, favorites): (i64, i64) =
            stmt.query_row(params, |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(ClipCounts {
            all: usize::try_from(all.max(0)).unwrap_or(usize::MAX),
            favorites: usize::try_from(favorites.max(0)).unwrap_or(usize::MAX),
        })
    }

    fn count_like(&self, query: &str) -> Result<ClipCounts, StorageError> {
        let pattern = like_pattern(query);
        self.query_clip_counts(
            "SELECT COUNT(*), COALESCE(SUM(CASE WHEN is_favorite = 1 THEN 1 ELSE 0 END), 0)
             FROM clips
             WHERE COALESCE(is_sensitive, 0) = 0
               AND (text_content LIKE ?1 ESCAPE '\\' OR ocr_text LIKE ?1 ESCAPE '\\')",
            params![pattern],
        )
    }

    fn count_fts(&self, fts_query: &str) -> Result<ClipCounts, StorageError> {
        self.query_clip_counts(
            "SELECT COUNT(*), COALESCE(SUM(CASE WHEN is_favorite = 1 THEN 1 ELSE 0 END), 0)
             FROM clips
             WHERE COALESCE(is_sensitive, 0) = 0
               AND id IN (SELECT rowid FROM clips_fts WHERE clips_fts MATCH ?1)",
            params![fts_query],
        )
    }

    /// 统计全部/收藏条目数量（有 query 时与 `get_clips` 保持完全一致的过滤语义）。
    pub fn count_clips(&self, query: Option<&str>) -> Result<ClipCounts, StorageError> {
        let trimmed = query.map(str::trim).unwrap_or("");
        if trimmed.is_empty() {
            return self.query_clip_counts(
                "SELECT COUNT(*), COALESCE(SUM(CASE WHEN is_favorite = 1 THEN 1 ELSE 0 END), 0) FROM clips",
                [],
            );
        }

        let sanitized = sanitize_search_query(trimmed);
        if sanitized.is_empty() {
            return Ok(ClipCounts::default());
        }

        if sanitized.chars().count() < 3 {
            return self.count_like(&sanitized);
        }

        if let Some(fts_query) = build_fts_prefix_query(&sanitized) {
            match self.count_fts(&fts_query) {
                Ok(counts) if counts.all > 0 => return Ok(counts),
                Ok(_) => return self.count_like(&sanitized),
                Err(StorageError::Database(rusqlite::Error::SqliteFailure(_, _))) => {
                    return self.count_like(&sanitized);
                }
                Err(e) => return Err(e),
            }
        }

        self.count_like(&sanitized)
    }

    /// 分页查询条目，同时返回精确的 `all`/`favorites` 数量与是否还有下一页 (`has_more`)。
    pub fn get_clips_page(
        &self,
        query: Option<&str>,
        favorites_only: bool,
        offset: i64,
        limit: i64,
    ) -> Result<ClipListPage, StorageError> {
        let (offset, limit) = clamp_pagination(offset, limit);
        let mut items = if limit == 0 {
            Vec::new()
        } else {
            self.get_clips_inner(query, favorites_only, offset, limit.saturating_add(1))?
        };
        let target = usize::try_from(limit).unwrap_or(usize::MAX);
        let has_more = items.len() > target;
        items.truncate(target);
        let counts = self.count_clips(query)?;
        Ok(ClipListPage {
            items,
            counts,
            has_more,
        })
    }

    /// 插入新条目。若 content_hash 已存在则更新 created_at 并返回该条目。
    /// 用事务包装 clips INSERT + FTS INSERT：两条语句之间失败会让 FTS 缺一行，
    /// 而 `rebuild_fts_once` 只在 schema 版本变化时跑，索引不会自己长回来，
    /// 那条剪贴板记录就永远搜不到。
    #[allow(clippy::too_many_arguments)]
    pub fn insert_clip(
        &self,
        content_type: &ContentType,
        text_content: Option<&str>,
        html_content: Option<&str>,
        image_data: Option<&[u8]>,
        content_hash: &str,
        byte_size: i64,
        is_sensitive: bool,
    ) -> Result<ClipItem, StorageError> {
        let now = now_secs();

        // unchecked_transaction 而不是 transaction()：StorageEngine 只暴露 &self，
        // 连接由宿主单线程或既有 legacy 串行边界独占，不允许并发嵌套事务。
        let tx = self.conn.unchecked_transaction()?;

        let use_order = self.next_use_order()?;

        // UPSERT：新插入或哈希重复均推进使用顺序和现有 TTL 时间
        self.conn.execute(
            "INSERT INTO clips
                (content_type, text_content, html_content, image_data, content_hash, is_favorite, created_at, byte_size, is_sensitive, use_order)
             VALUES (?1, ?2, ?3, ?4, ?5, 0, ?6, ?7, ?8, ?9)
             ON CONFLICT(content_hash) DO UPDATE SET
                created_at = excluded.created_at,
                use_order = excluded.use_order,
                is_sensitive = MAX(clips.is_sensitive, excluded.is_sensitive)",
            params![
                content_type.as_str(),
                text_content,
                html_content,
                image_data,
                content_hash,
                now,
                byte_size,
                is_sensitive as i64,
                use_order,
            ],
        )?;

        let (id, row_is_sensitive): (i64, bool) = self.conn.query_row(
            "SELECT id, COALESCE(is_sensitive, 0) != 0 FROM clips WHERE content_hash = ?1",
            params![content_hash],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        let inserted_new = self.conn.last_insert_rowid() == id;
        self.link_clip_revision_for_hash(id, content_hash)?;

        // 敏感内容不写入 FTS 索引；冲突升级为敏感时主动清理旧 FTS 行。
        if row_is_sensitive {
            self.conn
                .execute("DELETE FROM clips_fts WHERE rowid = ?1", params![id])?;
        } else if inserted_new {
            if let Some(text) = text_content {
                self.conn.execute(
                    "INSERT OR REPLACE INTO clips_fts(rowid, text_content) VALUES (?1, ?2)",
                    params![id, text],
                )?;
            }
        }

        tx.commit()?;
        // 写入调用方只需要 id/元数据；图片 BLOB 已在入参中，立即再从 SQLite 物化一份
        // 会把 watcher 的峰值内存翻倍。真正需要原图的路径显式走 get_clip_by_id/image。
        self.get_clip_detail_by_id(id)
    }

    /// 通过 id 获取单条记录
    pub fn get_clip_by_id(&self, id: i64) -> Result<ClipItem, StorageError> {
        let clip = self.conn.query_row(
            "SELECT c.id, c.content_type, c.text_content, c.html_content,
                    COALESCE(c.image_data, a.png), c.content_hash, c.is_favorite,
                    c.created_at, c.byte_size, c.is_sensitive
               FROM clips c LEFT JOIN image_assets a ON a.id = c.image_asset_id
              WHERE c.id = ?1",
            params![id],
            row_to_clip,
        )?;
        Ok(clip)
    }

    /// 预览详情只读取正文与 HTML；即使误传图片 id，也不把 BLOB 物化进 Rust/IPC。
    pub fn get_clip_detail_by_id(&self, id: i64) -> Result<ClipItem, StorageError> {
        Ok(self.conn.query_row(
            "SELECT id, content_type, text_content, html_content, NULL,
                    content_hash, is_favorite, created_at, byte_size, is_sensitive
               FROM clips WHERE id = ?1",
            params![id],
            row_to_clip,
        )?)
    }

    fn get_clip_list_item_by_id(&self, id: i64) -> Result<ClipItem, StorageError> {
        Ok(self.conn.query_row(
            "SELECT id, content_type, substr(text_content, 1, 2048), NULL, NULL,
                    content_hash, is_favorite, created_at, byte_size, is_sensitive
               FROM clips WHERE id = ?1",
            params![id],
            row_to_clip,
        )?)
    }

    /// 更新指定条目的 created_at 为当前时间（用于 select_clip 置顶），并返回更新后的条目
    pub fn touch_clip(&self, id: i64) -> Result<ClipItem, StorageError> {
        let now = now_secs();
        let tx = self.conn.unchecked_transaction()?;
        let use_order = self.next_use_order()?;
        self.conn.execute(
            "UPDATE clips SET created_at = ?1, use_order = ?3 WHERE id = ?2",
            params![now, id, use_order],
        )?;
        let clip = self.get_clip_list_item_by_id(id)?;
        tx.commit()?;
        Ok(clip)
    }

    /// 通过 id 获取图片二进制数据（仅 image 类型有值）
    pub fn get_clip_image(&self, id: i64) -> Result<Option<Vec<u8>>, StorageError> {
        let result = self.conn.query_row(
            "SELECT COALESCE(c.image_data, a.png)
               FROM clips c LEFT JOIN image_assets a ON a.id = c.image_asset_id
              WHERE c.id = ?1",
            params![id],
            |row| row.get(0),
        );
        match result {
            Ok(data) => Ok(data),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(StorageError::Database(e)),
        }
    }

    /// 托盘打开动作启动器时使用当前使用顺序里的最新图片；只返回数字主键，图片仍由后续
    /// 有界快照查询读取，避免列表查询或 IPC 意外物化 BLOB。
    pub fn get_latest_image_id(&self) -> Result<Option<i64>, StorageError> {
        Ok(self
            .conn
            .query_row(
                "SELECT id FROM clips
                  WHERE content_type = 'image'
                  ORDER BY use_order DESC, id DESC
                  LIMIT 1",
                [],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// 全局贴图快捷键（如 Ctrl+2）在未聚焦列表项时选取最新的非敏感条目；跳过敏感记录以防泄密。
    pub fn get_latest_pinnable_clip_id(&self) -> Result<Option<i64>, StorageError> {
        Ok(self
            .conn
            .query_row(
                "SELECT id FROM clips
                  WHERE is_sensitive = 0
                    AND content_type IN ('text', 'html', 'image')
                  ORDER BY use_order DESC, id DESC
                  LIMIT 1",
                [],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// 一次查询读取识别需要的图片状态。不能先取完整 `ClipItem`：SQLite BLOB 一旦交给
    /// rusqlite 就已经分配了 `Vec`，之后再检查上限为时已晚。
    pub fn get_bounded_image_for_code_scan(
        &self,
        id: i64,
        byte_limit: usize,
    ) -> Result<BoundedImageData, StorageError> {
        let byte_limit = i64::try_from(byte_limit)
            .map_err(|error| StorageError::Io(std::io::Error::other(error)))?;
        let row = self
            .conn
            .query_row(
                "SELECT c.content_type,
                        length(COALESCE(c.image_data, a.png)),
                        CASE
                            WHEN COALESCE(c.image_data, a.png) IS NOT NULL
                                 AND length(COALESCE(c.image_data, a.png)) <= ?1
                            THEN COALESCE(c.image_data, a.png)
                            ELSE NULL
                        END
                   FROM clips c LEFT JOIN image_assets a ON a.id = c.image_asset_id
                  WHERE c.id = ?2",
                params![byte_limit, id],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, Option<i64>>(1)?,
                        row.get::<_, Option<Vec<u8>>>(2)?,
                    ))
                },
            )
            .optional()?;
        let Some((content_type, length, bytes)) = row else {
            return Ok(BoundedImageData::ClipNotFound);
        };
        if content_type != ContentType::Image.as_str() {
            return Ok(BoundedImageData::NotImage);
        }
        match (length, bytes) {
            (None, _) => Ok(BoundedImageData::Missing),
            (Some(_), Some(bytes)) => Ok(BoundedImageData::Bytes(bytes)),
            // 正常 SQLite BLOB 在长度不超过 CASE 参数时必定返回 bytes；剩余的 NULL
            // 只能是 CASE 为保护上限刻意留下的结果。
            (Some(_), None) => Ok(BoundedImageData::TooLarge),
        }
    }

    /// 快照元数据与受限图片在同一查询中读取，避免删除/敏感标记与 BLOB 身份错配。
    pub fn get_bounded_image_snapshot(
        &self,
        id: i64,
        byte_limit: usize,
    ) -> Result<Option<BoundedImageSnapshot>, StorageError> {
        let limit = i64::try_from(byte_limit)
            .map_err(|error| StorageError::Io(std::io::Error::other(error)))?;
        let row = self
            .conn
            .query_row(
                "SELECT c.content_type, c.content_hash, c.is_sensitive,
                        length(COALESCE(c.image_data, a.png)),
                        CASE WHEN length(COALESCE(c.image_data, a.png)) <= ?1
                             THEN COALESCE(c.image_data, a.png) ELSE NULL END
                   FROM clips c LEFT JOIN image_assets a ON a.id = c.image_asset_id
                  WHERE c.id = ?2",
                params![limit, id],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, bool>(2)?,
                        row.get::<_, Option<i64>>(3)?,
                        row.get::<_, Option<Vec<u8>>>(4)?,
                    ))
                },
            )
            .optional()?;
        Ok(row.map(
            |(kind, content_hash, is_sensitive, length, bytes)| BoundedImageSnapshot {
                content_hash,
                is_sensitive,
                image: if kind != "image" {
                    BoundedImageData::NotImage
                } else {
                    match (length, bytes) {
                        (None, _) => BoundedImageData::Missing,
                        (_, Some(bytes)) => BoundedImageData::Bytes(bytes),
                        _ => BoundedImageData::TooLarge,
                    }
                },
            },
        ))
    }

    /// 旧快照开始联网前复核同一内容的当前敏感标记；删除原条目不影响快照自身保护。
    pub fn is_hash_sensitive(&self, hash: &str) -> Result<bool, StorageError> {
        Ok(self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM clips WHERE content_hash = ?1 AND is_sensitive = 1)",
            [hash],
            |row| row.get(0),
        )?)
    }

    /// 读取缓存的 OCR 文字
    pub fn get_ocr_text(&self, id: i64) -> Result<Option<String>, StorageError> {
        let result = self.conn.query_row(
            "SELECT ocr_text FROM clips WHERE id = ?1",
            params![id],
            |row| row.get(0),
        );
        match result {
            Ok(text) => Ok(text),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(StorageError::Database(e)),
        }
    }

    /// 保存 OCR 识别结果：事务内复检敏感性（只升不降），同步或移除单列 FTS 索引。
    pub fn set_ocr_text(&self, id: i64, text: &str) -> Result<(), StorageError> {
        let ocr_sensitive = clippy_core::clipboard::is_sensitive_text(text);
        let tx = self.conn.unchecked_transaction()?;
        let changed = self.conn.execute(
            "UPDATE clips
                SET ocr_text = ?1,
                    is_sensitive = CASE WHEN ?2 THEN 1 ELSE is_sensitive END
              WHERE id = ?3",
            params![text, ocr_sensitive, id],
        )?;
        if changed == 1 {
            self.sync_clip_fts(id)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// 查询条目列表。有 query 时走 FTS 全文搜索，否则按时间倒序。
    pub fn get_clips(
        &self,
        query: Option<&str>,
        favorites_only: bool,
        offset: i64,
        limit: i64,
    ) -> Result<Vec<ClipItem>, StorageError> {
        let (offset, limit) = clamp_pagination(offset, limit);
        self.get_clips_inner(query, favorites_only, offset, limit)
    }

    fn get_clips_inner(
        &self,
        query: Option<&str>,
        favorites_only: bool,
        offset: i64,
        limit: i64,
    ) -> Result<Vec<ClipItem>, StorageError> {
        let trimmed = query.map(str::trim).unwrap_or("");

        if !trimmed.is_empty() {
            let sanitized = sanitize_search_query(trimmed);
            if sanitized.is_empty() {
                return Ok(Vec::new());
            }

            if sanitized.chars().count() < 3 {
                return self.search_like(&sanitized, favorites_only, offset, limit);
            }

            if let Some(fts_query) = build_fts_prefix_query(&sanitized) {
                match self.search_fts(&fts_query, favorites_only, offset, limit) {
                    Ok(clips) if !clips.is_empty() => return Ok(clips),
                    Ok(clips) => match self.fts_has_any_match(&fts_query) {
                        Ok(true) => return Ok(clips),
                        Ok(false)
                        | Err(StorageError::Database(rusqlite::Error::SqliteFailure(_, _))) => {
                            return self.search_like(&sanitized, favorites_only, offset, limit);
                        }
                        Err(e) => return Err(e),
                    },
                    Err(StorageError::Database(rusqlite::Error::SqliteFailure(_, _))) => {
                        return self.search_like(&sanitized, favorites_only, offset, limit);
                    }
                    Err(e) => return Err(e),
                }
            }

            return self.search_like(&sanitized, favorites_only, offset, limit);
        }

        // 普通查询路径
        let sql = if favorites_only {
            "SELECT id, content_type, substr(text_content, 1, 2048), NULL, NULL,
                    content_hash, is_favorite, created_at, byte_size, is_sensitive
             FROM clips
             WHERE is_favorite = 1
             ORDER BY use_order DESC, id DESC
             LIMIT ?1 OFFSET ?2"
        } else {
            "SELECT id, content_type, substr(text_content, 1, 2048), NULL, NULL,
                    content_hash, is_favorite, created_at, byte_size, is_sensitive
             FROM clips
             ORDER BY use_order DESC, id DESC
             LIMIT ?1 OFFSET ?2"
        };

        let mut stmt = self.conn.prepare_cached(sql)?;
        let clips = stmt
            .query_map(params![limit, offset], row_to_clip)?
            .collect::<SqlResult<Vec<_>>>()?;
        Ok(clips)
    }

    /// 删除指定条目（先清理 FTS 索引，再删主表、再删译文）。
    ///
    /// 条目不存在时直接返回 Ok 而非静默执行无效操作。
    /// 三条 DELETE 必须同生共死：中途失败要么留下搜得到的幽灵 FTS 行，
    /// 要么把译文留在 translation_history 里——"删条目会一并删掉它的译文"
    /// 是对用户承诺的隐私不变量，不能因为一次 SQLite 出错就破功。
    pub fn delete_clip(&self, id: i64) -> Result<(), StorageError> {
        let tx = self.conn.unchecked_transaction()?;

        // 先确认条目存在
        let exists: bool = self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM clips WHERE id = ?1)",
            params![id],
            |row| row.get(0),
        )?;
        if !exists {
            return Ok(());
        }

        // 从 FTS 删除（敏感条目不在 FTS 中时同样安全幂等）
        self.conn
            .execute("DELETE FROM clips_fts WHERE rowid = ?1", params![id])?;

        // 删除主表记录
        self.conn
            .execute("DELETE FROM clips WHERE id = ?1", params![id])?;
        // 条目的译文同样是它的内容，一并删除。
        self.conn.execute(
            "DELETE FROM translation_history WHERE clip_id = ?1",
            params![id],
        )?;
        self.gc_orphan_image_data()?;
        tx.commit()?;
        self.reclaim_freelist(Some(INCREMENTAL_VACUUM_BATCH_PAGES), false);
        Ok(())
    }

    /// 切换收藏状态，返回新状态
    pub fn toggle_favorite(&self, id: i64) -> Result<bool, StorageError> {
        self.conn.execute(
            "UPDATE clips SET is_favorite = CASE WHEN is_favorite = 0 THEN 1 ELSE 0 END WHERE id = ?1",
            params![id],
        )?;
        let new_val: i64 = self.conn.query_row(
            "SELECT is_favorite FROM clips WHERE id = ?1",
            params![id],
            |row| row.get(0),
        )?;
        Ok(new_val != 0)
    }

    /// 清空历史（保留收藏），重建 FTS 索引
    pub fn clear_history(&self) -> Result<(), StorageError> {
        let tx = self.conn.unchecked_transaction()?;
        self.conn
            .execute("DELETE FROM clips WHERE is_favorite = 0", [])?;
        // 重建独立 FTS 虚拟表（仅保留非敏感条目）
        rebuild_fts_index(&tx)?;
        self.purge_orphan_translations()?;
        self.gc_orphan_image_data()?;
        tx.commit()?;
        self.reclaim_freelist(None, true);
        Ok(())
    }
}

fn rebuild_fts_index(conn: &Connection) -> Result<(), StorageError> {
    conn.execute("DELETE FROM clips_fts", [])?;
    conn.execute(
        "INSERT INTO clips_fts(rowid, text_content)
         SELECT id,
                CASE
                  WHEN COALESCE(ocr_text, '') = '' THEN COALESCE(text_content, '')
                  WHEN COALESCE(text_content, '') = '' THEN ocr_text
                  ELSE text_content || char(10) || ocr_text
                END
           FROM clips
          WHERE COALESCE(is_sensitive, 0) = 0
            AND (text_content IS NOT NULL OR ocr_text IS NOT NULL)",
        [],
    )?;
    Ok(())
}

/// 将 rusqlite 行映射到 ClipItem（供多处复用）
fn row_to_clip(row: &rusqlite::Row<'_>) -> rusqlite::Result<ClipItem> {
    let content_type_str: String = row.get(1)?;
    let content_type = ContentType::from_str(&content_type_str).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(
            1,
            rusqlite::types::Type::Text,
            Box::new(StringError(e)),
        )
    })?;

    Ok(ClipItem {
        id: row.get(0)?,
        content_type,
        text_content: row.get(2)?,
        html_content: row.get(3)?,
        image_data: row.get(4)?,
        content_hash: row.get(5)?,
        is_favorite: {
            let v: i64 = row.get(6)?;
            v != 0
        },
        created_at: row.get(7)?,
        byte_size: row.get(8)?,
        is_sensitive: {
            let v: i64 = row.get(9).unwrap_or(0);
            v != 0
        },
    })
}

/// 用于将 String 错误包装成 rusqlite::Error 所需的 Box<dyn std::error::Error>
#[derive(Debug)]
struct StringError(String);

impl std::fmt::Display for StringError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for StringError {}

#[cfg(test)]
mod tests;
