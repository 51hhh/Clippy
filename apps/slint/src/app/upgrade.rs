use anyhow::{Context, Result};
use clippy_platform::{
    paths::AppPaths,
    private_files::{restrict_directory, write_private},
};
use std::path::Path;
use std::{fs, io};

const RETENTION_MARKER: &str = "clipboard-retention-v1";
const STAGING_DIRECTORY: &str = ".before-slint-v0.2-staging";

fn enforce_clipboard_retention(backup: &Path) -> Result<()> {
    let marker = backup.join(RETENTION_MARKER);
    if marker.try_exists()? {
        return Ok(());
    }
    restrict_directory(backup)?;
    let database = backup.join("clips.db");
    if database.try_exists()? {
        clippy_storage::sanitize_upgrade_backup(&database)
            .context("Could not remove temporary sensitive items from the upgrade backup")?;
    }
    write_private(&marker, b"")?;
    Ok(())
}

pub(super) fn backup_existing(paths: &AppPaths) -> Result<()> {
    let destination = paths.data_dir.join("before-slint-v0.2");
    // 此处已经持有数据目录锁。清理上次退出前尚未完成敏感项清理的暂存副本。
    match fs::remove_dir_all(paths.data_dir.join(STAGING_DIRECTORY)) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error).context("Could not clean the interrupted upgrade backup"),
    }
    if destination.is_dir() {
        return enforce_clipboard_retention(&destination);
    }
    let stage = tempfile::Builder::new()
        .prefix(STAGING_DIRECTORY)
        .rand_bytes(0)
        .tempdir_in(&paths.data_dir)?;
    restrict_directory(stage.path())?;
    if paths.database_file.try_exists()? {
        clippy_storage::backup_database(&paths.database_file, &stage.path().join("clips.db"))
            .context("Could not create a consistent backup of the existing clipboard database")?;
    }
    if paths.config_file.try_exists()? {
        let config = fs::read(&paths.config_file)?;
        write_private(&stage.path().join("config.json"), &config)
            .context("Could not back up the existing settings")?;
    }
    enforce_clipboard_retention(stage.path())?;
    fs::rename(stage.path(), destination)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use clippy_core::models::ContentType;
    use clippy_platform::identity::PRODUCTION_IDENTITY;
    use clippy_storage::{backup_database, NewTranslation, StorageEngine};

    #[test]
    fn first_native_launch_keeps_settings_and_a_consistent_database_snapshot() {
        let root = tempfile::tempdir().unwrap();
        let paths = AppPaths::from_data_root(root.path(), &PRODUCTION_IDENTITY);
        fs::create_dir(&paths.data_dir).unwrap();
        let live = StorageEngine::new(&paths.database_file).unwrap();
        let clip = live
            .insert_clip(
                &ContentType::Text,
                Some("legacy fixture"),
                None,
                None,
                "legacy-fixture",
                14,
                false,
            )
            .unwrap();
        fs::write(&paths.config_file, b"old settings bytes").unwrap();
        backup_existing(&paths).unwrap();
        live.delete_clip(clip.id).unwrap();
        fs::write(&paths.config_file, b"new settings bytes").unwrap();
        backup_existing(&paths).unwrap();
        let backup = paths.data_dir.join("before-slint-v0.2");
        assert_eq!(
            fs::read(backup.join("config.json")).unwrap(),
            b"old settings bytes"
        );
        let saved = StorageEngine::new(&backup.join("clips.db")).unwrap();
        assert_eq!(
            saved
                .get_clip_by_id(clip.id)
                .unwrap()
                .text_content
                .as_deref(),
            Some("legacy fixture")
        );
    }

    #[test]
    fn new_and_existing_upgrade_backups_exclude_temporary_sensitive_history() {
        const SENSITIVE: &str = "ephemeral-snapshot-clippy-marker";
        for existing_backup in [false, true] {
            let root = tempfile::tempdir().unwrap();
            let paths = AppPaths::from_data_root(root.path(), &PRODUCTION_IDENTITY);
            fs::create_dir(&paths.data_dir).unwrap();
            let live = StorageEngine::new(&paths.database_file).unwrap();
            let insert = |text: &str, sensitive| {
                live.insert_clip(
                    &ContentType::Text,
                    Some(text),
                    None,
                    None,
                    text,
                    20,
                    sensitive,
                )
                .unwrap()
            };
            let transient = insert(SENSITIVE, true);
            let favorite = insert("retainedfavorite", true);
            live.toggle_favorite(favorite.id).unwrap();
            let ordinary = insert("ordinaryhistory", false);
            live.record_translation(&NewTranslation {
                clip_id: Some(transient.id),
                provider: "fixture",
                source_language: "en",
                target_language: "zh",
                source_text: SENSITIVE,
                translated_text: "snapshot-fixture-translation",
            })
            .unwrap();

            let directory = paths.data_dir.join("before-slint-v0.2");
            let snapshot = directory.join("clips.db");
            if existing_backup {
                fs::create_dir(&directory).unwrap();
                backup_database(&paths.database_file, &snapshot).unwrap();
                insert("newer-than-snapshot", false);
            }
            let interrupted = paths.data_dir.join(STAGING_DIRECTORY);
            fs::create_dir(&interrupted).unwrap();
            backup_database(&paths.database_file, &interrupted.join("clips.db")).unwrap();
            backup_existing(&paths).unwrap();
            backup_existing(&paths).unwrap();
            assert!(!interrupted.exists());
            assert!(live.get_clip_by_id(transient.id).is_ok());
            assert_eq!(
                live.translation_history(Some(transient.id), 10)
                    .unwrap()
                    .len(),
                1
            );
            assert!(clippy_platform::private_files::is_private(&snapshot));
            let bytes = fs::read(&snapshot).unwrap();
            for marker in [SENSITIVE, "snapshot-fixture-translation"] {
                assert!(!bytes
                    .windows(marker.len())
                    .any(|window| window == marker.as_bytes()));
            }
            let saved = StorageEngine::new(&snapshot).unwrap();
            assert!(saved.get_clip_by_id(transient.id).is_err());
            assert!(saved.translation_history(None, 10).unwrap().is_empty());
            assert!(saved
                .get_clips(Some("ephemeral"), false, 0, 10)
                .unwrap()
                .is_empty());
            assert_eq!(
                saved
                    .get_clips(Some("ordinaryhistory"), false, 0, 10)
                    .unwrap()[0]
                    .id,
                ordinary.id
            );
            assert_eq!(
                saved.get_clips(None, true, 0, 10).unwrap()[0].id,
                favorite.id
            );
            assert!(saved.get_clip_by_id(favorite.id).unwrap().is_sensitive);
            assert!(saved
                .get_clips(Some("retainedfavorite"), true, 0, 10)
                .unwrap()
                .is_empty());
            assert_eq!(saved.count_clips(None).unwrap().all, 2);
        }
    }
}
