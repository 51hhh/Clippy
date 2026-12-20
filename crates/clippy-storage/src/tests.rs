use super::url_cache::{MAX_URL_META_ENTRIES, URL_META_TTL_SECS};
use super::*;
use clippy_core::models::UrlMeta;
use std::time::Duration;

/// 构造一条文本类型的测试 ClipItem 插入参数。
fn insert_text(engine: &StorageEngine, text: &str, hash: &str) -> ClipItem {
    engine
        .insert_clip(
            &ContentType::Text,
            Some(text),
            None,
            None,
            hash,
            text.len() as i64,
            false,
        )
        .expect("插入失败")
}

fn insert_image(engine: &StorageEngine, hash: &str) -> ClipItem {
    engine
        .insert_clip(
            &ContentType::Image,
            None,
            None,
            Some(&[137, 80, 78, 71]),
            hash,
            4,
            false,
        )
        .expect("插入图片失败")
}

#[test]
fn bounded_code_scan_image_query_keeps_oversized_blob_out_of_rust_memory() {
    let engine = StorageEngine::new_in_memory().unwrap();
    // byte_size 刻意伪造为 1；识别读取必须只信任 SQLite BLOB 的真实 length()。
    engine
        .conn
        .execute(
            "INSERT INTO clips
                (content_type, text_content, html_content, image_data, content_hash,
                 is_favorite, created_at, byte_size, is_sensitive)
             VALUES ('image', NULL, NULL, zeroblob(128), 'bounded-image-blob', 0, 0, 1, 0)",
            [],
        )
        .unwrap();
    let id = engine.conn.last_insert_rowid();

    // SQL 的 CASE 分支返回 NULL，而不是把 zeroblob(128) materialize 成 Vec<u8>。
    assert_eq!(
        engine.get_bounded_image_for_code_scan(id, 16).unwrap(),
        BoundedImageData::TooLarge
    );
    assert_eq!(
        engine.get_bounded_image_for_code_scan(id, 128).unwrap(),
        BoundedImageData::Bytes(vec![0; 128])
    );
}

#[test]
fn test_insert_and_query() {
    let engine = StorageEngine::new_in_memory().unwrap();
    insert_text(&engine, "hello world", "hash_hw");

    let clips = engine.get_clips(None, false, 0, 10).unwrap();
    assert_eq!(clips.len(), 1);
    assert_eq!(clips[0].text_content.as_deref(), Some("hello world"));
    assert_eq!(clips[0].content_hash, "hash_hw");
    assert!(!clips[0].is_favorite);
}

#[test]
fn latest_image_id_uses_use_order_and_ignores_newer_text() {
    let engine = StorageEngine::new_in_memory().unwrap();
    let first = insert_image(&engine, "image-first");
    let second = insert_image(&engine, "image-second");
    insert_text(&engine, "newer text", "text-newer");
    assert_eq!(engine.get_latest_image_id().unwrap(), Some(second.id));

    engine.touch_clip(first.id).unwrap();
    assert_eq!(engine.get_latest_image_id().unwrap(), Some(first.id));
}

#[test]
fn test_dedup_updates_timestamp() {
    let engine = StorageEngine::new_in_memory().unwrap();
    let clip1 = insert_text(&engine, "same content", "hash_same");
    let ts1 = clip1.created_at;
    std::thread::sleep(Duration::from_secs(1));
    let clip2 = insert_text(&engine, "same content", "hash_same");
    let ts2 = clip2.created_at;

    let clips = engine.get_clips(None, false, 0, 10).unwrap();
    assert_eq!(clips.len(), 1, "重复内容不应产生多条记录");
    assert!(ts2 > ts1, "重复插入应更新 created_at");
}

#[test]
fn duplicate_content_can_only_upgrade_the_sensitive_flag() {
    let engine = StorageEngine::new_in_memory().unwrap();
    let insert = |is_sensitive| {
        engine
            .insert_clip(
                &ContentType::Text,
                Some("same secret"),
                None,
                None,
                "sensitive-upgrade",
                11,
                is_sensitive,
            )
            .unwrap()
    };

    assert!(!insert(false).is_sensitive);
    assert!(insert(true).is_sensitive);
    assert!(insert(false).is_sensitive, "重复写入不能把敏感标记降级");
}

#[test]
fn list_queries_return_a_bounded_unicode_summary_but_detail_stays_complete() {
    let engine = StorageEngine::new_in_memory().unwrap();
    let text = format!("{}尾", "界".repeat(ClipItem::LIST_TEXT_MAX_CHARS));
    let inserted = insert_text(&engine, &text, "large-list-summary");

    let listed = engine.get_clips(None, false, 0, 10).unwrap().pop().unwrap();
    assert_eq!(
        listed.text_content.as_deref().unwrap().chars().count(),
        ClipItem::LIST_TEXT_MAX_CHARS
    );
    assert!(listed.html_content.is_none());
    assert!(listed.image_data.is_none());
    assert_eq!(
        engine
            .get_clip_by_id(inserted.id)
            .unwrap()
            .text_content
            .as_deref(),
        Some(text.as_str())
    );
}

#[test]
fn detail_query_never_materializes_image_bytes() {
    let engine = StorageEngine::new_in_memory().unwrap();
    let image = insert_image(&engine, "detail-without-image");
    assert!(
        image.image_data.is_none(),
        "插入结果不得为了返回值重新物化图片 BLOB"
    );
    let detail = engine.get_clip_detail_by_id(image.id).unwrap();
    assert_eq!(detail.content_type, ContentType::Image);
    assert!(detail.image_data.is_none());

    let touched = engine.touch_clip(image.id).unwrap();
    assert!(touched.image_data.is_none(), "touch 事件应只返回列表投影");
    assert_eq!(
        engine.get_clip_image(image.id).unwrap(),
        Some(vec![137, 80, 78, 71]),
        "按需图片接口仍须返回完整字节"
    );
}

#[test]
fn test_search_matches_full_words_and_prefixes() {
    let engine = StorageEngine::new_in_memory().unwrap();
    insert_text(&engine, "apple pie recipe", "hash_apple");
    insert_text(&engine, "banana smoothie drink", "hash_banana");

    let results = engine.get_clips(Some("apple"), false, 0, 10).unwrap();
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].content_hash, "hash_apple");

    let prefix_results = engine.get_clips(Some("app"), false, 0, 10).unwrap();
    assert_eq!(prefix_results.len(), 1);
    assert_eq!(prefix_results[0].content_hash, "hash_apple");
}

#[test]
fn test_search_short_input_matches_substrings() {
    let engine = StorageEngine::new_in_memory().unwrap();
    insert_text(&engine, "apple pie recipe", "hash_apple");
    insert_text(&engine, "happy path", "hash_happy");

    let results = engine.get_clips(Some("p"), false, 0, 10).unwrap();
    assert_eq!(results.len(), 2);
    assert!(results.iter().any(|clip| clip.content_hash == "hash_apple"));
    assert!(results.iter().any(|clip| clip.content_hash == "hash_happy"));
}

#[test]
fn test_search_matches_chinese_text() {
    let engine = StorageEngine::new_in_memory().unwrap();
    insert_text(&engine, "这是一个剪贴板历史", "hash_cn");
    insert_text(&engine, "plain english", "hash_en");

    let results = engine.get_clips(Some("剪"), false, 0, 10).unwrap();
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].content_hash, "hash_cn");
}

#[test]
fn test_search_matches_ocr_text() {
    let engine = StorageEngine::new_in_memory().unwrap();
    let clip = insert_image(&engine, "hash_image");
    engine.set_ocr_text(clip.id, "Invoice Total 42").unwrap();

    let results = engine.get_clips(Some("Invoice"), false, 0, 10).unwrap();
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].content_hash, "hash_image");
}

#[test]
fn test_search_special_characters_are_literal() {
    let engine = StorageEngine::new_in_memory().unwrap();
    insert_text(&engine, "discount is 100%", "hash_percent");
    insert_text(&engine, "discount is 1000", "hash_plain");
    insert_text(&engine, "file_name", "hash_underscore");
    insert_text(&engine, "file-name", "hash_dash");

    let percent_results = engine.get_clips(Some("100%"), false, 0, 10).unwrap();
    assert_eq!(percent_results.len(), 1);
    assert_eq!(percent_results[0].content_hash, "hash_percent");

    let underscore_results = engine.get_clips(Some("file_"), false, 0, 10).unwrap();
    assert_eq!(underscore_results.len(), 1);
    assert_eq!(underscore_results[0].content_hash, "hash_underscore");
}

