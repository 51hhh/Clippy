use super::{StorageEngine, StorageError};

impl StorageEngine {
    /// 获取剪贴板统计信息。
    pub fn get_stats(&self) -> Result<serde_json::Value, StorageError> {
        let (total, favorites, text_count, html_count, image_count, sensitive_count, total_bytes): (
            i64,
            i64,
            i64,
            i64,
            i64,
            i64,
            i64,
        ) = self.conn.query_row(
            "SELECT COUNT(*),
                    COALESCE(SUM(CASE WHEN is_favorite = 1 THEN 1 ELSE 0 END), 0),
                    COALESCE(SUM(CASE WHEN content_type = 'text' THEN 1 ELSE 0 END), 0),
                    COALESCE(SUM(CASE WHEN content_type = 'html' THEN 1 ELSE 0 END), 0),
                    COALESCE(SUM(CASE WHEN content_type = 'image' THEN 1 ELSE 0 END), 0),
                    COALESCE(SUM(CASE WHEN is_sensitive = 1 THEN 1 ELSE 0 END), 0),
                    COALESCE(SUM(byte_size), 0)
             FROM clips",
            [],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                ))
            },
        )?;
        let db_size: i64 = self.conn.query_row(
            "SELECT page_count * page_size FROM pragma_page_count(), pragma_page_size()",
            [],
            |row| row.get(0),
        )?;

        Ok(serde_json::json!({
            "total": total,
            "favorites": favorites,
            "text_count": text_count,
            "html_count": html_count,
            "image_count": image_count,
            "sensitive_count": sensitive_count,
            "total_bytes": total_bytes,
            "db_size": db_size,
        }))
    }
}
