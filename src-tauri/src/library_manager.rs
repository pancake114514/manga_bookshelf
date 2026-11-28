//! 库配置与迁移 — 与 Python 版 library_manager.py 对等
//!
//! 三阶段：prepare（计划） → execute（执行） → rollback（回滚）
//! 含 DB 备份、目录移动回滚、缩略图缓存清理

use std::borrow::Cow;
use std::collections::HashSet;
use std::fs;
use std::path::{Component, Path, PathBuf};

use crate::config::THUMB_CACHE_DIR;
use crate::db::Database;
use crate::service::LibraryService;

#[derive(Debug)]
pub struct ObjectMigrationPlan {
    pub obj_id: String,
    pub name: String,
    pub old_dir: String,
    pub new_dir: String,
    pub new_dir_stored: String,
    pub cover_old: Option<String>,
    pub cover_new: Option<String>,
    pub cover_new_stored: Option<String>,
    pub image_updates: Vec<ImagePathUpdate>,
}

#[derive(Debug)]
pub struct ImagePathUpdate {
    pub img_id: String,
    pub old_path: String,
    pub new_path: String,
    pub new_stored: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MoveKind {
    Renamed,
    Copied,
}

pub fn check_writable(path: &str) -> Result<(), String> {
    if !Path::new(path).is_dir() {
        return Err(format!("目录不存在：\n{path}"));
    }
    let test_file = Path::new(path).join(format!(".manga_shelf_write_test_{}", uuid::Uuid::new_v4()));
    fs::write(&test_file, "test").map_err(|_| format!("没有写入权限，请选择其他目录：\n{path}"))?;
    let _ = fs::remove_file(&test_file);
    Ok(())
}

pub fn get_storage_root(db: &Database) -> Option<String> {
    db.get_config("storage_root")
        .ok()
        .flatten()
        .filter(|s| !s.trim().is_empty())
        .map(|s| strip_win_verbatim(&s).into_owned())
}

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
    let p_comps: Vec<Component<'_>> = path.components().filter(|c| !matches!(c, Component::CurDir)).collect();
    let b_comps: Vec<Component<'_>> = base.components().filter(|c| !matches!(c, Component::CurDir)).collect();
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

fn map_path(path: &str, old_dir: &str, new_dir: &str) -> String {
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

fn is_cross_device_error(err: &std::io::Error) -> bool {
    // 兼容 MSRV 1.77（ErrorKind::CrossesDevices 在 1.85 才稳定）：
    // Windows ERROR_NOT_SAME_DEVICE = 17，Unix EXDEV = 18
    #[cfg(target_os = "windows")]
    const EXDEV: i32 = 17;
    #[cfg(unix)]
    const EXDEV: i32 = 18;

    #[cfg(any(target_os = "windows", unix))]
    {
        err.raw_os_error() == Some(EXDEV)
    }
    #[cfg(not(any(target_os = "windows", unix)))]
    {
        let _ = err;
        false
    }
}

fn dir_stats(dir: &Path) -> Result<(usize, u64), String> {
    let mut count = 0usize;
    let mut bytes = 0u64;
    let entries = fs::read_dir(dir).map_err(|e| format!("读取目录失败 ({}): {e}", dir.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("读取目录项失败 ({}): {e}", dir.display()))?;
        let ft = entry.file_type().map_err(|e| format!("读取文件类型失败: {e}"))?;
        let p = entry.path();
        if ft.is_dir() {
            let (c, b) = dir_stats(&p)?;
            count += c;
            bytes += b;
        } else if ft.is_file() {
            let meta = entry.metadata().map_err(|e| format!("读取文件大小失败 ({}): {e}", p.display()))?;
            count += 1;
            bytes += meta.len();
        }
    }
    Ok((count, bytes))
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<(usize, u64), String> {
    fs::create_dir_all(dst).map_err(|e| format!("创建目标目录失败 ({}): {e}", dst.display()))?;
    let mut count = 0usize;
    let mut bytes = 0u64;
    let entries = fs::read_dir(src).map_err(|e| format!("读取源目录失败 ({}): {e}", src.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("读取源目录项失败 ({}): {e}", src.display()))?;
        let ft = entry.file_type().map_err(|e| format!("读取文件类型失败: {e}"))?;
        let from = entry.path();
        let to = dst.join(entry.file_name());
        if ft.is_dir() {
            let (c, b) = copy_dir_recursive(&from, &to)?;
            count += c;
            bytes += b;
        } else if ft.is_file() {
            let copied = fs::copy(&from, &to)
                .map_err(|e| format!("复制文件失败 ({} → {}): {e}", from.display(), to.display()))?;
            count += 1;
            bytes += copied;
        }
    }
    Ok((count, bytes))
}

/// 移动对象目录：同盘优先 `fs::rename`，跨设备时自动降级为「递归复制 + 数量/字节校验」（暂不删源，待 DB 提交后再清理）
fn move_dir_with_cross_device_fallback(src: &Path, dst: &Path) -> Result<MoveKind, String> {
    match fs::rename(src, dst) {
        Ok(()) => Ok(MoveKind::Renamed),
        Err(e) if is_cross_device_error(&e) => {
            let expected = dir_stats(src)?;
            match copy_dir_recursive(src, dst) {
                Ok(actual) if actual == expected => Ok(MoveKind::Copied),
                Ok(actual) => {
                    let _ = fs::remove_dir_all(dst);
                    Err(format!(
                        "跨盘复制校验不一致 ({} → {}): 源 {:?} vs 目标 {:?}",
                        src.display(),
                        dst.display(),
                        expected,
                        actual
                    ))
                }
                Err(copy_err) => {
                    let _ = fs::remove_dir_all(dst);
                    Err(copy_err)
                }
            }
        }
        Err(e) => Err(format!("迁移目录失败 ({} → {}): {e}", src.display(), dst.display())),
    }
}

pub fn prepare_library_migration(
    db: &Database,
    new_root: &str,
) -> Result<(String, String, Vec<ObjectMigrationPlan>), String> {
    let old_root_raw = get_storage_root(db)
        .ok_or("当前还没有已配置的图库目录。")?;
    let old_root = fs::canonicalize(&old_root_raw)
        .map(|p| strip_win_verbatim(&p.to_string_lossy()).into_owned())
        .unwrap_or(old_root_raw);
    let new_root = fs::canonicalize(new_root)
        .map(|p| strip_win_verbatim(&p.to_string_lossy()).into_owned())
        .unwrap_or_else(|_| strip_win_verbatim(new_root).into_owned());

    if normalize_path(&old_root) == normalize_path(&new_root) {
        return Err("新旧图库目录相同，无需迁移。".to_string());
    }
    if is_relative_to(&new_root, &old_root) || is_relative_to(&old_root, &new_root) {
        return Err("新旧图库目录不能互相包含。".to_string());
    }

    check_writable(&new_root)?;

    let objects = db.get_all_objects(true)?;
    let mut all_images = db.get_all_images_grouped()?;
    let mut plans: Vec<ObjectMigrationPlan> = Vec::new();
    let mut seen_targets: HashSet<String> = HashSet::new();

    for obj in objects {
        let stored_sp = obj.storage_path.as_deref().unwrap_or("").trim();
        if stored_sp.is_empty() {
            return Err(format!("对象\"{}\"缺少存储路径，无法迁移。", obj.name));
        }
        let old_dir = resolve_stored_path(stored_sp, Some(&old_root));
        if !Path::new(&old_dir).is_dir() {
            return Err(format!("对象\"{}\"的目录不存在：\n{old_dir}", obj.name));
        }

        // 目标目录冲突时自动加后缀重命名
        let base_name = Path::new(&old_dir)
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        let mut candidate = base_name.clone();
        let mut counter = 0;
        let new_dir = loop {
            let nd = Path::new(&new_root).join(&candidate);
            let nd_key = normalize_lexical_key(&nd.to_string_lossy());
            if !seen_targets.contains(&nd_key) && !nd.exists() {
                break strip_win_verbatim(&nd.to_string_lossy()).into_owned();
            }
            counter += 1;
            candidate = format!("{base_name} ({counter})");
        };
        seen_targets.insert(normalize_lexical_key(&new_dir));
        let new_dir_stored = to_stored_rel_path(&new_dir, &new_root);

        let images = all_images.remove(&obj.id).unwrap_or_default();
        let image_updates: Vec<ImagePathUpdate> = images
            .into_iter()
            .map(|img| {
                let old_path = resolve_stored_path(&img.filepath, Some(&old_root));
                let new_path = map_path(&old_path, &old_dir, &new_dir);
                let new_stored = to_stored_rel_path(&new_path, &new_root);
                ImagePathUpdate {
                    img_id: img.id,
                    old_path,
                    new_path,
                    new_stored,
                }
            })
            .collect();

        let cover_old = obj
            .cover_image
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(|c| resolve_stored_path(c, Some(&old_root)));
        let cover_new = cover_old.as_ref().map(|c| map_path(c, &old_dir, &new_dir));
        let cover_new_stored = cover_new.as_ref().map(|c| to_stored_rel_path(c, &new_root));

        plans.push(ObjectMigrationPlan {
            obj_id: obj.id,
            name: obj.name,
            old_dir,
            new_dir,
            new_dir_stored,
            cover_old,
            cover_new,
            cover_new_stored,
            image_updates,
        });
    }

    Ok((old_root, new_root, plans))
}

pub type ProgressCb<'a> = Option<&'a dyn Fn(usize, usize, &str)>;

/// 将已移动的目录按逆序恢复原位（Rename 逆序移回，跨盘 Copy 直接清理新拷贝，原目录 untouched），
/// 返回回滚失败的描述列表。
fn rollback_moved_dirs(moved_dirs: &[(String, String, MoveKind)]) -> Vec<String> {
    let mut errors: Vec<String> = Vec::new();
    for (old_dir, new_dir, kind) in moved_dirs.iter().rev() {
        match kind {
            MoveKind::Copied => {
                if Path::new(new_dir).exists() {
                    if let Err(e) = fs::remove_dir_all(new_dir) {
                        errors.push(format!("清理跨盘临时拷贝失败 {new_dir}: {e}"));
                    }
                }
            }
            MoveKind::Renamed => {
                if Path::new(old_dir).exists() {
                    errors.push(format!("{new_dir} → {old_dir}: 原位置已被占用，目录仍留在新根"));
                } else if Path::new(new_dir).exists() {
                    if let Err(e) = fs::rename(new_dir, old_dir) {
                        errors.push(format!("{new_dir} → {old_dir}: {e}"));
                    }
                } else {
                    errors.push(format!("{new_dir}: 已不在新根，无法自动送回 {old_dir}"));
                }
            }
        }
    }
    errors
}

/// 迁移失败的统一出口：先把已移动的目录送回原位，
/// 回滚全部成功时只报原始错误，有失败则附上需手工恢复的清单（.bak 此时保留）
fn migration_failed(err: String, moved_dirs: &[(String, String, MoveKind)]) -> String {
    let rollback_errors = rollback_moved_dirs(moved_dirs);
    if rollback_errors.is_empty() {
        err
    } else {
        format!(
            "{err}\n\n以下目录回滚失败，请手动恢复：\n{}",
            rollback_errors.join("\n")
        )
    }
}

pub fn migrate_library(
    service: &LibraryService,
    new_root: &str,
    progress_cb: ProgressCb,
) -> Result<(usize, Vec<String>), String> {
    // 迁移独占：置位期间导入/删除/修复一律拒绝。下面第②步要在不持 DB 锁的情况下
    // 移动目录，若放任并发写入，它们会按尚未更新的旧 storage_root 落盘，
    // 迁移完成后这些文件就成了库外孤儿。守卫在函数退出（含错误与 panic 展开）时复位。
    let _guard = service.begin_migration()?;

    // ── ① 短锁：出计划 + 备份数据库 ──
    // 备份与计划同处一次持锁内：checkpoint 与复制之间不得有其他写入落进 WAL，
    // 否则 .bak 副本缺数据；备份失败直接中止（此时还没有移动任何目录）。
    // 第三步保障：先写 .bak.tmp 再改名，避免复制中途失败时覆盖上一次完好的备份。
    let (old_root, new_root, plans, backup_path) = {
        let db = service.lock_db();
        let (old_root, new_root, plans) = prepare_library_migration(&db, new_root)?;
        let db_path = db.conn.path().unwrap_or("library.db").to_string();
        let backup_path = format!("{db_path}.bak");
        let tmp_backup = format!("{backup_path}.tmp");
        let backup_result = (|| -> Result<(), String> {
            db.checkpoint()?;
            fs::copy(&db_path, &tmp_backup).map_err(|e| format!("复制数据库失败: {e}"))?;
            fs::rename(&tmp_backup, &backup_path).map_err(|e| format!("备份改名失败: {e}"))?;
            Ok(())
        })();
        if let Err(e) = backup_result {
            let _ = fs::remove_file(&tmp_backup);
            return Err(format!("迁移已中止——创建备份失败：{e}"));
        }
        (old_root, new_root, plans, backup_path)
    };

    let total_steps = (plans.len() * 2 + 1).max(1);
    let mut current_step = 0usize;
    let mut moved_dirs: Vec<(String, String, MoveKind)> = Vec::new();

    // 收集库外路径警告
    let mut warnings: Vec<String> = Vec::new();
    for plan in &plans {
        for update in &plan.image_updates {
            if normalize_lexical_key(&update.old_path) == normalize_lexical_key(&update.new_path) {
                warnings.push(format!("未迁移的图片（库外路径）：{}", update.old_path));
            }
        }
        if let (Some(old), Some(new)) = (&plan.cover_old, &plan.cover_new) {
            if normalize_lexical_key(old) == normalize_lexical_key(new) {
                warnings.push(format!("未迁移的封面（库外路径）：{old}"));
            }
        }
    }
    warnings.dedup();

    let mut emit = |message: &str| {
        current_step += 1;
        if let Some(cb) = progress_cb {
            cb(current_step, total_steps, message);
        }
    };

    // ── ② 无锁：排空在途协议文件读后移动目录（支持跨盘 copy+verify）──
    service.wait_protocol_reads_drained(std::time::Duration::from_secs(5));
    fs::create_dir_all(&new_root).map_err(|e| format!("创建新根目录失败: {e}"))?;

    let rename_result: Result<(), String> = (|| {
        for plan in &plans {
            emit(&format!("正在迁移：{}", plan.name));
            let kind = move_dir_with_cross_device_fallback(
                Path::new(&plan.old_dir),
                Path::new(&plan.new_dir),
            )?;
            moved_dirs.push((plan.old_dir.clone(), plan.new_dir.clone(), kind));
        }
        Ok(())
    })();

    if let Err(e) = rename_result {
        return Err(migration_failed(e, &moved_dirs));
    }

    // ── ③ 短锁：数据库更新（RAII 单事务，写入相对存储路径）──
    let db_result = {
        let db = service.lock_db();
        let tx = match db.conn.unchecked_transaction() {
            Ok(tx) => tx,
            Err(e) => {
                return Err(migration_failed(format!("开始事务失败: {e}"), &moved_dirs));
            }
        };
        let inner: Result<(), String> = (|| {
            for plan in &plans {
                emit(&format!("正在更新数据库：{}", plan.name));
                db.update_object_storage_path(&plan.obj_id, &plan.new_dir_stored)?;
                for update in &plan.image_updates {
                    db.update_image_filepath(&update.img_id, &update.new_stored)?;
                }
                if let Some(new_cover_stored) = &plan.cover_new_stored {
                    db.update_object_cover(&plan.obj_id, new_cover_stored)?;
                }
            }
            db.set_config("storage_root", &new_root)?;
            Ok(())
        })();
        match inner {
            Ok(()) => tx.commit().map_err(|e| format!("提交事务失败: {e}")),
            Err(e) => {
                let _ = tx.rollback();
                Err(e)
            }
        }
    };
    if let Err(e) = db_result {
        return Err(migration_failed(e, &moved_dirs));
    }

    service.update_cached_storage_root(Some(new_root.clone()));

    // DB 已提交：清理跨盘复制模式下的旧源目录（删源失败仅进 warning）
    for (old_dir, _, kind) in &moved_dirs {
        if *kind == MoveKind::Copied && Path::new(old_dir).exists() {
            if let Err(e) = fs::remove_dir_all(old_dir) {
                warnings.push(format!("跨盘迁移后旧目录未能自动删除（可手动清理）：{old_dir}: {e}"));
            }
        }
    }

    emit("迁移完成");

    // 清理旧根的缩略图缓存
    let old_cache = Path::new(&old_root).join(THUMB_CACHE_DIR);
    if old_cache.is_dir() {
        let _ = fs::remove_dir_all(&old_cache);
    }

    // 清理备份（迁移成功才删；失败路径保留 .bak 作为手工恢复手段）
    let _ = fs::remove_file(&backup_path);

    Ok((plans.len(), warnings))
}

// ── 单元测试（对标原 Python 版 test_library_manager 语义）───────────────────
#[cfg(test)]
mod tests {
    use super::*;


    // ── 迁移备份保障测试 ──────────────────────────────────────────────────

    /// 造一个含 2 张图并写入配置的对象库，返回 (svc, 库根目录)
    fn seeded_for_backup(tag: &str) -> (crate::service::LibraryService, std::path::PathBuf, String) {
        use crate::db::Tags;
        let d = std::env::temp_dir().join(format!("ms_test_bk_{tag}_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(d.join("src")).unwrap();
        let img = image::RgbImage::from_pixel(40, 60, image::Rgb([90, 90, 200]));
        img.save(d.join("src/a.png")).unwrap();
        img.save(d.join("src/b.png")).unwrap();
        std::fs::create_dir_all(d.join("storage")).unwrap();
        let svc = crate::service::LibraryService::new(d.join("lib.db").to_str().unwrap()).unwrap();
        let oid = uuid::Uuid::new_v4().to_string();
        svc.import_directory(&oid, "备份对象", &Tags(Default::default()),
            d.join("src").to_str().unwrap(), d.join("storage").to_str().unwrap(),
            true, None, None).unwrap();
        // 迁移前最新写入（大概率仍在 WAL 中未 checkpoint）
        svc.set_config("storage_root", d.join("storage").to_str().unwrap()).unwrap();
        svc.set_config("wal_marker", "最新写入").unwrap();
        (svc, d, oid)
    }

    /// 备份配方（checkpoint + 复制主文件）必须捕获 WAL 中未落盘的最新数据——
    /// 这是迁移备份修复①的核心语义：直接复现 migrate_library 的备份三步并检验副本
    #[test]
    fn backup_recipe_includes_wal_data() {
        let (svc, d, oid) = seeded_for_backup("wal");

        // 复现迁移备份流程：checkpoint → 复制主文件（不复制 -wal）
        let bak = d.join("lib.db.bak");
        {
            let db = svc.db.lock().unwrap_or_else(|p| p.into_inner());
            db.checkpoint().expect("checkpoint 应成功");
        }
        std::fs::copy(d.join("lib.db"), &bak).unwrap();

        // WAL 已被截断（数据在主文件里）
        if let Ok(meta) = std::fs::metadata(d.join("lib.db-wal")) {
            assert_eq!(meta.len(), 0, "checkpoint(TRUNCATE) 后 WAL 应为空");
        }
        // 备份副本包含最近写入的配置与对象数据
        let bak_svc = crate::service::LibraryService::new(bak.to_str().unwrap()).unwrap();
        assert_eq!(bak_svc.get_config("wal_marker").unwrap().as_deref(), Some("最新写入"),
            "备份缺少 WAL 中未 checkpoint 的写入");
        assert!(bak_svc.get_object(&oid).unwrap().is_some(), "备份缺少对象数据");
        // 原库未受影响
        assert!(d.join("storage").join("备份对象").join("a.png").is_file());
    }

    /// 备份创建失败（.bak.tmp 被目录占用导致复制失败）必须中止迁移，
    /// 不移动任何目录、不改动数据库记录
    #[test]
    fn backup_failure_aborts_migration_without_moving_anything() {
        let (svc, d, oid) = seeded_for_backup("abort");
        let new_root = d.join("new_root");
        std::fs::create_dir_all(&new_root).unwrap(); // 新根合法（通过 prepare 校验）
        // 占位：让备份临时文件路径无法写入（复制阶段失败）
        std::fs::create_dir_all(d.join("lib.db.bak.tmp")).unwrap();

        let res = migrate_library(&svc, new_root.to_str().unwrap(), None);
        assert!(res.is_err(), "备份失败必须中止迁移");
        let msg = res.unwrap_err();
        assert!(msg.contains("中止") || msg.contains("备份"), "错误应说明备份中止: {msg}");

        // 未移动任何目录、未建新根、DB 记录仍指旧位置
        // 新根内不应有任何被移入的对象目录（本测试预建了空新根）
        assert_eq!(new_root.read_dir().unwrap().count(), 0, "不应移动任何目录到新根");
        let old_dir = d.join("storage").join("备份对象");
        assert!(old_dir.join("a.png").is_file(), "原目录必须原样保留");
        let obj = svc.get_object(&oid).unwrap().unwrap();
        assert!(obj.storage_path.clone().unwrap().contains("备份对象"), "DB 仍指向旧路径");
    }

    #[test]
    fn check_writable_accepts_writable_dir() {
        let d = std::env::temp_dir().join(format!("ms_test_lm_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&d).unwrap();
        assert!(check_writable(d.to_str().unwrap()).is_ok());
        // 校验后不应留下测试文件
        assert!(!d.join(".manga_shelf_write_test").exists());
    }

    #[test]
    fn check_writable_rejects_missing_dir() {
        let missing = std::env::temp_dir()
            .join(format!("ms_test_lm_none_{}", uuid::Uuid::new_v4()));
        assert!(check_writable(missing.to_str().unwrap()).is_err());
    }

    #[test]
    fn rollback_moved_dirs_restores_positions() {
        let d = std::env::temp_dir().join(format!("ms_test_rb_{}", uuid::Uuid::new_v4()));
        let old_root = d.join("old");
        let new_root = d.join("new");
        fs::create_dir_all(old_root.join("obj1")).unwrap();
        fs::create_dir_all(old_root.join("obj2")).unwrap();
        fs::create_dir_all(&new_root).unwrap();
        fs::rename(old_root.join("obj1"), new_root.join("obj1")).unwrap();
        fs::rename(old_root.join("obj2"), new_root.join("obj2")).unwrap();
        let moved = vec![
            (
                old_root.join("obj1").to_string_lossy().to_string(),
                new_root.join("obj1").to_string_lossy().to_string(),
                MoveKind::Renamed,
            ),
            (
                old_root.join("obj2").to_string_lossy().to_string(),
                new_root.join("obj2").to_string_lossy().to_string(),
                MoveKind::Renamed,
            ),
        ];
        assert!(rollback_moved_dirs(&moved).is_empty());
        assert!(old_root.join("obj1").is_dir(), "obj1 应回到原位");
        assert!(old_root.join("obj2").is_dir(), "obj2 应回到原位");
        assert!(!new_root.join("obj1").exists());
        assert!(!new_root.join("obj2").exists());
        let _ = fs::remove_dir_all(&d);
    }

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

    /// 迁移失败统一出口：先把已移动目录送回原位；回滚受阻时消息需列出待手工恢复项
    #[test]
    fn migration_failed_restores_dirs_and_flags_blocked_rollback() {
        let d = std::env::temp_dir().join(format!("ms_test_mfail_{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(d.join("old/卷一")).unwrap();
        fs::create_dir_all(d.join("new")).unwrap();
        let a_old = d.join("old/卷一").to_string_lossy().to_string();
        let a_new = d.join("new/卷一").to_string_lossy().to_string();

        fs::rename(&a_old, &a_new).unwrap();
        let msg = migration_failed(
            "提交事务失败: simulated".to_string(),
            &[(a_old.clone(), a_new.clone(), MoveKind::Renamed)],
        );
        assert!(Path::new(&a_old).is_dir(), "目录应送回旧根");
        assert!(!Path::new(&a_new).exists(), "新根不应留残留");
        assert!(!msg.contains("回滚失败"), "回滚成功时不应附加清单: {msg}");

        // 受阻路径：旧位置已被占用 → 回滚跳过，消息必须提示手工恢复
        fs::rename(&a_old, &a_new).unwrap();
        fs::create_dir_all(&a_old).unwrap();
        let msg2 = migration_failed("失败".to_string(), &[(a_old.clone(), a_new.clone(), MoveKind::Renamed)]);
        assert!(msg2.contains("请手动恢复"), "回滚受阻必须提示手工恢复: {msg2}");
        let _ = fs::remove_dir_all(&d);
    }

    /// 迁移独占：置位期间二次迁移被拒，且会写文件的命令（导入/删除）一律拒绝。
    /// 第②步移目录不再持 DB 锁，若放任并发写入，它们会按旧 storage_root 落盘
    #[test]
    fn migrating_guard_rejects_writes_and_second_migration() {
        use crate::db::Tags;
        let (svc, d, oid) = seeded_for_backup("guard");
        let guard = svc.begin_migration().unwrap();
        assert!(svc.migrating.load(std::sync::atomic::Ordering::SeqCst));
        assert!(svc.begin_migration().is_err(), "并发迁移应被拒绝");

        let err = svc
            .import_directory(
                &uuid::Uuid::new_v4().to_string(),
                "并发对象",
                &Tags(Default::default()),
                d.join("src").to_str().unwrap(),
                d.join("storage").to_str().unwrap(),
                true,
                None,
                None,
            )
            .unwrap_err();
        assert!(err.contains("迁移"), "导入应被迁移独占拒绝: {err}");
        assert!(
            svc.delete_object(&oid, false, None).is_err(),
            "删除应被迁移独占拒绝"
        );

        drop(guard);
        assert!(!svc.migrating.load(std::sync::atomic::Ordering::SeqCst));
        svc.delete_object(&oid, false, None).unwrap();
    }

    /// migrate_library 成功与失败都必须复位独占位（RAII），
    /// 否则一次失败的迁移会永久锁死导入/删除
    #[test]
    fn migrate_library_always_releases_migration_guard() {
        let (svc, d, _oid) = seeded_for_backup("flag");
        let old_root = d.join("storage");

        let err = migrate_library(&svc, old_root.to_str().unwrap(), None).unwrap_err();
        assert!(err.contains("无需迁移"), "{err}");
        assert!(
            !svc.migrating.load(std::sync::atomic::Ordering::SeqCst),
            "失败退出后独占位应释放"
        );

        let new_root = d.join("new");
        fs::create_dir_all(&new_root).unwrap();
        let (moved, _warnings) =
            migrate_library(&svc, new_root.to_str().unwrap(), None).unwrap();
        assert_eq!(moved, 1);
        assert!(!svc.migrating.load(std::sync::atomic::Ordering::SeqCst));
        let objs = svc.get_all_objects(true).unwrap();
        let sp = objs[0].storage_path.clone().unwrap();
        assert!(
            !sp.starts_with(r"\\?\") && is_relative_to(&sp, new_root.to_str().unwrap()),
            "对象目录应已迁到新根且剥离 \\\\?\\ 前缀: {sp}"
        );
        assert!(!d.join("lib.db.bak").exists(), "成功后应清理备份");
        assert!(new_root.join("备份对象").join("a.png").is_file(), "文件应随目录迁移");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn copy_and_verify_cross_device_dir_and_rollback() {
        let d = std::env::temp_dir().join(format!("ms_test_xdev_{}", uuid::Uuid::new_v4()));
        let src = d.join("src_book");
        let dst = d.join("dst_book");
        fs::create_dir_all(src.join("sub")).unwrap();
        fs::write(src.join("Page01.PNG"), b"abc").unwrap();
        fs::write(src.join("sub/Page02.jpg"), b"defgh").unwrap();

        let expected = dir_stats(&src).unwrap();
        let actual = copy_dir_recursive(&src, &dst).unwrap();
        assert_eq!(expected, actual);
        assert_eq!(actual, (2, 8));

        // Copy 回滚清理新目录、保留原目录
        let errs = rollback_moved_dirs(&[(
            src.to_string_lossy().to_string(),
            dst.to_string_lossy().to_string(),
            MoveKind::Copied,
        )]);
        assert!(errs.is_empty());
        assert!(!dst.exists(), "Copied 回滚应清除新目标");
        assert!(src.join("Page01.PNG").is_file(), "Copied 回滚应保留源目录");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn map_path_preserves_original_filename_casing() {
        let old_dir = if cfg!(target_os = "windows") { r"\\?\C:\Manga\OldBook" } else { "/manga/OldBook" };
        let input = if cfg!(target_os = "windows") { r"c:\manga\oldbook\Chapter01\Page_ABC.PNG" } else { "/manga/OldBook/Chapter01/Page_ABC.PNG" };
        let new_dir = if cfg!(target_os = "windows") { r"D:\Library\NewBook" } else { "/lib/NewBook" };
        let mapped = map_path(input, old_dir, new_dir);
        assert!(mapped.ends_with("Page_ABC.PNG"), "不得破坏文件名原始大小写: {mapped}");
        assert!(mapped.contains("Chapter01"), "不得破坏子目录原始大小写: {mapped}");
    }

    #[test]
    fn to_stored_rel_path_and_resolve_roundtrip_strips_verbatim_prefix() {
        let root = if cfg!(target_os = "windows") { r"\\?\D:\Books" } else { "/mnt/books" };
        let full = if cfg!(target_os = "windows") { r"\\?\d:\books\Series A\Vol 01.PNG" } else { "/mnt/books/Series A/Vol 01.PNG" };
        let rel = to_stored_rel_path(full, root);
        assert_eq!(rel, "Series A/Vol 01.PNG");
        let resolved = resolve_stored_path(&rel, Some(root));
        assert!(!resolved.starts_with(r"\\?\"));
        assert!(resolved.ends_with("Vol 01.PNG"));
    }
}