#[test]
fn test_search_respects_favorites_filter() {
    let engine = StorageEngine::new_in_memory().unwrap();
    let favorite = insert_text(&engine, "apple favorite", "hash_fav");
    insert_text(&engine, "apple normal", "hash_normal");
    engine.toggle_favorite(favorite.id).unwrap();

    let results = engine.get_clips(Some("apple"), true, 0, 10).unwrap();
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].content_hash, "hash_fav");
    assert!(results[0].is_favorite);
}

#[test]
fn test_rebuild_fts_once_repairs_missing_index() {
    let engine = StorageEngine::new_in_memory().unwrap();
    insert_text(&engine, "apple pie recipe", "hash_apple");
    engine.conn.execute("DELETE FROM clips_fts", []).unwrap();

    let before: i64 = engine
        .conn
        .query_row(
            "SELECT COUNT(*) FROM clips_fts WHERE clips_fts MATCH 'apple'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(before, 0);

    engine.rebuild_fts_once("test_rebuild").unwrap();

    let after: i64 = engine
        .conn
        .query_row(
            "SELECT COUNT(*) FROM clips_fts WHERE clips_fts MATCH 'apple'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(after, 1);
}

#[test]
fn test_touch_clip_updates_timestamp() {
    let engine = StorageEngine::new_in_memory().unwrap();
    let clip = insert_text(&engine, "touch test", "hash_touch");
    let ts1 = clip.created_at;
    std::thread::sleep(Duration::from_secs(1));

    let updated = engine.touch_clip(clip.id).unwrap();
    assert!(updated.created_at > ts1, "touch_clip 应更新 created_at");
    assert_eq!(updated.id, clip.id);
    assert_eq!(updated.content_hash, "hash_touch");
}

#[test]
fn test_delete_clip() {
    let engine = StorageEngine::new_in_memory().unwrap();
    let clip = insert_text(&engine, "to be deleted", "hash_del");
    engine.delete_clip(clip.id).unwrap();

    let clips = engine.get_clips(None, false, 0, 10).unwrap();
    assert!(clips.is_empty(), "删除后列表应为空");
}

#[test]
fn test_toggle_favorite() {
    let engine = StorageEngine::new_in_memory().unwrap();
    let clip = insert_text(&engine, "toggle me", "hash_toggle");
    assert!(!clip.is_favorite);

    let new_state = engine.toggle_favorite(clip.id).unwrap();
    assert!(new_state, "第一次 toggle 应变为 true");
    let new_state2 = engine.toggle_favorite(clip.id).unwrap();
    assert!(!new_state2, "第二次 toggle 应变为 false");
}

#[test]
fn test_cleanup_preserves_favorites() {
    let engine = StorageEngine::new_in_memory().unwrap();
    let clips: Vec<ClipItem> = (1..=5)
        .map(|i| {
            if i > 1 {
                std::thread::sleep(Duration::from_millis(10));
            }
            insert_text(&engine, &format!("item {}", i), &format!("hash_{}", i))
        })
        .collect();
    engine.toggle_favorite(clips[2].id).unwrap();

    let removed = engine.cleanup_old_entries(2).unwrap();
    assert_eq!(removed.len(), 2, "应删除 2 条最旧的非收藏");
    let remaining = engine.get_clips(None, false, 0, 10).unwrap();
    assert_eq!(remaining.len(), 3, "应剩余 3 条（1 收藏 + 2 非收藏）");
    let fav_clip = engine.get_clip_by_id(clips[2].id).unwrap();
    assert!(fav_clip.is_favorite, "收藏条目不应被 cleanup 删除");
}

#[test]
fn test_clear_history_preserves_favorites() {
    let engine = StorageEngine::new_in_memory().unwrap();
    let c1 = insert_text(&engine, "普通条目 1", "hash_c1");
    let c2 = insert_text(&engine, "普通条目 2", "hash_c2");
    let c3 = insert_text(&engine, "收藏条目", "hash_c3");
    engine.toggle_favorite(c3.id).unwrap();

    engine.clear_history().unwrap();

    let remaining = engine.get_clips(None, false, 0, 10).unwrap();
    assert_eq!(remaining.len(), 1, "clear_history 后只剩收藏");
    assert_eq!(remaining[0].id, c3.id, "剩余条目应为收藏的那条");
    assert!(engine.get_clip_by_id(c1.id).is_err());
    assert!(engine.get_clip_by_id(c2.id).is_err());
}

fn hash_bytes(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(bytes))
}

fn register_test_revision(
    engine: &StorageEngine,
    source: &[u8],
    root_clip_id: Option<i64>,
    brightness: i32,
    rendered: &[u8],
) -> Result<i64, StorageError> {
    let annotations = "[]";
    let adjustments = serde_json::json!({ "brightness": brightness }).to_string();
    let document_hash = hash_bytes(format!("{annotations}\n{adjustments}").as_bytes());
    engine.register_image_revision(ImageRevisionWrite {
        source_png: source,
        source_hash: &hash_bytes(source),
        source_width: 2,
        source_height: 1,
        renderer_version: 2,
        annotations_json: annotations,
        adjustments_json: &adjustments,
        document_hash: &document_hash,
        rendered_hash: &hash_bytes(rendered),
        root_clip_id,
    })
}

#[test]
fn image_revisions_share_one_root_and_survive_history_cleanup() {
    let engine = StorageEngine::new_in_memory().unwrap();
    let source = b"source-png".to_vec();
    let source_hash = hash_bytes(&source);
    let root = engine
        .insert_clip(
            &ContentType::Image,
            None,
            None,
            Some(&source),
            &source_hash,
            source.len() as i64,
            false,
        )
        .unwrap();

    let first_render = b"first-render".to_vec();
    let first_revision =
        register_test_revision(&engine, &source, Some(root.id), 10, &first_render).unwrap();
    let (blob_was_moved, asset_id): (bool, i64) = engine
        .conn
        .query_row(
            "SELECT image_data IS NULL, image_asset_id FROM clips WHERE id = ?1",
            params![root.id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert!(blob_was_moved);
    assert!(asset_id > 0);
    assert_eq!(
        engine.get_clip_image(root.id).unwrap(),
        Some(source.clone())
    );
    assert_eq!(
        engine
            .get_bounded_image_for_code_scan(root.id, source.len())
            .unwrap(),
        BoundedImageData::Bytes(source.clone())
    );

    let first_hash = hash_bytes(&first_render);
    let first_clip = engine
        .insert_clip(
            &ContentType::Image,
            None,
            None,
            Some(&first_render),
            &first_hash,
            first_render.len() as i64,
            false,
        )
        .unwrap();
    let restored = engine
        .get_image_revision_for_clip(first_clip.id)
        .unwrap()
        .unwrap();
    assert_eq!(restored.source_png, source);
    assert_eq!(restored.adjustments["brightness"], 10);

    let second_render = b"second-render".to_vec();
    let second_revision =
        register_test_revision(&engine, &restored.source_png, None, -20, &second_render).unwrap();
    assert_ne!(first_revision, second_revision);
    let second_hash = hash_bytes(&second_render);
    let second_clip = engine
        .insert_clip(
            &ContentType::Image,
            None,
            None,
            Some(&second_render),
            &second_hash,
            second_render.len() as i64,
            false,
        )
        .unwrap();
    assert_eq!(
        engine
            .get_image_revision_for_clip(second_clip.id)
            .unwrap()
            .unwrap()
            .adjustments["brightness"],
        -20
    );
    assert_eq!(
        engine
            .conn
            .query_row("SELECT COUNT(*) FROM image_assets", [], |row| row
                .get::<_, i64>(0))
            .unwrap(),
        1
    );

    let duplicate =
        register_test_revision(&engine, &restored.source_png, None, -20, &second_render).unwrap();
    assert_eq!(duplicate, second_revision);
    assert!(register_test_revision(
        &engine,
        &restored.source_png,
        None,
        -20,
        b"inconsistent-render"
    )
    .is_err());

    engine
        .conn
        .execute_batch(
            "CREATE TEMP TRIGGER fail_new_revision
             BEFORE INSERT ON image_revisions
             BEGIN SELECT RAISE(ABORT, 'fixture revision failure'); END;",
        )
        .unwrap();
    assert!(register_test_revision(&engine, b"other-source", None, 5, b"other-render").is_err());
    engine
        .conn
        .execute_batch("DROP TRIGGER fail_new_revision")
        .unwrap();
    assert_eq!(
        engine
            .conn
            .query_row("SELECT COUNT(*) FROM image_assets", [], |row| row
                .get::<_, i64>(0))
            .unwrap(),
        1,
        "修订事务失败不能留下孤儿根资产"
    );

    // 被 Pin 工作区引用的修订在清空历史后保留，无任何引用的孤儿修订应被 GC 回收。
    engine
        .upsert_pin_workspace_item(PinWorkspaceItemWrite {
            id: None,
            group_id: None,
            revision_id: Some(first_revision),
            content_type: ContentType::Image,
            text_content: None,
            html_content: None,
            content_hash: &first_hash,
            content_width: 2.0,
            content_height: 1.0,
            scale: 1.0,
            opacity: 1.0,
            locked: false,
            above: false,
            placement: None,
        })
        .unwrap();

    engine.clear_history().unwrap();
    assert!(engine.get_clip_by_id(root.id).is_err());
    assert!(engine.get_clip_by_id(first_clip.id).is_err());
    assert!(engine.get_clip_by_id(second_clip.id).is_err());
    assert_eq!(
        engine
            .get_image_revision_by_rendered_hash(&first_hash)
            .unwrap()
            .unwrap()
            .source_png,
        restored.source_png
    );
    assert!(
        engine
            .get_image_revision_by_rendered_hash(&second_hash)
            .unwrap()
            .is_none(),
        "未被引用的孤儿修订应在 clear_history 中回收"
    );
}

#[test]
fn image_revision_links_survive_database_reopen() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("revision.sqlite");
    let source = b"persistent-source".to_vec();
    let rendered = b"persistent-render".to_vec();
    let rendered_hash = hash_bytes(&rendered);
    let clip_id = {
        let engine = StorageEngine::new(&path).unwrap();
        register_test_revision(&engine, &source, None, 25, &rendered).unwrap();
        engine
            .insert_clip(
                &ContentType::Image,
                None,
                None,
                Some(&rendered),
                &rendered_hash,
                rendered.len() as i64,
                false,
            )
            .unwrap()
            .id
    };
    let reopened = StorageEngine::new(&path).unwrap();
    let revision = reopened
        .get_image_revision_for_clip(clip_id)
        .unwrap()
        .unwrap();
    assert_eq!(revision.source_png, source);
    assert_eq!(revision.adjustments["brightness"], 25);
}

#[test]
fn image_revision_schema_migrates_an_existing_database() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("legacy.sqlite");
    {
        let connection = Connection::open(&path).unwrap();
        connection
            .execute_batch(
                "CREATE TABLE clips (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    content_type TEXT NOT NULL,
                    text_content TEXT,
                    html_content TEXT,
                    image_data BLOB,
                    content_hash TEXT NOT NULL UNIQUE,
                    is_favorite INTEGER DEFAULT 0,
                    created_at INTEGER NOT NULL,
                    byte_size INTEGER NOT NULL
                );",
            )
            .unwrap();
    }
    let engine = StorageEngine::new(&path).unwrap();
    let has_asset_column: bool = engine
        .conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('clips') WHERE name='image_asset_id')",
            [],
            |row| row.get(0),
        )
        .unwrap();
    let foreign_keys: bool = engine
        .conn
        .query_row("PRAGMA foreign_keys", [], |row| row.get(0))
        .unwrap();
    assert!(has_asset_column);
    assert!(foreign_keys);
    for table in ["image_assets", "image_revisions", "clip_image_revisions"] {
        let exists: bool = engine
            .conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
                params![table],
                |row| row.get(0),
            )
            .unwrap();
        assert!(exists, "缺少迁移表 {table}");
    }
}

