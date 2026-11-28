//! 纯路径规整与相对路径转换工具（无任何 DB / Service / IO 状态耦合）

use std::borrow::Cow;
use std::fs;
use std::path::{Component, Path, PathBuf};

/// 剥离 Windows 扩展长度前缀 `\\?\` / `\\?\UNC\`，避免持久化进 DB 或前端异常显示
pub(crate) fn strip_win_verbatim(path: &str) -> Cow<'_, str> {
    if cfg!(target_os = "windows") {
        if let Some(rest) = path.strip_prefix(r"\\?\UNC\") {
            return Cow::Owned(format!(r"\\{rest}"));
        }
        if let Some(rest) = path.strip_prefix(r"\\?\") {
            return Cow::Borrowed(rest);
        }
    }
    Cow::Borrowed(path)
}

/// 纯词法路径键（不触盘 `canonicalize`，对已删除文件与跨分隔符比较稳定，供缓存哈希等使用）
pub(crate) fn normalize_lexical_key(path: &str) -> String {
    let stripped = strip_win_verbatim(path.trim());
    let mut s = stripped.replace('\\', "/");
    while s.len() > 1 && s.ends_with('/') {
        if s.len() == 3 && s.as_bytes()[1] == b':' {
            break;
        }
        s.pop();
    }
    if cfg!(target_os = "windows") {
        s = s.to_lowercase();
    }
    s
}

fn component_eq(a: &Component<'_>, b: &Component<'_>) -> bool {
    if cfg!(target_os = "windows") {
        a.as_os_str().to_string_lossy().to_lowercase()
            == b.as_os_str().to_string_lossy().to_lowercase()
    } else {
        a == b
    }
}

/// 按组件剥离前缀并返回保留原始文件名大小写的 `/` 相对路径；不允许 `..` 或空相对段
fn strip_prefix_case_preserving(path: &Path, base: &Path) -> Option<String> {
    let p_comps: Vec<Component<'_>> = path
        .components()
        .filter(|c| !matches!(c, Component::CurDir))
        .collect();
    let b_comps: Vec<Component<'_>> = base
        .components()
        .filter(|c| !matches!(c, Component::CurDir))
        .collect();
    if p_comps.len() <= b_comps.len() {
        return None;
    }
    for (p, b) in p_comps.iter().zip(b_comps.iter()) {
        if !component_eq(p, b) {
            return None;
        }
    }
    let mut parts: Vec<String> = Vec::new();
    for comp in &p_comps[b_comps.len()..] {
        match comp {
            Component::Normal(seg) => parts.push(seg.to_string_lossy().to_string()),
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
            Component::CurDir => {}
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("/"))
    }
}

/// 将绝对路径转为相对 `storage_root` 的 `/` 分隔相对路径；位于库外则返回剥离 `\\?\` 的原路径
pub(crate) fn to_stored_rel_path(path: &str, storage_root: &str) -> String {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if !Path::new(trimmed).is_absolute() {
        return trimmed
            .split(['/', '\\'])
            .filter(|s| !s.is_empty() && *s != ".")
            .collect::<Vec<_>>()
            .join("/");
    }
    let clean_path = strip_win_verbatim(trimmed);
    let clean_root = strip_win_verbatim(storage_root.trim());
    let p_ref = Path::new(clean_path.as_ref());
    let r_ref = Path::new(clean_root.as_ref());
    if let Some(rel) = strip_prefix_case_preserving(p_ref, r_ref) {
        return rel;
    }
    // 处理 symlink / 8.3 短名情况：先对根与已存在父目录 canonicalize 再剥离，保留末段原大小写
    if let Ok(canon_root_pb) = fs::canonicalize(r_ref) {
        let canon_root_str = canon_root_pb.to_string_lossy();
        let canon_root = strip_win_verbatim(&canon_root_str);
        if let Some(rel) = strip_prefix_case_preserving(p_ref, Path::new(canon_root.as_ref())) {
            return rel;
        }
        if let Ok(canon_path_pb) = fs::canonicalize(p_ref) {
            let canon_path_str = canon_path_pb.to_string_lossy();
            let canon_path = strip_win_verbatim(&canon_path_str);
            if let Some(rel) = strip_prefix_case_preserving(
                Path::new(canon_path.as_ref()),
                Path::new(canon_root.as_ref()),
            ) {
                return rel;
            }
        } else if let (Some(parent), Some(fname)) = (p_ref.parent(), p_ref.file_name()) {
            if let Ok(canon_parent_pb) = fs::canonicalize(parent) {
                let rejoined = canon_parent_pb.join(fname);
                let rejoined_str = rejoined.to_string_lossy();
                let clean_rejoined = strip_win_verbatim(&rejoined_str);
                if let Some(rel) = strip_prefix_case_preserving(
                    Path::new(clean_rejoined.as_ref()),
                    Path::new(canon_root.as_ref()),
                ) {
                    return rel;
                }
            }
        }
    }
    clean_path.into_owned()
}

