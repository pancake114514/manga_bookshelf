//! 配置常量 — 与 Python 版 config.py 对等

pub const SUPPORTED_FORMATS: &[&str] = &[
    ".jpg", ".jpeg", ".png", ".bmp", ".webp", ".gif", ".tiff", ".tif",
];

/// 返回不带前导点的扩展名列表，供前端文件选择对话框与后端共用同一事实源。
pub fn supported_extensions() -> Vec<String> {
    SUPPORTED_FORMATS
        .iter()
        .map(|ext| ext.trim_start_matches('.').to_string())
        .collect()
}

pub const THUMBNAIL_SIZE: (u32, u32) = (220, 300);
pub const GRID_THUMB_SIZE: (u32, u32) = (160, 160);
pub const COVER_THUMB_SIZE: (u32, u32) = (180, 240);

pub const THUMB_CACHE_DIR: &str = ".thumbcache";

/// 缩略图缓存总量上限（正确性清理后仍超此值则按最旧优先删除，删除后可按需重新生成）
pub const THUMB_CACHE_MAX_BYTES: u64 = 2 * 1024 * 1024 * 1024; // 2 GB

pub fn tag_category_order() -> Vec<&'static str> {
    vec!["work", "author", "character", "cm", "censored", "r18"]
}

pub fn is_supported_image(filename: &str) -> bool {
    let lower = filename.to_lowercase();
    SUPPORTED_FORMATS.iter().any(|ext| lower.ends_with(ext))
}

/// 返回数据库路径
/// Windows: %APPDATA%\MangaShelf\library.db
/// Linux/Mac: ~/.local/share/MangaShelf/library.db
/// 可用环境变量 MANGASHELF_DB 覆盖（忽略空/纯空白覆盖值）
pub fn db_path() -> String {
    if let Ok(custom) = std::env::var("MANGASHELF_DB") {
        let trimmed = custom.trim();
        if !trimmed.is_empty() {
            let p = std::path::PathBuf::from(trimmed);
            if let Some(parent) = p.parent().filter(|d| !d.as_os_str().is_empty()) {
                let _ = std::fs::create_dir_all(parent);
            }
            return trimmed.to_string();
        }
    }
    let base: std::path::PathBuf = if cfg!(target_os = "windows") {
        std::env::var("APPDATA")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| std::env::var("USERPROFILE").ok().filter(|s| !s.trim().is_empty()))
            .unwrap_or_else(|| ".".to_string())
            .into()
    } else {
        let home = std::env::var("HOME")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| ".".to_string());
        std::path::PathBuf::from(home).join(".local").join("share")
    };
    let dir = base.join("MangaShelf");
    let _ = std::fs::create_dir_all(&dir);
    dir.join("library.db").to_string_lossy().to_string()
}