fn translation_of<'a>(
    clip_id: Option<i64>,
    provider: &'a str,
    translated: &'a str,
) -> NewTranslation<'a> {
    NewTranslation {
        clip_id,
        provider,
        source_language: "en",
        target_language: "zh",
        source_text: "hello world",
        translated_text: translated,
    }
}

#[test]
fn translation_history_keeps_one_row_per_service_and_target() {
    let engine = StorageEngine::new_in_memory().unwrap();
    let clip = insert_text(&engine, "hello world", "hash_translated");

    engine
        .record_translation(&translation_of(Some(clip.id), "deepl", "你好世界"))
        .unwrap();
    // 同一条目、同一服务、同一目标语言重复翻译只更新那一条记录。
    engine
        .record_translation(&translation_of(Some(clip.id), "deepl", "你好，世界"))
        .unwrap();
    engine
        .record_translation(&translation_of(Some(clip.id), "google", "你好 世界"))
        .unwrap();
    // 目标语言不同即另一条记录。
    engine
        .record_translation(&NewTranslation {
            target_language: "ja",
            ..translation_of(Some(clip.id), "deepl", "こんにちは")
        })
        .unwrap();
    // 不来自剪贴板条目的翻译同样入库，clip_id 存 0。
    engine
        .record_translation(&translation_of(None, "deepl", "选区译文"))
        .unwrap();

    let entries = engine.translation_history(Some(clip.id), 50).unwrap();
    assert_eq!(entries.len(), 3);
    let deepl_zh = entries
        .iter()
        .find(|entry| entry.provider == "deepl" && entry.target_language == "zh")
        .unwrap();
    assert_eq!(deepl_zh.translated_text, "你好，世界");
    assert_eq!(deepl_zh.source_text, "hello world");

    let all = engine.translation_history(None, 50).unwrap();
    assert_eq!(all.len(), 4);
    assert!(all.iter().any(|entry| entry.clip_id == 0));
}

#[test]
fn deleting_a_clip_also_deletes_its_translations() {
    let engine = StorageEngine::new_in_memory().unwrap();
    let clip = insert_text(&engine, "hello world", "hash_deleted");
    engine
        .record_translation(&translation_of(Some(clip.id), "deepl", "你好世界"))
        .unwrap();
    engine
        .record_translation(&translation_of(None, "deepl", "选区译文"))
        .unwrap();

    engine.delete_clip(clip.id).unwrap();
    let remaining = engine.translation_history(None, 50).unwrap();
    // 条目的译文随条目一起消失，与条目无关的记录保留。
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].clip_id, 0);

    engine.clear_translation_history().unwrap();
    assert!(engine.translation_history(None, 50).unwrap().is_empty());
}

#[test]
fn clearing_clip_history_removes_the_translations_it_leaves_behind() {
    let engine = StorageEngine::new_in_memory().unwrap();
    let plain = insert_text(&engine, "hello world", "hash_plain");
    let favorite = insert_text(&engine, "favorite text", "hash_favorite");
    engine.toggle_favorite(favorite.id).unwrap();
    engine
        .record_translation(&translation_of(Some(plain.id), "deepl", "你好世界"))
        .unwrap();
    engine
        .record_translation(&translation_of(Some(favorite.id), "deepl", "收藏译文"))
        .unwrap();

    engine.clear_history().unwrap();

    let remaining = engine.translation_history(None, 50).unwrap();
    // 收藏条目不会被清理，它的译文也应该留着。
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].clip_id, favorite.id);
}