/// 将 DB 存储的路径（相对 `storage_root` 或历史/库外绝对路径）解析为物理路径
pub(crate) fn resolve_stored_path(stored: &str, storage_root: Option<&str>) -> String {
    let trimmed = stored.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if Path::new(trimmed).is_absolute() {
        return strip_win_verbatim(trimmed).into_owned();
    }
    let Some(root) = storage_root.map(str::trim).filter(|s| !s.is_empty()) else {
        return trimmed.to_string();
    };
    let mut pb = PathBuf::from(strip_win_verbatim(root).as_ref());
    for seg in trimmed.split(['/', '\\']) {
        if !seg.is_empty() && seg != "." {
            pb.push(seg);
        }
    }
    pb.to_string_lossy().to_string()
}

pub(crate) fn normalize_path(path: &str) -> String {
    let p = PathBuf::from(path);
    let canonical = fs::canonicalize(&p).unwrap_or(p);
    let mut s = canonical.to_string_lossy().to_string();
    if cfg!(target_os = "windows") {
        s = s.to_lowercase();
    }
    s
}

pub(crate) fn is_relative_to(path: &str, parent: &str) -> bool {
    // 必须按路径组件比较：字符串 starts_with 会把 D:\Manga2 判成在 D:\Manga 之内
    let path = PathBuf::from(normalize_path(path));
    let parent = PathBuf::from(normalize_path(parent));
    match path.strip_prefix(&parent) {
        Ok(rest) => !rest.as_os_str().is_empty(),
        Err(_) => false,
    }
}

pub(crate) fn map_path(path: &str, old_dir: &str, new_dir: &str) -> String {
    let p_clean = strip_win_verbatim(path);
    let old_clean = strip_win_verbatim(old_dir);
    let new_clean = strip_win_verbatim(new_dir);
    let p_ref = Path::new(p_clean.as_ref());
    let old_ref = Path::new(old_clean.as_ref());
    let rel_opt = strip_prefix_case_preserving(p_ref, old_ref).or_else(|| {
        let cp = fs::canonicalize(p_ref).ok()?;
        let co = fs::canonicalize(old_ref).ok()?;
        let cp_s = cp.to_string_lossy();
        let co_s = co.to_string_lossy();
        strip_prefix_case_preserving(
            Path::new(strip_win_verbatim(&cp_s).as_ref()),
            Path::new(strip_win_verbatim(&co_s).as_ref()),
        )
    });
    let Some(rel) = rel_opt else {
        return path.to_string();
    };
    let mut pb = PathBuf::from(new_clean.as_ref());
    for seg in rel.split('/') {
        if !seg.is_empty() {
            pb.push(seg);
        }
    }
    pb.to_string_lossy().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 路径包含判定必须按组件比较：字符串 starts_with 会把同前缀的兄弟目录
    /// （Manga2）误判成位于 Manga 之内，从而错误拒绝一次合法迁移
    #[test]
    fn is_relative_to_compares_path_components() {
        let d = std::env::temp_dir().join(format!("ms_test_rel_{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(d.join("Manga/sub")).unwrap();
        let manga = d.join("Manga");
        assert!(is_relative_to(d.join("Manga/sub").to_str().unwrap(), manga.to_str().unwrap()));
        assert!(
            !is_relative_to(d.join("Manga2").to_str().unwrap(), manga.to_str().unwrap()),
            "同前缀兄弟目录不应视为包含"
        );
        assert!(
            !is_relative_to(manga.to_str().unwrap(), manga.to_str().unwrap()),
            "同一目录由『新旧目录相同』分支负责"
        );
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn map_path_preserves_original_filename_casing() {
        let old_dir = if cfg!(target_os = "windows") {
            r"\\?\C:\Manga\OldBook"
        } else {
            "/manga/OldBook"
        };
        let input = if cfg!(target_os = "windows") {
            r"c:\manga\oldbook\Chapter01\Page_ABC.PNG"
        } else {
            "/manga/OldBook/Chapter01/Page_ABC.PNG"
        };
        let new_dir = if cfg!(target_os = "windows") {
            r"D:\Library\NewBook"
        } else {
            "/lib/NewBook"
        };
        let mapped = map_path(input, old_dir, new_dir);
        assert!(mapped.ends_with("Page_ABC.PNG"), "不得破坏文件名原始大小写: {mapped}");
        assert!(mapped.contains("Chapter01"), "不得破坏子目录原始大小写: {mapped}");
    }

    #[test]
    fn to_stored_rel_path_and_resolve_roundtrip_strips_verbatim_prefix() {
        let root = if cfg!(target_os = "windows") {
            r"\\?\D:\Books"
        } else {
            "/mnt/books"
        };
        let full = if cfg!(target_os = "windows") {
            r"\\?\d:\books\Series A\Vol 01.PNG"
        } else {
            "/mnt/books/Series A/Vol 01.PNG"
        };
        let rel = to_stored_rel_path(full, root);
        assert_eq!(rel, "Series A/Vol 01.PNG");
        let resolved = resolve_stored_path(&rel, Some(root));
        assert!(!resolved.starts_with(r"\\?\"));
        assert!(resolved.ends_with("Vol 01.PNG"));
    }
}