#[cfg(unix)]
#[test]
fn file_database_and_wal_sidecars_are_private() {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    let directory = tempfile::tempdir().expect("创建临时目录失败");
    let db_path = directory.path().join("clips.db");
    {
        let connection = rusqlite::Connection::open(&db_path).expect("创建数据库文件失败");
        connection
            .execute("CREATE TABLE seed(value TEXT)", [])
            .expect("初始化数据库文件失败");
    }
    fs::set_permissions(&db_path, fs::Permissions::from_mode(0o644)).unwrap();

    let engine = StorageEngine::new(&db_path).expect("打开数据库失败");
    assert_eq!(
        fs::metadata(&db_path).unwrap().permissions().mode() & 0o777,
        0o600
    );

    insert_text(&engine, "private clipboard", "private-hash");
    for suffix in ["-wal", "-shm"] {
        let sidecar = db_path.with_file_name(format!("clips.db{suffix}"));
        assert!(sidecar.exists(), "SQLite sidecar 应存在: {suffix}");
        assert_eq!(
            fs::metadata(sidecar).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
}

/// 删除条目要么全成要么全不成：中途失败不能留下"搜得到但已不存在"的 FTS 幽灵行。
///
/// 用一个 BEFORE DELETE 触发器把 translation_history 的删除强行打断——那是
/// delete_clip 的最后一步，此时 FTS 行和主表行都已经删过了。没有事务的话
/// 这条记录会消失但依然能被搜索命中，且 rebuild_fts_once 只在 schema 版本
/// 变化时跑，索引不会自己长回来。
#[test]
fn failed_delete_rolls_back_fts_and_clip_row() {
    let engine = StorageEngine::new_in_memory().unwrap();
    let clip = insert_text(&engine, "atomic delete apple", "hash_atomic_delete");
    engine
        .conn
        .execute(
            "CREATE TRIGGER block_translation_delete BEFORE DELETE ON translation_history
             BEGIN SELECT RAISE(ABORT, 'boom'); END",
            [],
        )
        .unwrap();
    engine
        .record_translation(&translation_of(Some(clip.id), "libretranslate", "苹果"))
        .unwrap();

    assert!(engine.delete_clip(clip.id).is_err(), "触发器应让删除失败");

    // 主表行、FTS 索引、译文三者都必须完整回滚
    assert_eq!(engine.get_clips(None, false, 0, 10).unwrap().len(), 1);
    assert_eq!(
        engine.get_clips(Some("apple"), false, 0, 10).unwrap().len(),
        1,
        "FTS 行不能被单独删掉"
    );
    let translations: i64 = engine
        .conn
        .query_row("SELECT COUNT(*) FROM translation_history", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(translations, 1);
}

/// 同理：清理超限条目时中途失败也不能只删一半。
#[test]
fn failed_cleanup_rolls_back_every_deletion() {
    let engine = StorageEngine::new_in_memory().unwrap();
    for i in 0..4 {
        insert_text(
            &engine,
            &format!("cleanup banana {i}"),
            &format!("hash_cl_{i}"),
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    let oldest = engine.get_clips(None, false, 0, 10).unwrap().pop().unwrap();
    engine
        .record_translation(&translation_of(Some(oldest.id), "libretranslate", "香蕉"))
        .unwrap();
    engine
        .conn
        .execute(
            "CREATE TRIGGER block_translation_delete BEFORE DELETE ON translation_history
             BEGIN SELECT RAISE(ABORT, 'boom'); END",
            [],
        )
        .unwrap();

    assert!(engine.cleanup_old_entries(2).is_err(), "触发器应让清理失败");

    assert_eq!(engine.get_clips(None, false, 0, 10).unwrap().len(), 4);
    assert_eq!(
        engine
            .get_clips(Some("banana"), false, 0, 10)
            .unwrap()
            .len(),
        4,
        "FTS 行不能被单独删掉"
    );
}

fn url_meta(url: String) -> UrlMeta {
    UrlMeta {
        url,
        title: Some("title".to_string()),
        description: Some("description".to_string()),
        favicon: Some("https://example.com/favicon.ico".to_string()),
        site_name: Some("example".to_string()),
    }
}

#[test]
fn url_meta_cache_discards_expired_rows_when_writing() {
    let engine = StorageEngine::new_in_memory().unwrap();
    engine
        .conn
        .execute(
            "INSERT INTO url_meta_cache
                (url, title, description, favicon, site_name, fetched_at)
             VALUES (?1, NULL, NULL, NULL, NULL, ?2)",
            params![
                "https://expired.example",
                now_secs() - URL_META_TTL_SECS - 1
            ],
        )
        .unwrap();

    engine
        .set_url_meta(&url_meta("https://fresh.example".to_string()))
        .unwrap();

    let count: i64 = engine
        .conn
        .query_row("SELECT COUNT(*) FROM url_meta_cache", [], |row| row.get(0))
        .unwrap();
    assert_eq!(count, 1);
    assert!(engine
        .get_url_meta("https://fresh.example")
        .unwrap()
        .is_some());
}

#[test]
fn url_meta_cache_keeps_only_the_newest_bounded_set() {
    let engine = StorageEngine::new_in_memory().unwrap();
    for index in 0..MAX_URL_META_ENTRIES + 8 {
        engine
            .set_url_meta(&url_meta(format!("https://example.com/{index}")))
            .unwrap();
    }

    let count: i64 = engine
        .conn
        .query_row("SELECT COUNT(*) FROM url_meta_cache", [], |row| row.get(0))
        .unwrap();
    assert_eq!(count, MAX_URL_META_ENTRIES);
    assert!(engine
        .get_url_meta("https://example.com/519")
        .unwrap()
        .is_some());
}

#[test]
fn unlimited_history_preserves_new_old_favorites_search_and_translations() {
    let engine = StorageEngine::new_in_memory().unwrap();
    assert!(engine.cleanup_old_entries(0).unwrap().is_empty());
    for index in 0..5 {
        let text = format!("unlimited needle {index}");
        let clip = insert_text(&engine, &text, &text);
        if index < 2 {
            engine.toggle_favorite(clip.id).unwrap();
        }
        engine
            .record_translation(&NewTranslation {
                clip_id: Some(clip.id),
                provider: "test",
                source_language: "en",
                target_language: "zh",
                source_text: &text,
                translated_text: "译文",
            })
            .unwrap();
        assert!(engine.cleanup_old_entries(0).unwrap().is_empty());
        insert_text(&engine, &text, &text);
        assert!(engine.cleanup_old_entries(0).unwrap().is_empty());
        assert_eq!(
            engine.translation_history(Some(clip.id), 10).unwrap().len(),
            1
        );
        assert_eq!(
            engine
                .get_clips(Some("needle"), false, 0, 10)
                .unwrap()
                .len(),
            index + 1
        );
    }
    assert_eq!(engine.get_clips(None, false, 0, 10).unwrap().len(), 5);
    assert_eq!(engine.cleanup_old_entries(1).unwrap().len(), 2);
    assert_eq!(engine.get_clips(None, false, 0, 10).unwrap().len(), 3);
    assert_eq!(engine.translation_history(None, 10).unwrap().len(), 3);
    assert!(engine.cleanup_old_entries(9).unwrap().is_empty());
}

#[test]
fn same_second_insert_touch_dedup_search_and_cleanup_share_usage_order() {
    let engine = StorageEngine::new_in_memory().unwrap();
    let a = insert_text(&engine, "needle alpha", "a");
    let b = insert_text(&engine, "needle beta", "b");
    let c = insert_text(&engine, "needle gamma", "c");
    engine
        .conn
        .execute("UPDATE clips SET created_at = 123", [])
        .unwrap();
    let ids = |query, favorite| {
        engine
            .get_clips(query, favorite, 0, 10)
            .unwrap()
            .into_iter()
            .map(|c| c.id)
            .collect::<Vec<_>>()
    };
    assert_eq!(ids(None, false), vec![c.id, b.id, a.id]);
    engine.touch_clip(a.id).unwrap();
    engine
        .conn
        .execute("UPDATE clips SET created_at = 123", [])
        .unwrap();
    assert_eq!(ids(None, false), vec![a.id, c.id, b.id]);
    insert_text(&engine, "needle beta", "b");
    engine
        .conn
        .execute("UPDATE clips SET created_at = 123", [])
        .unwrap();
    for query in [None, Some("ne"), Some("needle"), Some("needle b")] {
        let expected = if query == Some("needle b") {
            vec![b.id]
        } else {
            vec![b.id, a.id, c.id]
        };
        assert_eq!(ids(query, false), expected);
    }
    engine.toggle_favorite(a.id).unwrap();
    engine.toggle_favorite(b.id).unwrap();
    assert_eq!(ids(Some("needle"), true), vec![b.id, a.id]);
    engine.toggle_favorite(a.id).unwrap();
    engine.toggle_favorite(b.id).unwrap();
    assert_eq!(engine.cleanup_old_entries(2).unwrap(), vec![c.id]);
    assert_eq!(ids(None, false), vec![b.id, a.id]);
}

#[test]
fn use_order_migrates_legacy_rows_and_survives_reopen_and_clear() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("legacy-use-order.db");
    let engine = StorageEngine {
        conn: Connection::open(&path).unwrap(),
    };
    engine
        .conn
        .execute_batch(
            "CREATE TABLE clips (
        id INTEGER PRIMARY KEY AUTOINCREMENT, content_type TEXT NOT NULL, text_content TEXT,
        html_content TEXT, image_data BLOB, content_hash TEXT NOT NULL UNIQUE,
        is_favorite INTEGER DEFAULT 0, created_at INTEGER NOT NULL, byte_size INTEGER NOT NULL);
        INSERT INTO clips VALUES (1, 'text', 'one', NULL, NULL, 'one', 0, 100, 3);
        INSERT INTO clips VALUES (2, 'text', 'two', NULL, NULL, 'two', 0, 90, 3);
        INSERT INTO clips VALUES (3, 'text', 'three', NULL, NULL, 'three', 0, 100, 5);",
        )
        .unwrap();
    engine.init_tables().unwrap();
    assert_eq!(
        engine
            .get_clips(None, false, 0, 10)
            .unwrap()
            .iter()
            .map(|c| c.id)
            .collect::<Vec<_>>(),
        vec![3, 1, 2]
    );
    engine.touch_clip(2).unwrap();
    drop(engine);
    // 真正关闭并重新打开磁盘数据库，不能用同一 Connection 的重复初始化代替持久性验证。
    let engine = StorageEngine::new(&path).unwrap();
    assert_eq!(engine.get_clips(None, false, 0, 10).unwrap()[0].id, 2);
    let order_before: i64 = engine
        .conn
        .query_row("SELECT MAX(use_order) FROM clips", [], |r| r.get(0))
        .unwrap();
    assert_eq!(order_before, 4);
    // migration 和 use_order 不篡改历史的秒级时间。
    assert_eq!(engine.get_clip_by_id(1).unwrap().created_at, 100);
    engine.clear_history().unwrap();
    drop(engine);
    let engine = StorageEngine::new(&path).unwrap();
    let new = insert_text(&engine, "new", "new");
    let order_after: i64 = engine
        .conn
        .query_row("SELECT use_order FROM clips WHERE id=?", [new.id], |r| {
            r.get(0)
        })
        .unwrap();
    assert!(order_after > order_before);
}

#[test]
fn unlimited_history_can_shrink_beyond_the_sqlite_parameter_limit() {
    let engine = StorageEngine::new_in_memory().unwrap();
    let favorite = insert_text(&engine, "favorite needle", "favorite");
    engine.toggle_favorite(favorite.id).unwrap();
    let mut ids = Vec::with_capacity(33_000);
    for index in 0..33_000 {
        let text = format!("bulk needle {index}");
        ids.push(insert_text(&engine, &text, &text).id);
    }
    // 覆盖首块、中间块、末块，以及不应删除的收藏和保留条目。
    for id in [favorite.id, ids[0], ids[750], ids[32_899], ids[32_999]] {
        engine
            .record_translation(&translation_of(Some(id), "deepl", "synthetic"))
            .unwrap();
    }
    assert!(engine.cleanup_old_entries(0).unwrap().is_empty());
    let removed = engine.cleanup_old_entries(100).unwrap();
    assert_eq!(removed, ids[..32_900]);
    let remaining = engine.get_clips(None, false, 0, 40_000).unwrap();
    assert_eq!(remaining.len(), 101);
    assert!(engine.get_clip_by_id(favorite.id).unwrap().is_favorite);
    assert_eq!(remaining[0].id, ids[32_999]);
    assert_eq!(
        engine
            .get_clips(Some("needle"), false, 0, 40_000)
            .unwrap()
            .len(),
        101
    );
    let translations = engine.translation_history(None, 100).unwrap();
    assert_eq!(translations.len(), 2);
    assert!(translations
        .iter()
        .all(|entry| [favorite.id, ids[32_999]].contains(&entry.clip_id)));
    engine
        .conn
        .execute(
            "INSERT INTO clips_fts(clips_fts, rank) VALUES ('integrity-check', 1)",
            [],
        )
        .unwrap();
}

#[test]
fn cleanup_and_sensitive_purge_roll_back_across_delete_chunks() {
    let engine = StorageEngine::new_in_memory().unwrap();
    let mut ids = Vec::new();
    for index in 0..1_105 {
        let text = format!("rollback needle {index}");
        ids.push(insert_text(&engine, &text, &text).id);
    }
    engine.toggle_favorite(ids[1_104]).unwrap();
    for id in [ids[0], ids[750], ids[1_104]] {
        engine
            .record_translation(&translation_of(Some(id), "deepl", "synthetic"))
            .unwrap();
    }
    // id 751 位于第二块；首块已执行 DELETE 后才注入错误，必须回滚整个外层事务。
    engine.conn.execute_batch("CREATE TRIGGER fail_second_chunk BEFORE DELETE ON clips WHEN OLD.id = 751 BEGIN SELECT RAISE(ABORT, 'second chunk failed'); END;").unwrap();
    assert!(engine.cleanup_old_entries(100).is_err());
    assert_eq!(engine.count_clips(None).unwrap().all, 1_105);
    assert_eq!(engine.count_clips(Some("needle")).unwrap().all, 1_105);
    assert_eq!(engine.translation_history(None, 100).unwrap().len(), 3);
    engine
        .conn
        .execute(
            "INSERT INTO clips_fts(clips_fts, rank) VALUES ('integrity-check', 1)",
            [],
        )
        .unwrap();

    engine
        .conn
        .execute("UPDATE clips SET is_sensitive = 1, created_at = 0", [])
        .unwrap();
    engine.rebuild_fts_once("rollback_sensitive_test").unwrap();
    assert!(engine.purge_expired_sensitive(1).is_err());
    assert_eq!(engine.count_clips(None).unwrap().all, 1_105);
    assert!(engine
        .get_clips(Some("needle"), false, 0, 2_000)
        .unwrap()
        .is_empty());
    assert_eq!(engine.translation_history(None, 100).unwrap().len(), 3);
    engine
        .conn
        .execute(
            "INSERT INTO clips_fts(clips_fts, rank) VALUES ('integrity-check', 1)",
            [],
        )
        .unwrap();

    engine
        .conn
        .execute_batch("DROP TRIGGER fail_second_chunk;")
        .unwrap();
    assert_eq!(engine.purge_expired_sensitive(1).unwrap().len(), 1_104);
    assert_eq!(
        engine.get_clips(None, false, 0, 2_000).unwrap()[0].id,
        ids[1_104]
    );
    assert!(engine
        .get_clips(Some("needle"), false, 0, 2_000)
        .unwrap()
        .is_empty());
    assert_eq!(
        engine.translation_history(None, 100).unwrap()[0].clip_id,
        ids[1_104]
    );
}

#[test]
fn use_order_and_clip_update_roll_back_together_on_failure() {
    let engine = StorageEngine::new_in_memory().unwrap();
    let clip = insert_text(&engine, "retained", "retained");
    engine.conn.execute_batch("CREATE TRIGGER reject_touch BEFORE UPDATE ON clips BEGIN SELECT RAISE(ABORT, 'busy'); END;").unwrap();
    assert!(engine.touch_clip(clip.id).is_err());
    assert!(engine
        .insert_clip(
            &ContentType::Text,
            Some("retained"),
            None,
            None,
            "retained",
            8,
            false
        )
        .is_err());
    let order: i64 = engine
        .conn
        .query_row(
            "SELECT CAST(value AS INTEGER) FROM schema_meta WHERE key='clip_use_order'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(order, 1);
    assert!(engine.touch_clip(999).is_err());
    let order: i64 = engine
        .conn
        .query_row(
            "SELECT CAST(value AS INTEGER) FROM schema_meta WHERE key='clip_use_order'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(order, 1);
}

#[test]
fn zero_and_positive_history_limits_leave_all_favorites_intact() {
    let engine = StorageEngine::new_in_memory().unwrap();
    for index in 0..4 {
        let clip = insert_text(&engine, &index.to_string(), &index.to_string());
        engine.toggle_favorite(clip.id).unwrap();
    }
    for limit in [0, 1, 2, 10] {
        assert!(engine.cleanup_old_entries(limit).unwrap().is_empty());
    }
    assert_eq!(engine.get_clips(None, true, 0, 10).unwrap().len(), 4);
}

#[test]
fn latest_pinnable_clip_skips_sensitive_and_follows_use_order() {
    let engine = StorageEngine::new_in_memory().unwrap();
    assert_eq!(engine.get_latest_pinnable_clip_id().unwrap(), None);

    let first = engine
        .insert_clip(
            &ContentType::Text,
            Some("first"),
            None,
            None,
            "hash-first",
            5,
            false,
        )
        .unwrap();
    let html = engine
        .insert_clip(
            &ContentType::Html,
            Some("html"),
            Some("<p>html</p>"),
            None,
            "hash-html",
            12,
            false,
        )
        .unwrap();
    let _sensitive = engine
        .insert_clip(
            &ContentType::Text,
            Some("secret"),
            None,
            None,
            "hash-secret",
            6,
            true,
        )
        .unwrap();

    assert_eq!(
        engine.get_latest_pinnable_clip_id().unwrap(),
        Some(html.id),
        "最新敏感条目应被跳过，返回次新的可贴图条目"
    );

    engine.touch_clip(first.id).unwrap();
    assert_eq!(
        engine.get_latest_pinnable_clip_id().unwrap(),
        Some(first.id),
        "touch_clip 提升使用顺序后应改选被提升的非敏感条目"
    );
}

#[test]
fn get_stats_matches_mixed_counts_and_shrink_memory_preserves_state() {
    let engine = StorageEngine::new_in_memory().unwrap();
    let empty_stats = engine.get_stats().unwrap();
    assert_eq!(empty_stats["total"], 0);
    assert_eq!(empty_stats["favorites"], 0);
    assert_eq!(empty_stats["text_count"], 0);
    assert_eq!(empty_stats["html_count"], 0);
    assert_eq!(empty_stats["image_count"], 0);
    assert_eq!(empty_stats["sensitive_count"], 0);
    assert_eq!(empty_stats["total_bytes"], 0);
    assert!(empty_stats["db_size"].as_i64().unwrap() > 0);

    let fav = insert_text(&engine, "keep me", "stats-fav");
    engine.toggle_favorite(fav.id).unwrap();
    engine
        .insert_clip(
            &ContentType::Html,
            Some("html"),
            Some("<b>html</b>"),
            None,
            "stats-html",
            11,
            true,
        )
        .unwrap();
    let _img = insert_image(&engine, "stats-img");

    let mixed = engine.get_stats().unwrap();
    assert_eq!(mixed["total"], 3);
    assert_eq!(mixed["favorites"], 1);
    assert_eq!(mixed["text_count"], 1);
    assert_eq!(mixed["html_count"], 1);
    assert_eq!(mixed["image_count"], 1);
    assert_eq!(mixed["sensitive_count"], 1);
    assert_eq!(mixed["total_bytes"], 7 + 11 + 4);

    let snapshot = engine
        .export_archive_snapshot(ArchiveScope::Full, true)
        .unwrap();
    engine.clear_history().unwrap();
    let after_clear = engine.get_stats().unwrap();
    assert_eq!(after_clear["total"], 1);
    assert_eq!(after_clear["favorites"], 1);

    let restored = StorageEngine::new_in_memory().unwrap();
    let summary = restored.import_archive_snapshot(&snapshot).unwrap();
    assert_eq!(summary.clips_added, 3);
    assert_eq!(restored.get_stats().unwrap()["total"], 3);
}

#[test]
fn get_clips_page_reports_exact_counts_has_more_and_deep_offsets() {
    let engine = StorageEngine::new_in_memory().unwrap();
    // 较旧的第 1..=5 条设为收藏（它们会落在 offset >= 245），较新的共 250 条用于跨页验证。
    for i in 1..=250 {
        let content = if i % 2 == 0 {
            format!("needle clip #{i:03}")
        } else {
            format!("other clip #{i:03}")
        };
        let item = insert_text(&engine, &content, &format!("page-hash-{i}"));
        if i <= 5 {
            engine.toggle_favorite(item.id).unwrap();
        }
    }

    let first = engine.get_clips_page(None, false, 0, 50).unwrap();
    assert_eq!(first.items.len(), 50);
    assert!(first.has_more);
    assert_eq!(first.counts.all, 250);
    assert_eq!(first.counts.favorites, 5);

    let last = engine.get_clips_page(None, false, 200, 50).unwrap();
    assert_eq!(last.items.len(), 50);
    assert!(!last.has_more, "第 200..250 正好读尽时 has_more 应为 false");
    assert_eq!(last.counts.all, 250);
    assert_eq!(last.counts.favorites, 5);

    let extra_one = insert_text(&engine, "other tail 251", "page-hash-251");
    let _ = extra_one;
    let page_200 = engine.get_clips_page(None, false, 200, 50).unwrap();
    assert_eq!(page_200.items.len(), 50);
    assert!(page_200.has_more, "存在第 251 条时 has_more 应为 true");
    let page_250 = engine.get_clips_page(None, false, 250, 50).unwrap();
    assert_eq!(page_250.items.len(), 1);
    assert!(!page_250.has_more);

    // 搜索筛选下 all 与 favorites 计数均应按匹配集精确返回
    let filtered = engine.get_clips_page(Some("needle"), false, 0, 50).unwrap();
    assert_eq!(filtered.items.len(), 50);
    assert!(filtered.has_more);
    assert_eq!(filtered.counts.all, 125);
    assert_eq!(filtered.counts.favorites, 2);

    // 短词 (<3 chars) LIKE 路径也应返回一致计数
    let short_query = engine.get_clips_page(Some("ne"), true, 0, 50).unwrap();
    assert_eq!(short_query.items.len(), 2);
    assert!(!short_query.has_more);
    assert_eq!(short_query.counts.all, 125);
    assert_eq!(short_query.counts.favorites, 2);
}

fn sqlite_pragma_i64(conn: &Connection, sql: &str) -> i64 {
    conn.query_row(sql, [], |row| row.get(0)).unwrap()
}

#[test]
fn legacy_none_auto_vacuum_database_migrates_and_reclaims_freelist_on_open() {
    use std::fs;
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;

    let assert_private = |path: &std::path::Path| {
        #[cfg(unix)]
        assert_eq!(
            fs::metadata(path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        #[cfg(target_os = "windows")]
        assert!(clippy_private_files::is_private(path), "{path:?}");
    };
    let directory = tempfile::tempdir().unwrap();
    let db_path = directory.path().join("legacy-freelist.db");
    let kept_text_id;
    let kept_image_id;
    let size_with_freelist;
    let freelist_before_reopen;

    {
        let engine = StorageEngine::new(&db_path).unwrap();
        // 模拟旧版 auto_vacuum = NONE 的真实用户库。
        engine
            .conn
            .execute_batch("PRAGMA auto_vacuum = NONE; VACUUM;")
            .unwrap();
        assert_eq!(sqlite_pragma_i64(&engine.conn, "PRAGMA auto_vacuum;"), 0);

        let fav_text = insert_text(
            &engine,
            "retained favorite searchable token",
            "legacy-fav-text",
        );
        engine.toggle_favorite(fav_text.id).unwrap();
        kept_text_id = fav_text.id;

        let large_kept_blob: Vec<u8> = (0..16 * 1024).map(|i| (i % 251) as u8).collect();
        let fav_image = engine
            .insert_clip(
                &ContentType::Image,
                None,
                None,
                Some(&large_kept_blob),
                "legacy-fav-img",
                large_kept_blob.len() as i64,
                false,
            )
            .unwrap();
        engine.toggle_favorite(fav_image.id).unwrap();
        kept_image_id = fav_image.id;

        // 先批量写入约 2 MiB 非收藏图片，再集中删除，留下数百页未释放 freelist。
        let disposable_blob: Vec<u8> = (0..256 * 1024).map(|i| ((i * 7) % 251) as u8).collect();
        let mut drop_ids = Vec::with_capacity(8);
        for i in 0..8 {
            let clip = engine
                .insert_clip(
                    &ContentType::Image,
                    None,
                    None,
                    Some(&disposable_blob),
                    &format!("legacy-drop-{i}"),
                    disposable_blob.len() as i64,
                    false,
                )
                .unwrap();
            drop_ids.push(clip.id);
        }
        for id in drop_ids {
            engine.delete_clip(id).unwrap();
        }
        engine
            .conn
            .execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")
            .unwrap();
        freelist_before_reopen = sqlite_pragma_i64(&engine.conn, "PRAGMA freelist_count;");
        assert!(
            freelist_before_reopen > 300,
            "迁移前应包含大量空闲页，实际={freelist_before_reopen}"
        );
        size_with_freelist = fs::metadata(&db_path).unwrap().len();
        assert!(size_with_freelist > 1_500_000);
    }

    let reopened = StorageEngine::new(&db_path).unwrap();
    assert_eq!(
        sqlite_pragma_i64(&reopened.conn, "PRAGMA auto_vacuum;"),
        SQLITE_AUTO_VACUUM_INCREMENTAL
    );
    assert_eq!(
        sqlite_pragma_i64(&reopened.conn, "PRAGMA freelist_count;"),
        0
    );
    let compacted_size = fs::metadata(&db_path).unwrap().len();
    assert!(
        compacted_size < size_with_freelist / 4,
        "一次性迁移应大幅收缩数据库文件：{compacted_size} vs {size_with_freelist}"
    );
    assert_private(&db_path);
    for suffix in ["-wal", "-shm"] {
        let sidecar = db_path.with_file_name(format!("legacy-freelist.db{suffix}"));
        if sidecar.exists() {
            assert_private(&sidecar);
        }
    }

    // 验证数据与 FTS 索引完整保留。
    let hits = reopened
        .get_clips(Some("searchable"), false, 0, 10)
        .unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].id, kept_text_id);
    assert!(reopened
        .get_clip_by_id(kept_image_id)
        .unwrap()
        .image_data
        .is_some());
}

#[test]
fn incremental_vacuum_reclaims_freelist_on_cleanup_and_clear_history() {
    use std::fs;

    let directory = tempfile::tempdir().unwrap();
    let db_path = directory.path().join("incremental-reclaim.db");
    let engine = StorageEngine::new(&db_path).unwrap();
    assert_eq!(
        sqlite_pragma_i64(&engine.conn, "PRAGMA auto_vacuum;"),
        SQLITE_AUTO_VACUUM_INCREMENTAL
    );

    let fav = insert_text(&engine, "preserve incremental favorite", "inc-fav");
    engine.toggle_favorite(fav.id).unwrap();

    let payload: Vec<u8> = (0..128 * 1024).map(|i| ((i * 13) % 251) as u8).collect();
    for i in 0..8 {
        engine
            .insert_clip(
                &ContentType::Image,
                None,
                None,
                Some(&payload),
                &format!("inc-blob-{i}"),
                payload.len() as i64,
                false,
            )
            .unwrap();
    }
    engine
        .conn
        .execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")
        .unwrap();
    let peak_size = fs::metadata(&db_path).unwrap().len();
    assert!(peak_size > 1_000_000);

    // 删除一半非收藏大条目（触发增量回收）。
    let removed = engine.cleanup_old_entries(4).unwrap();
    assert_eq!(removed.len(), 4);
    assert_eq!(
        sqlite_pragma_i64(&engine.conn, "PRAGMA freelist_count;"),
        0,
        "cleanup_old_entries 后应自动增量回收 freelist"
    );
    let after_cleanup_size = fs::metadata(&db_path).unwrap().len();
    assert!(after_cleanup_size < peak_size);

    // 清空剩余非收藏历史（触发完整增量回收与 WAL 截断）。
    engine.clear_history().unwrap();
    assert_eq!(sqlite_pragma_i64(&engine.conn, "PRAGMA freelist_count;"), 0);
    let after_clear_size = fs::metadata(&db_path).unwrap().len();
    assert!(
        after_clear_size < peak_size / 5,
        "clear_history 后主库应回落至紧凑大小：{after_clear_size} vs {peak_size}"
    );
    let wal_path = db_path.with_file_name("incremental-reclaim.db-wal");
    if wal_path.exists() {
        assert_eq!(fs::metadata(wal_path).unwrap().len(), 0);
    }

    let hits = engine.get_clips(Some("preserve"), true, 0, 10).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].id, fav.id);
}

#[test]
fn sensitive_clips_are_excluded_from_fts_and_search_but_listed_unfiltered() {
    let engine = StorageEngine::new_in_memory().unwrap();
    let normal = insert_text(&engine, "public secretbox note", "hash-normal-secretbox");
    let sensitive = engine
        .insert_clip(
            &ContentType::Text,
            Some("secretbox hunter2 token"),
            None,
            None,
            "hash-sensitive-hunter2",
            23,
            true,
        )
        .unwrap();
    engine.toggle_favorite(sensitive.id).unwrap();

    // 未过滤列表与总计数仍保留敏感条目（前端掩码展示）。
    assert_eq!(engine.get_clips(None, false, 0, 10).unwrap().len(), 2);
    assert_eq!(
        engine.count_clips(None).unwrap(),
        ClipCounts {
            all: 2,
            favorites: 1,
        }
    );

    // 无论短词 LIKE 还是 >=3 字符 FTS/LIKE，敏感内容都不能被搜索命中或计入搜索总数。
    assert!(engine
        .get_clips(Some("hu"), false, 0, 10)
        .unwrap()
        .is_empty());
    assert!(engine
        .get_clips(Some("hunter2"), false, 0, 10)
        .unwrap()
        .is_empty());
    assert!(engine
        .get_clips(Some("hunter2"), true, 0, 10)
        .unwrap()
        .is_empty());
    assert_eq!(
        engine.count_clips(Some("hunter2")).unwrap(),
        ClipCounts::default()
    );
    assert_eq!(
        engine.count_clips(Some("hu")).unwrap(),
        ClipCounts::default()
    );

    let hits = engine.get_clips(Some("secretbox"), false, 0, 10).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].id, normal.id);
    assert_eq!(
        engine.count_clips(Some("secretbox")).unwrap(),
        ClipCounts {
            all: 1,
            favorites: 0,
        }
    );

    let fts_hits: i64 = engine
        .conn
        .query_row(
            "SELECT COUNT(*) FROM clips_fts WHERE clips_fts MATCH 'hunter2'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(fts_hits, 0, "敏感文本不得写入 FTS5 虚表");
}

#[test]
fn upgrading_existing_clip_to_sensitive_removes_it_from_fts_and_search() {
    let engine = StorageEngine::new_in_memory().unwrap();
    let normal = insert_text(&engine, "ephemeral secretphrase", "hash-upgrade-sensitive");
    assert_eq!(
        engine
            .get_clips(Some("secretphrase"), false, 0, 10)
            .unwrap()
            .len(),
        1
    );

    let upgraded = engine
        .insert_clip(
            &ContentType::Text,
            Some("ephemeral secretphrase"),
            None,
            None,
            "hash-upgrade-sensitive",
            22,
            true,
        )
        .unwrap();
    assert_eq!(upgraded.id, normal.id);
    assert!(upgraded.is_sensitive);
    assert!(engine
        .get_clips(Some("secretphrase"), false, 0, 10)
        .unwrap()
        .is_empty());
    assert_eq!(
        engine.count_clips(Some("secretphrase")).unwrap(),
        ClipCounts::default()
    );
    let fts_hits: i64 = engine
        .conn
        .query_row(
            "SELECT COUNT(*) FROM clips_fts WHERE rowid = ?1",
            [upgraded.id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(fts_hits, 0);
}

#[test]
fn deleting_sensitive_clip_preserves_fts_integrity() {
    let engine = StorageEngine::new_in_memory().unwrap();
    let sensitive = engine
        .insert_clip(
            &ContentType::Text,
            Some("topsecret delete check"),
            None,
            None,
            "hash-del-sensitive",
            22,
            true,
        )
        .unwrap();
    let normal = insert_text(&engine, "normal survivor", "hash-del-normal");

    engine.delete_clip(sensitive.id).unwrap();
    let remaining = engine.get_clips(None, false, 0, 10).unwrap();
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].id, normal.id);
    engine
        .conn
        .execute(
            "INSERT INTO clips_fts(clips_fts, rank) VALUES ('integrity-check', 1)",
            [],
        )
        .unwrap();
}

#[test]
fn migrating_legacy_external_content_fts_strips_sensitive_rows() {
    let directory = tempfile::tempdir().unwrap();
    let db_path = directory.path().join("legacy-fts-sensitive.db");
    {
        let conn = Connection::open(&db_path).unwrap();
        conn.execute_batch(
            "CREATE TABLE clips (
                id           INTEGER PRIMARY KEY AUTOINCREMENT,
                content_type TEXT NOT NULL,
                text_content TEXT,
                html_content TEXT,
                image_data   BLOB,
                content_hash TEXT NOT NULL UNIQUE,
                is_favorite  INTEGER DEFAULT 0,
                created_at   INTEGER NOT NULL,
                byte_size    INTEGER NOT NULL,
                ocr_text     TEXT,
                is_sensitive INTEGER DEFAULT 0
            );
            CREATE VIRTUAL TABLE clips_fts USING fts5(
                text_content,
                content='clips',
                content_rowid='id'
            );
            CREATE TABLE schema_meta (
                key   TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );
            INSERT INTO clips(id, content_type, text_content, content_hash, created_at, byte_size, is_sensitive)
            VALUES
                (1, 'text', 'legacy public note', 'hash-pub', 100, 18, 0),
                (2, 'text', 'legacy vaultpassword', 'hash-priv', 101, 20, 1);
            INSERT INTO clips_fts(clips_fts) VALUES ('rebuild');
            INSERT INTO schema_meta(key, value) VALUES ('fts_rebuild_version', 'search_v2');",
        )
        .unwrap();
    }

    let engine = StorageEngine::new(&db_path).unwrap();
    assert_eq!(
        engine
            .get_clips(Some("public"), false, 0, 10)
            .unwrap()
            .len(),
        1
    );
    assert!(engine
        .get_clips(Some("vaultpassword"), false, 0, 10)
        .unwrap()
        .is_empty());
    let sensitive_in_fts: i64 = engine
        .conn
        .query_row(
            "SELECT COUNT(*) FROM clips_fts WHERE clips_fts MATCH 'vaultpassword'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(sensitive_in_fts, 0);
    engine
        .conn
        .execute(
            "INSERT INTO clips_fts(clips_fts, rank) VALUES ('integrity-check', 1)",
            [],
        )
        .unwrap();
}

#[test]
fn secure_delete_is_enabled_and_orphan_images_gc_across_delete_and_update_paths() {
    let engine = StorageEngine::new_in_memory().unwrap();
    assert_eq!(sqlite_pragma_i64(&engine.conn, "PRAGMA secure_delete;"), 1);

    let counts = || -> (i64, i64) {
        (
            engine
                .conn
                .query_row("SELECT COUNT(*) FROM image_revisions", [], |r| r.get(0))
                .unwrap(),
            engine
                .conn
                .query_row("SELECT COUNT(*) FROM image_assets", [], |r| r.get(0))
                .unwrap(),
        )
    };

    // 1) delete_clip 回收孤儿修订与根图。
    let source1 = b"gc-source-1".to_vec();
    let render1 = b"gc-render-1".to_vec();
    let clip1 = insert_image(&engine, &hash_bytes(&render1));
    let _rev1 = register_test_revision(&engine, &source1, None, 1, &render1).unwrap();
    let _ = engine
        .insert_clip(
            &ContentType::Image,
            None,
            None,
            Some(&render1),
            &hash_bytes(&render1),
            render1.len() as i64,
            false,
        )
        .unwrap();
    assert_eq!(counts(), (1, 1));
    engine.delete_clip(clip1.id).unwrap();
    assert_eq!(counts(), (0, 0));

    // 2) cleanup_old_entries 与 purge_expired_sensitive 回收孤儿修订与根图。
    let source2 = b"gc-source-2".to_vec();
    let render2 = b"gc-render-2".to_vec();
    let rev2 = register_test_revision(&engine, &source2, None, 2, &render2).unwrap();
    let clip2 = engine
        .insert_clip(
            &ContentType::Image,
            None,
            None,
            Some(&render2),
            &hash_bytes(&render2),
            render2.len() as i64,
            true,
        )
        .unwrap();
    engine
        .conn
        .execute(
            "UPDATE clips SET created_at = 0 WHERE id = ?1",
            params![clip2.id],
        )
        .unwrap();
    assert_eq!(counts(), (1, 1));
    engine.purge_expired_sensitive(1).unwrap();
    assert_eq!(counts(), (0, 0));
    let _ = rev2;

    let source3 = b"gc-source-3".to_vec();
    let render3 = b"gc-render-3".to_vec();
    let _rev3 = register_test_revision(&engine, &source3, None, 3, &render3).unwrap();
    let _clip3 = engine
        .insert_clip(
            &ContentType::Image,
            None,
            None,
            Some(&render3),
            &hash_bytes(&render3),
            render3.len() as i64,
            false,
        )
        .unwrap();
    let _newer = insert_text(&engine, "keep me", "gc-keep-hash");
    assert_eq!(counts(), (1, 1));
    engine.cleanup_old_entries(1).unwrap();
    assert_eq!(counts(), (0, 0));

    // 3) update_pin_workspace_revision 与 delete_pin_workspace_item 回收孤儿修订与根图。
    let source4 = b"gc-source-4".to_vec();
    let render4 = b"gc-render-4".to_vec();
    let rev4 = register_test_revision(&engine, &source4, None, 4, &render4).unwrap();
    let source5 = b"gc-source-5".to_vec();
    let render5 = b"gc-render-5".to_vec();
    let rev5 = register_test_revision(&engine, &source5, None, 5, &render5).unwrap();
    let pin_id = engine
        .upsert_pin_workspace_item(PinWorkspaceItemWrite {
            id: None,
            group_id: None,
            revision_id: Some(rev4),
            content_type: ContentType::Image,
            text_content: None,
            html_content: None,
            content_hash: &hash_bytes(&render4),
            content_width: 2.0,
            content_height: 1.0,
            scale: 1.0,
            opacity: 1.0,
            locked: false,
            above: false,
            placement: None,
        })
        .unwrap();
    assert_eq!(counts(), (2, 2));
    assert!(engine
        .update_pin_workspace_revision(pin_id, rev5, &hash_bytes(&render5), 2.0, 1.0)
        .unwrap());
    assert_eq!(counts(), (1, 1));
    assert!(engine.delete_pin_workspace_item(pin_id).unwrap());
    assert_eq!(counts(), (0, 0));
}

#[test]
fn set_ocr_text_rechecks_sensitivity_and_syncs_fts_index() {
    let engine = StorageEngine::new_in_memory().unwrap();
    let normal_img = insert_image(&engine, "ocr-normal");
    engine
        .set_ocr_text(normal_img.id, "quarterly summary alpha")
        .unwrap();

    // 非敏感 OCR 文本直接进入单列 FTS5 索引。
    let fts_hits: i64 = engine
        .conn
        .query_row(
            "SELECT COUNT(*) FROM clips_fts WHERE clips_fts MATCH 'quarterly*'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(fts_hits, 1);
    assert_eq!(
        engine
            .get_clips(Some("quarterly"), false, 0, 10)
            .unwrap()
            .len(),
        1
    );

    // 写入含敏感令牌的 OCR 文本应单调升级 is_sensitive 并移除 FTS 行。
    let secret = "https://demo.workers.dev/s/clippy_0123456789abcdef0123456789abcdef/v1";
    engine.set_ocr_text(normal_img.id, secret).unwrap();
    assert!(engine.get_clip_by_id(normal_img.id).unwrap().is_sensitive);
    let fts_after_secret: i64 = engine
        .conn
        .query_row(
            "SELECT COUNT(*) FROM clips_fts WHERE rowid = ?1",
            params![normal_img.id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(fts_after_secret, 0);
    assert!(engine
        .get_clips(Some("quarterly"), false, 0, 10)
        .unwrap()
        .is_empty());

    // 后续写入普通 OCR 文本也不得降级已置位的 is_sensitive。
    engine
        .set_ocr_text(normal_img.id, "benign ocr text")
        .unwrap();
    assert!(engine.get_clip_by_id(normal_img.id).unwrap().is_sensitive);
    assert!(engine
        .get_clips(Some("benign"), false, 0, 10)
        .unwrap()
        .is_empty());

    let meta_version: String = engine
        .conn
        .query_row(
            "SELECT value FROM schema_meta WHERE key = 'fts_rebuild_version'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(meta_version, "search_v4_ocr_no_sensitive");
}

#[test]
fn pin_workspace_preview_enforces_utf8_byte_budget_with_octet_length() {
    let engine = StorageEngine::new_in_memory().unwrap();
    let source = b"png".to_vec();
    let cjk_annotations = format!(r#"["{}"]"#, "标".repeat(50)); // 54 chars, 154 UTF-8 bytes
    let adjustments = "{}";
    let rev_id = engine
        .register_image_revision(ImageRevisionWrite {
            source_png: &source,
            source_hash: &hash_bytes(&source),
            source_width: 2,
            source_height: 2,
            renderer_version: 2,
            annotations_json: &cjk_annotations,
            adjustments_json: adjustments,
            document_hash: &hash_bytes(format!("{cjk_annotations}\n{adjustments}").as_bytes()),
            rendered_hash: &hash_bytes(b"rendered-cjk"),
            root_clip_id: None,
        })
        .unwrap();
    let pin_id = engine
        .upsert_pin_workspace_item(PinWorkspaceItemWrite {
            id: None,
            group_id: None,
            revision_id: Some(rev_id),
            content_type: ContentType::Image,
            text_content: None,
            html_content: None,
            content_hash: &hash_bytes(b"rendered-cjk"),
            content_width: 2.0,
            content_height: 2.0,
            scale: 1.0,
            opacity: 1.0,
            locked: false,
            above: false,
            placement: None,
        })
        .unwrap();

    // 字符数为 56，但 UTF-8 字节数为 156：若误用 length() 会放行 max_bytes = 100。
    assert!(engine
        .load_pin_workspace_preview(pin_id, 100, 100)
        .unwrap()
        .is_none());
    assert!(engine
        .load_pin_workspace_preview(pin_id, 156, 100)
        .unwrap()
        .is_some());
}

#[test]
fn search_count_consistency_and_pagination_clamping() {
    let engine = StorageEngine::new_in_memory().unwrap();
    let normal = insert_text(&engine, "alpha beta", "sc-normal");
    let _fav_infix = insert_text(&engine, "xxalphaxx gamma", "sc-fav-infix");
    engine.toggle_favorite(_fav_infix.id).unwrap();

    // FTS 命中 non-favorite "alpha beta"，favorites_only=true 也必须与 count_clips 一致返回 0。
    let counts = engine.count_clips(Some("alpha")).unwrap();
    assert_eq!(counts.all, 1);
    assert_eq!(counts.favorites, 0);
    assert!(engine
        .get_clips(Some("alpha"), true, 0, 10)
        .unwrap()
        .is_empty());
    assert_eq!(
        engine.get_clips(Some("alpha"), false, 0, 10).unwrap()[0].id,
        normal.id
    );

    // FTS 无匹配时，get_clips 与 count_clips 同步回退 LIKE 命中中缀。
    assert_eq!(engine.count_clips(Some("lph")).unwrap().all, 2);
    assert_eq!(
        engine.get_clips(Some("lph"), false, 0, 10).unwrap().len(),
        2
    );

    // 钳位验证：负数 offset/limit 与超 500 limit。
    for index in 0..505 {
        let text = format!("clamp item {index}");
        insert_text(&engine, &text, &format!("clamp-{index}"));
    }
    assert!(engine.get_clips(None, false, -5, -1).unwrap().is_empty());
    assert_eq!(engine.get_clips(None, false, -10, 5).unwrap().len(), 5);
    assert_eq!(engine.get_clips(None, false, 0, 1_000).unwrap().len(), 500);
    let page = engine.get_clips_page(None, false, 0, 500).unwrap();
    assert_eq!(page.items.len(), 500);
    assert!(page.has_more);
}
