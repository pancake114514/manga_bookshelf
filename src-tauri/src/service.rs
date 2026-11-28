//! 业务服务层 — 与 Python 版 services/library_service.py 对等
//!
//! UI/Tauri commands 只依赖本服务，不直接访问 Database。
//! 借助 Mutex<Connection> 实现线程安全（rusqlite Connection 本身不是 Sync）。
//! 加锁一律 unwrap_or_else(|p| p.into_inner())：DB 操作均为单语句/事务级原子操作，
//! 持锁线程 panic 后从毒锁恢复是安全的，避免一次 panic 永久瘫痪整个后端。

use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, RwLock};

use crate::config::is_supported_image;
use crate::db::{AssembledObject, BookmarkRow, Database, ImageRow, SeriesRow, Tags, new_uuid};
use crate::error::AppError;
use crate::file_ops::{
    collect_images, copy_image_keep_name, find_thumb_cover, natural_key,
    sniff_image_file, validate_windows_path_name,
};
use crate::thumbnail::{clear_cached_thumbs, get_thumb_cache_dir};
use crate::library_manager::normalize_path;

/// 封面导入单文件大小上限（64 MB），防 OOM
const MAX_COVER_BYTES: u64 = 64 * 1024 * 1024;

pub struct LibraryService {
    pub db: Mutex<Database>,
    /// 迁移进行中标志。迁移在移目录阶段释放 DB 锁，此标志用来在该窗口内拒绝
    /// 会写文件的命令（导入/删除/修复），否则它们会按旧 storage_root 落盘。
    pub migrating: AtomicBool,
    cached_storage_root: RwLock<Option<String>>,
    active_deletes: AtomicUsize,
    active_imports: AtomicUsize,
    active_fixes: AtomicUsize,
    active_protocol_reads: AtomicUsize,
}

/// 迁移独占守卫：置位成功才返回，离开作用域自动复位（含 panic 展开路径）
pub struct MigrationGuard<'a>(&'a LibraryService);

impl Drop for MigrationGuard<'_> {
    fn drop(&mut self) {
        self.0.migrating.store(false, Ordering::SeqCst);
    }
}

struct ActiveCountGuard<'a>(&'a AtomicUsize);

impl<'a> ActiveCountGuard<'a> {
    fn enter(counter: &'a AtomicUsize) -> Self {
        counter.fetch_add(1, Ordering::SeqCst);
        Self(counter)
    }
}

impl Drop for ActiveCountGuard<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// 协议在途读守卫：在协议工作线程读文件/生成缩略图期间持有，迁移移动目录前会排空它们。
pub struct ProtocolReadGuard<'a>(&'a AtomicUsize);

impl Drop for ProtocolReadGuard<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

// ── 库校验 ──────────────────────────────────────────────────────────────────

/// 对象级校验结果（仅异常对象进入报告）
#[derive(Debug, serde::Serialize)]
pub struct ObjectVerify {
    pub obj_id: String,
    pub name: String,
    pub storage_path: String,
    pub dir_exists: bool,
    pub image_count: usize,
    /// 已登记但文件缺失的图片文件名
    pub missing_images: Vec<String>,
    /// 磁盘存在但未登记的图片文件名
    pub unregistered_files: Vec<String>,
    /// 按与后端一致的语义（先补登记后判空）是否为空对象
    pub effectively_empty: bool,
}

/// 库校验只读报告
#[derive(Debug, serde::Serialize)]
pub struct VerifyReport {
    pub objects_total: usize,
    pub missing_images_total: usize,
    pub unregistered_total: usize,
    pub abnormal: Vec<ObjectVerify>,
    /// 库根下不属于任何对象的目录（可导入）
    pub orphan_dirs: Vec<String>,
}

/// 修复计划（按前端勾选生成；各列表为对象 ID）
#[derive(Debug, Default, serde::Deserialize)]
pub struct VerifyFixPlan {
    #[serde(default)]
    pub remove_missing: Vec<String>,
    #[serde(default)]
    pub remove_empty: Vec<String>,
    #[serde(default)]
    pub register: Vec<String>,
}

/// 修复执行结果
#[derive(Debug, serde::Serialize)]
pub struct VerifyFixResult {
    pub removed_rows: usize,
    pub registered: usize,
    pub removed_objects: usize,
}

/// 校验快照：对象（id、名称、存储路径）与其图片记录（文件名、路径）
type VerifySnapshot = Vec<(String, String, Option<String>, Vec<(String, String)>)>;

/// 对象字段补丁（与 IPC 的三态语义一致）：None = 不改，Some(None) = 清除。
#[derive(Default)]
pub struct ObjectUpdate {
    pub name: Option<String>,
    pub tags: Option<Tags>,
    pub cover_image: Option<String>,
    pub series_name: Option<Option<String>>,
    pub volume: Option<Option<i64>>,
}

impl LibraryService {
    pub fn new(db_path: &str) -> Result<Self, String> {
        let db = Database::open(db_path)?;
        let initial_root = db
            .get_config("storage_root")
            .ok()
            .flatten()
            .filter(|s| !s.trim().is_empty());
        Ok(Self {
            db: Mutex::new(db),
            migrating: AtomicBool::new(false),
            cached_storage_root: RwLock::new(initial_root),
            active_deletes: AtomicUsize::new(0),
            active_imports: AtomicUsize::new(0),
            active_fixes: AtomicUsize::new(0),
            active_protocol_reads: AtomicUsize::new(0),
        })
    }

    pub fn cached_storage_root(&self) -> Option<String> {
        self.cached_storage_root
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    pub(crate) fn update_cached_storage_root(&self, root: Option<String>) {
        let normalized = root.filter(|s| !s.trim().is_empty());
        *self
            .cached_storage_root
            .write()
            .unwrap_or_else(|p| p.into_inner()) = normalized;
    }

    /// 协议层在途读登记：迁移期间拒绝新读请求；登记后再复查 migrating 防竞态窗口。
    pub fn try_begin_protocol_read(&self) -> Option<ProtocolReadGuard<'_>> {
        if self.migrating.load(Ordering::SeqCst) {
            return None;
        }
        let guard = ProtocolReadGuard(&self.active_protocol_reads);
        self.active_protocol_reads.fetch_add(1, Ordering::SeqCst);
        if self.migrating.load(Ordering::SeqCst) {
            return None;
        }
        Some(guard)
    }

    /// 迁移进入移动目录前等待在途协议文件读完成（最多等待 timeout），减少 Windows 文件占用冲突。
    pub(crate) fn wait_protocol_reads_drained(&self, timeout: std::time::Duration) {
        let start = std::time::Instant::now();
        while self.active_protocol_reads.load(Ordering::SeqCst) > 0 && start.elapsed() < timeout {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }

    /// 统一获取 DB 互斥锁：从毒锁恢复时检查并回滚残留未提交事务，避免僵尸事务污染后续操作。
    pub(crate) fn lock_db(&self) -> std::sync::MutexGuard<'_, Database> {
        match self.db.lock() {
            Ok(guard) => guard,
            Err(poisoned) => {
                let guard = poisoned.into_inner();
                if !guard.conn.is_autocommit() {
                    log::error!("检测到 DB 毒锁内存在未提交事务，强制执行 ROLLBACK");
                    let _ = guard.conn.execute_batch("ROLLBACK");
                }
                guard
            }
        }
    }

    /// 检查当前是否有不可静默中断的后台写任务（供窗口关闭拦截统一查询）
    pub fn active_close_blocker(&self) -> Option<&'static str> {
        if self.migrating.load(Ordering::SeqCst) {
            return Some("正在迁移图库，确定退出吗？\n中途退出可能让图库目录与数据库记录不一致。");
        }
        if self.active_deletes.load(Ordering::SeqCst) > 0 {
            return Some("正在删除，确定退出吗？");
        }
        if self.active_imports.load(Ordering::SeqCst) > 0 {
            return Some("正在导入图片，确定退出吗？\n中途退出可能留下未完成的文件或记录。");
        }
        if self.active_fixes.load(Ordering::SeqCst) > 0 {
            return Some("正在执行库校验修复，确定退出吗？");
        }
        None
    }

    /// 占用迁移独占位；已有迁移在跑则拒绝（防并发迁移）。守卫析构时释放。
    pub fn begin_migration(&self) -> Result<MigrationGuard<'_>, String> {
        self.migrating
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .map_err(|_| "图库迁移正在进行中，请等待其完成".to_string())
            .map(|_| MigrationGuard(self))
    }

    /// 会写文件的命令入口守卫：迁移期间一律拒绝，避免按即将废弃的旧根落盘
    fn ensure_not_migrating(&self) -> Result<(), String> {
        if self.migrating.load(Ordering::SeqCst) {
            return Err("图库迁移正在进行中，暂时不能修改图库".to_string());
        }
        Ok(())
    }

    // ── 配置 ───────────────────────────────────────────────────────────────

    pub fn get_config(&self, key: &str) -> Result<Option<String>, String> {
        self.lock_db().get_config(key)
    }

    pub fn set_config(&self, key: &str, value: &str) -> Result<(), String> {
        if key == "storage_root" {
            self.ensure_not_migrating()?;
        }
        let stored_val = if key == "storage_root" {
            crate::library_manager::strip_win_verbatim(value).into_owned()
        } else {
            value.to_string()
        };
        self.lock_db().set_config(key, &stored_val)?;
        if key == "storage_root" {
            self.update_cached_storage_root(Some(stored_val));
        }
        Ok(())
    }

    fn resolve_assembled(&self, mut obj: AssembledObject, root: Option<&str>) -> AssembledObject {
        if let Some(sp) = &obj.storage_path {
            if !sp.trim().is_empty() {
                obj.storage_path = Some(crate::library_manager::resolve_stored_path(sp, root));
            }
        }
        if let Some(cov) = &obj.cover_image {
            if !cov.trim().is_empty() {
                obj.cover_image = Some(crate::library_manager::resolve_stored_path(cov, root));
            }
        }
        if let Some(first) = &obj.first_image {
            if !first.trim().is_empty() {
                obj.first_image = Some(crate::library_manager::resolve_stored_path(first, root));
            }
        }
        obj
    }

    fn resolve_assembled_list(&self, list: Vec<AssembledObject>) -> Vec<AssembledObject> {
        let root = self.cached_storage_root();
        list.into_iter()
            .map(|o| self.resolve_assembled(o, root.as_deref()))
            .collect()
    }

    fn resolve_image(&self, mut img: ImageRow, root: Option<&str>) -> ImageRow {
        img.filepath = crate::library_manager::resolve_stored_path(&img.filepath, root);
        img
    }

    // ── 查询 ───────────────────────────────────────────────────────────────

    pub fn query_objects(
        &self,
        keyword: &str,
        series_names: &[String],
        tag_filters: &HashMap<String, Vec<String>>,
        include_r18: bool,
    ) -> Result<Vec<AssembledObject>, String> {
        let list = self.lock_db().query_objects(
            Some(keyword),
            series_names,
            tag_filters,
            include_r18,
        )?;
        Ok(self.resolve_assembled_list(list))
    }

    #[cfg(test)] // 生产查询统一走 query_objects
    pub fn get_all_objects(&self, include_r18: bool) -> Result<Vec<AssembledObject>, String> {
        let list = self.lock_db().get_all_objects(include_r18)?;
        Ok(self.resolve_assembled_list(list))
    }

    #[cfg(test)] // 生产查询统一走 query_objects
    pub fn search_objects(
        &self,
        keyword: &str,
        include_r18: bool,
    ) -> Result<Vec<AssembledObject>, String> {
        self.query_objects(keyword, &[], &HashMap::new(), include_r18)
    }

    #[cfg(test)] // 生产查询统一走 query_objects
    pub fn search_objects_filtered(
        &self,
        keyword: &str,
        series_names: &[String],
        filters: &HashMap<String, Vec<String>>,
        include_r18: bool,
    ) -> Result<Vec<AssembledObject>, String> {
        self.query_objects(keyword, series_names, filters, include_r18)
    }

    #[cfg(test)] // 生产查询统一走 query_objects
    pub fn filter_by_tags(
        &self,
        filters: &HashMap<String, Vec<String>>,
        include_r18: bool,
    ) -> Result<Vec<AssembledObject>, String> {
        self.query_objects("", &[], filters, include_r18)
    }

    /// 按系列 ID 取全部分卷（详情页分卷导航用）
    pub fn get_series_volumes(
        &self,
        series_id: &str,
        include_r18: bool,
    ) -> Result<Vec<AssembledObject>, String> {
        let list = self.lock_db().get_series_volumes(series_id, include_r18)?;
        Ok(self.resolve_assembled_list(list))
    }

    /// 轻量读取封面与首图路径（协议层专用，免除加载全量标签与全部图片行）
    pub fn get_cover_info(&self, obj_id: &str) -> Result<Option<crate::db::CoverInfo>, String> {
        let info_opt = self.lock_db().get_cover_info(obj_id)?;
        let root = self.cached_storage_root();
        Ok(info_opt.map(|mut info| {
            info.cover_image = info
                .cover_image
                .filter(|s| !s.trim().is_empty())
                .map(|s| crate::library_manager::resolve_stored_path(&s, root.as_deref()));
            info.first_image = info
                .first_image
                .filter(|s| !s.trim().is_empty())
                .map(|s| crate::library_manager::resolve_stored_path(&s, root.as_deref()));
            info
        }))
    }

    pub fn get_object_with_images(
        &self,
        obj_id: &str,
    ) -> Result<Option<(AssembledObject, Vec<ImageRow>)>, String> {
        let pair = {
            let db = self.lock_db();
            let Some(row) = db.get_object_opt(obj_id)? else {
                return Ok(None);
            };
            let tags = db.get_tags(obj_id)?;
            let images = db.get_images(obj_id)?;
            let first_image = images.first().map(|i| i.filepath.clone());
            let image_count = images.len() as i64;
            let assembled = AssembledObject {
                id: row.id,
                obj_type: row.obj_type,
                name: row.name,
                source_path: row.source_path,
                storage_path: row.storage_path,
                cover_image: row.cover_image,
                last_read_idx: row.last_read_idx,
                created_at: row.created_at,
                series_id: row.series_id,
                series_name: row.series_name,
                volume: row.volume,
                tags,
                image_count,
                first_image,
            };
            (assembled, images)
        };
        let root = self.cached_storage_root();
        let assembled = self.resolve_assembled(pair.0, root.as_deref());
        let images = pair
            .1
            .into_iter()
            .map(|img| self.resolve_image(img, root.as_deref()))
            .collect();
        Ok(Some((assembled, images)))
    }

    pub fn get_object(&self, obj_id: &str) -> Result<Option<AssembledObject>, String> {
        Ok(self.get_object_with_images(obj_id)?.map(|(o, _)| o))
    }

    #[cfg(test)] // 生产详情读取统一走 get_object_with_images（单次锁）
    pub fn get_images(&self, obj_id: &str) -> Result<Vec<ImageRow>, String> {
        let rows = self.lock_db().get_images(obj_id)?;
        let root = self.cached_storage_root();
        Ok(rows
            .into_iter()
            .map(|img| self.resolve_image(img, root.as_deref()))
            .collect())
    }

    pub fn get_image_by_id(&self, obj_id: &str, img_id: &str) -> Result<Option<ImageRow>, String> {
        let img = self.lock_db().get_image_by_id(obj_id, img_id)?;
        let root = self.cached_storage_root();
        Ok(img.map(|i| self.resolve_image(i, root.as_deref())))
    }

    /// 清理缩略图缓存（正确性清理 + 总量上限），返回 (删除文件数, 释放字节数)
    pub fn prune_thumbnail_cache(&self) -> Result<(usize, u64), String> {
        let root = self.get_config("storage_root")?.ok_or("图库未配置")?;
        let mut keep: Vec<String> = Vec::new();
        {
            let db = self.lock_db();
            for p in db.get_all_cover_paths()? {
                keep.push(crate::library_manager::resolve_stored_path(&p, Some(&root)));
            }
            for p in db.get_all_image_filepaths()? {
                keep.push(crate::library_manager::resolve_stored_path(&p, Some(&root)));
            }
        }
        let cache_dir = get_thumb_cache_dir(&root);
        Ok(crate::thumbnail::prune_thumb_cache(
            &cache_dir,
            &keep,
            crate::config::THUMB_CACHE_MAX_BYTES,
        ))
    }

    // ── 库校验 ──────────────────────────────────────────────────────────────

    /// 校验库与磁盘的一致性（只读报告，不做任何修改）。
    /// 检查在 db 锁外进行（纯文件系统 stat），不阻塞其他命令。
    pub fn verify_library(&self) -> Result<VerifyReport, String> {
        let root = self.get_config("storage_root")?.ok_or("图库未配置")?;
        if !Path::new(&root).is_dir() {
            return Err(format!("图库目录当前不可访问（外置/网络磁盘未连接？）：{root}"));
        }

        // 短锁快照：一次性按 object_id 批量加载图片，消除 N+1 查询
        let snapshot: VerifySnapshot = {
            let db = self.lock_db();
            let mut img_map = db.get_all_images_grouped()?;
            db.get_all_objects(true)?
                .into_iter()
                .map(|o| {
                    let sp_phys = o
                        .storage_path
                        .as_deref()
                        .filter(|s| !s.trim().is_empty())
                        .map(|s| crate::library_manager::resolve_stored_path(s, Some(&root)));
                    let imgs = img_map
                        .remove(&o.id)
                        .unwrap_or_default()
                        .into_iter()
                        .map(|i| {
                            (
                                i.filename,
                                crate::library_manager::resolve_stored_path(&i.filepath, Some(&root)),
                            )
                        })
                        .collect();
                    (o.id, o.name, sp_phys, imgs)
                })
                .collect()
        };
        let objects_total = snapshot.len();

        let mut abnormal: Vec<ObjectVerify> = Vec::new();
        let mut missing_total = 0usize;
        let mut unreg_total = 0usize;
        let mut known_dirs: std::collections::HashSet<String> = std::collections::HashSet::new();

        let cmp_key = |name: &str| {
            if cfg!(target_os = "windows") {
                name.to_lowercase()
            } else {
                name.to_string()
            }
        };

        for (id, name, storage_path, images) in snapshot {
            let sp = storage_path.clone().unwrap_or_default();
            if !sp.is_empty() {
                known_dirs.insert(normalize_path(&sp));
            }
            let dir_exists = !sp.is_empty() && Path::new(&sp).is_dir();
            let mut missing: Vec<String> = Vec::new();
            let mut unregistered: Vec<String> = Vec::new();
            if dir_exists {
                let registered: std::collections::HashSet<String> =
                    images.iter().map(|(f, _)| cmp_key(f)).collect();
                for (fname, fpath) in &images {
                    if !Path::new(fpath).is_file() {
                        missing.push(fname.clone());
                    }
                }
                // 校验是只读报告：单个目录读不了不应让整份报告失败，但要留痕
                let listed = collect_images(&sp).unwrap_or_else(|e| {
                    log::warn!("校验时读取目录失败，跳过未登记检查：{sp}: {e}");
                    Vec::new()
                });
                for p in listed {
                    let n = Path::new(&p)
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_default();
                    if !registered.contains(&cmp_key(&n)) {
                        unregistered.push(n);
                    }
                }
            } else if !sp.is_empty() {
                // 目录整体缺失：全部已登记图片视为缺失
                missing = images.iter().map(|(f, _)| f.clone()).collect();
            }
            missing_total += missing.len();
            unreg_total += unregistered.len();
            let effectively_empty =
                !dir_exists || (images.len() == missing.len() && unregistered.is_empty());
            if !dir_exists || !missing.is_empty() || !unregistered.is_empty() || images.is_empty() {
                abnormal.push(ObjectVerify {
                    obj_id: id,
                    name,
                    storage_path: sp,
                    dir_exists,
                    image_count: images.len(),
                    missing_images: missing,
                    unregistered_files: unregistered,
                    effectively_empty,
                });
            }
        }

        // 孤儿目录：库根下不属于任何对象的目录（跳过 .thumbcache 等隐藏项）
        let mut orphan_dirs: Vec<String> = Vec::new();
        if let Ok(entries) = fs::read_dir(&root) {
            for e in entries.flatten() {
                let fname = e.file_name().to_string_lossy().to_string();
                if fname.starts_with('.') || !e.path().is_dir() {
                    continue;
                }
                let norm = normalize_path(&e.path().to_string_lossy());
                if !known_dirs.contains(&norm) {
                    orphan_dirs.push(fname);
                }
            }
        }

        Ok(VerifyReport {
            objects_total,
            missing_images_total: missing_total,
            unregistered_total: unreg_total,
            abnormal,
            orphan_dirs,
        })
    }

    /// 应用库校验修复。三类操作均为幂等（执行时以磁盘/DB 现状复查为准），
    /// 顺序：移除失效记录 → 补登记 → 删除空对象（空判定基于前两步之后的状态）。
    /// 所有磁盘 stat / read_dir 均在 DB 锁外完成，不阻塞其他命令。
    pub fn apply_verify_fixes(&self, plan: &VerifyFixPlan) -> Result<VerifyFixResult, String> {
        self.ensure_not_migrating()?;
        let _fix_guard = ActiveCountGuard::enter(&self.active_fixes);
        let root = self.get_config("storage_root")?;
        let mut removed_rows = 0usize;
        let mut registered = 0usize;
        let mut removed_objects = 0usize;

        let cmp_key = |name: &str| {
            if cfg!(target_os = "windows") {
                name.to_lowercase()
            } else {
                name.to_string()
            }
        };

        // ① 移除缺失图片行（锁内快照 → 锁外判存在 → 锁内删行）
        for obj_id in &plan.remove_missing {
            let candidates: Vec<(String, String)> = {
                let db = self.lock_db();
                db.get_images(obj_id)?
                    .into_iter()
                    .map(|i| {
                        (
                            i.id,
                            crate::library_manager::resolve_stored_path(&i.filepath, root.as_deref()),
                        )
                    })
                    .collect()
            };
            let targets: Vec<String> = candidates
                .into_iter()
                .filter(|(_, fp)| !Path::new(fp).is_file())
                .map(|(id, _)| id)
                .collect();
            if targets.is_empty() {
                continue;
            }
            let db = self.lock_db();
            for img_id in &targets {
                db.delete_image(img_id)?;
                removed_rows += 1;
            }
        }

        // ② 补登记未登记文件（锁内拿目录 → 锁外读盘 → 锁内写相对路径入库）
        for obj_id in &plan.register {
            let sp = {
                let db = self.lock_db();
                db.get_object_opt(obj_id)?
                    .and_then(|o| o.storage_path)
                    .filter(|s| !s.trim().is_empty())
                    .map(|s| crate::library_manager::resolve_stored_path(&s, root.as_deref()))
            };
            let Some(sp) = sp else {
                continue;
            };
            if !Path::new(&sp).is_dir() {
                continue;
            }
            let listed = collect_images(&sp)?;
            let db = self.lock_db();
            let tx = db
                .conn
                .unchecked_transaction()
                .map_err(|e| format!("开启补登记事务失败: {e}"))?;
            let inner: Result<usize, String> = (|| {
                let registered_names: std::collections::HashSet<String> = db
                    .get_images(obj_id)?
                    .into_iter()
                    .map(|i| cmp_key(&i.filename))
                    .collect();
                let mut next_order = db.next_sort_order(obj_id)?;
                let mut added = 0usize;
                for p in &listed {
                    let fname = Path::new(p)
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_default();
                    if registered_names.contains(&cmp_key(&fname)) {
                        continue;
                    }
                    let stored_fp = match root.as_deref() {
                        Some(r) => crate::library_manager::to_stored_rel_path(p, r),
                        None => p.clone(),
                    };
                    db.add_image(&new_uuid(), obj_id, &fname, &stored_fp, next_order)?;
                    next_order += 1;
                    added += 1;
                }
                Ok(added)
            })();
            match inner {
                Ok(added) => {
                    tx.commit().map_err(|e| format!("提交补登记事务失败: {e}"))?;
                    registered += added;
                }
                Err(e) => {
                    let _ = tx.rollback();
                    return Err(e);
                }
            }
        }

        // ③ 删除已无有效图片的对象（锁内取快照 → 锁外复查磁盘 → 确认空后再删记录）
        for obj_id in &plan.remove_empty {
            let snap: Option<(String, Vec<String>)> = {
                let db = self.lock_db();
                match db.get_object_opt(obj_id)? {
                    None => None,
                    Some(o) => {
                        let sp = o
                            .storage_path
                            .as_deref()
                            .filter(|s| !s.trim().is_empty())
                            .map(|s| crate::library_manager::resolve_stored_path(s, root.as_deref()))
                            .unwrap_or_default();
                        let paths = db
                            .get_images(obj_id)?
                            .into_iter()
                            .map(|i| crate::library_manager::resolve_stored_path(&i.filepath, root.as_deref()))
                            .collect();
                        Some((sp, paths))
                    }
                }
            };
            let empty = match snap {
                None => false,
                Some((sp, paths)) => {
                    sp.trim().is_empty()
                        || !Path::new(&sp).is_dir()
                        || paths.iter().all(|fp| !Path::new(fp).is_file())
                }
            };
            if empty {
                self.delete_object(obj_id, false, root.as_deref())?;
                removed_objects += 1;
            }
        }

        Ok(VerifyFixResult {
            removed_rows,
            registered,
            removed_objects,
        })
    }

    pub fn get_all_tag_values(&self, categories: &[&str]) -> Result<HashMap<String, Vec<String>>, String> {
        self.lock_db().get_all_tag_values_grouped(categories)
    }

    #[cfg(test)]
    pub fn get_tag_values(&self, category: &str) -> Result<Vec<String>, String> {
        self.lock_db().get_all_tag_values(category)
    }

    /// 返回对象封面路径；未设置封面时取第一张图片
    #[cfg(test)]
    pub fn resolve_cover(&self, obj: &AssembledObject) -> Option<String> {
        let cover = obj.cover_image.as_ref().filter(|p| Path::new(p).is_file());
        if cover.is_some() {
            return cover.cloned();
        }
        let first = obj.first_image.as_ref().filter(|p| Path::new(p).is_file());
        if first.is_some() {
            return first.cloned();
        }
        // fallback: query DB
        if let Ok(images) = self.get_images(&obj.id) {
            if let Some(img) = images.first() {
                if Path::new(&img.filepath).is_file() {
                    return Some(img.filepath.clone());
                }
            }
        }
        None
    }

    // ── 变更 ───────────────────────────────────────────────────────────────

    /// 改名的内部实现（调用方已持锁，可在事务内复用）
    fn apply_rename(db: &Database, obj_id: &str, name: &str) -> Result<(), String> {
        // 名称参与后续追加导入的目录重建（resolve_append_target_dir），变更前必须校验；
        // 但未改名时直接放行：历史对象名可能含旧版本允许的字符，
        // 用户只改标签/系列时不应因为名称校验而整单失败
        if db.get_object_opt(obj_id)?.map(|o| o.name == name).unwrap_or(false) {
            return Ok(());
        }
        validate_windows_path_name(name)?;
        db.update_object_name(obj_id, name)
    }

    #[cfg(test)] // 生产路径统一走 update_object（单事务），此入口仅测试使用
    pub fn update_object_name(&self, obj_id: &str, name: &str) -> Result<(), String> {
        let db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        Self::apply_rename(&db, obj_id, name)
    }

    /// 单事务更新对象：系列/卷号、名称、标签、封面要么全部生效，要么全部不落库。
    /// 原实现是四次独立提交，中途失败会留下"部分保存成功"。
    pub fn update_object(&self, obj_id: &str, patch: ObjectUpdate) -> Result<(), String> {
        self.ensure_not_migrating()?;
        let db = self.lock_db();
        let obj = db.get_object_opt(obj_id)?.ok_or("对象不存在".to_string())?;
        let storage_root = db
            .get_config("storage_root")?
            .filter(|s| !s.trim().is_empty())
            .map(|s| crate::library_manager::strip_win_verbatim(&s).into_owned());
        let resolved_cover = if let Some(cover) = patch.cover_image.as_deref() {
            let sp_raw = obj
                .storage_path
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .ok_or("对象缺少存储目录，无法校验封面路径".to_string())?;
            let sp = crate::library_manager::resolve_stored_path(sp_raw, storage_root.as_deref());
            let cover_phys =
                crate::library_manager::resolve_stored_path(cover, storage_root.as_deref());
            if !Path::new(&cover_phys).is_file() || !is_supported_image(&cover_phys) {
                return Err("封面必须是受支持的图片文件".to_string());
            }
            if !crate::library_manager::is_relative_to(&cover_phys, &sp) {
                return Err("封面路径必须位于当前对象存储目录之内".to_string());
            }
            if let Some(root) = storage_root.as_deref() {
                if !crate::library_manager::is_relative_to(&cover_phys, root) {
                    return Err("封面路径超出图库根目录".to_string());
                }
            }
            let stored = match storage_root.as_deref() {
                Some(r) => crate::library_manager::to_stored_rel_path(&cover_phys, r),
                None => cover_phys,
            };
            Some(stored)
        } else {
            None
        };
        let tx = db
            .conn
            .unchecked_transaction()
            .map_err(|e| format!("开启事务失败: {e}"))?;
        let result: Result<(), String> = (|| {
            if patch.series_name.is_some() || patch.volume.is_some() {
                let series_name = patch.series_name.clone().unwrap_or(obj.series_name.clone());
                let volume = patch.volume.unwrap_or(obj.volume);
                Self::apply_series(&db, obj_id, series_name.as_deref(), volume)?;
            }
            if let Some(name) = patch.name.as_deref() {
                Self::apply_rename(&db, obj_id, name)?;
            }
            if let Some(tags) = patch.tags.as_ref() {
                // 用不自开事务的版本：外层已开启事务，set_tags 会因嵌套而失败
                db.write_tags_in_tx(obj_id, tags)?;
            }
            if let Some(stored_cover) = resolved_cover.as_deref() {
                db.update_object_cover(obj_id, stored_cover)?;
            }
            Ok(())
        })();
        match result {
            Ok(()) => tx.commit().map_err(|e| format!("提交事务失败: {e}")),
            Err(e) => {
                let _ = tx.rollback();
                Err(e)
            }
        }
    }

    /// 从用户选定的外部或本地图片设置封面：校验扩展名/魔数/大小上限后复制到对象目录为 `.cover_<id>.<ext>`，
    /// 随后更新数据库（写入相对路径）并清理旧的 `.cover_*` 文件与旧缩略图缓存。
    pub fn set_cover_from_file(&self, obj_id: &str, source_path: &str) -> Result<(), AppError> {
        self.ensure_not_migrating().map_err(AppError::migrating)?;
        let src = Path::new(source_path);
        if !src.is_file() {
            return Err(AppError::not_found(format!("封面文件不存在：{source_path}")));
        }
        let meta = fs::metadata(src)
            .map_err(|e| AppError::io(format!("读取封面文件信息失败: {e}")))?;
        if meta.len() > MAX_COVER_BYTES {
            return Err(AppError::validation("封面文件过大（上限 64 MB）"));
        }
        if !is_supported_image(source_path) {
            return Err(AppError::validation("不支持的封面图片格式"));
        }
        let sniffed = sniff_image_file(src).map_err(AppError::io)?;
        if sniffed.is_none() {
            return Err(AppError::validation("文件内容不是有效的图片格式"));
        }
        let ext = src
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_lowercase())
            .filter(|e| !e.is_empty())
            .ok_or_else(|| AppError::validation("封面文件缺少有效扩展名"))?;

        let (sp, root, old_cover) = {
            let db = self.lock_db();
            let obj = db
                .get_object_opt(obj_id)
                .map_err(AppError::database)?
                .ok_or_else(|| AppError::not_found("对象不存在"))?;
            let root = db
                .get_config("storage_root")
                .map_err(AppError::database)?
                .filter(|s| !s.trim().is_empty())
                .map(|s| crate::library_manager::strip_win_verbatim(&s).into_owned())
                .ok_or_else(|| AppError::validation("图库未配置"))?;
            let sp_raw = obj
                .storage_path
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .ok_or_else(|| AppError::not_found("该对象没有存储目录"))?;
            let sp = crate::library_manager::resolve_stored_path(sp_raw, Some(&root));
            if !Path::new(&sp).is_dir() {
                return Err(AppError::not_found(format!("对象存储目录不存在：{sp}")));
            }
            if !crate::library_manager::is_relative_to(&sp, &root) {
                return Err(AppError::permission_denied("对象存储目录超出图库根目录"));
            }
            let old_cover = obj
                .cover_image
                .filter(|s| !s.trim().is_empty())
                .map(|c| crate::library_manager::resolve_stored_path(&c, Some(&root)));
            (sp, root, old_cover)
        };

        let short_id = &new_uuid()[..8];
        let dest = Path::new(&sp).join(format!(".cover_{short_id}.{ext}"));
        fs::copy(src, &dest).map_err(|e| AppError::io(format!("复制封面文件失败: {e}")))?;
        let dest_str = dest.to_string_lossy().to_string();
        let stored_cover = crate::library_manager::to_stored_rel_path(&dest_str, &root);

        {
            let db = self.lock_db();
            if let Err(e) = db.update_object_cover(obj_id, &stored_cover) {
                let _ = fs::remove_file(&dest);
                return Err(AppError::database(e));
            }
        }

        if let Some(old) = old_cover {
            let cache_dir = get_thumb_cache_dir(&root);
            clear_cached_thumbs(&cache_dir, std::slice::from_ref(&old));
            let old_is_managed_cover = Path::new(&old)
                .file_name()
                .and_then(|n| n.to_str())
                .map(|n| n.starts_with(".cover_"))
                .unwrap_or(false);
            if old != dest_str
                && old_is_managed_cover
                && crate::library_manager::is_relative_to(&old, &sp)
            {
                let _ = fs::remove_file(&old);
            }
        }
        Ok(())
    }

    #[cfg(test)] // 生产路径统一走 update_object（单事务），此入口仅测试使用
    pub fn set_object_tags(&self, obj_id: &str, tags: &Tags) -> Result<(), String> {
        self.lock_db().set_tags(obj_id, tags)
    }

    #[cfg(test)] // 同上：仅测试使用
    pub fn update_object_cover(&self, obj_id: &str, cover_image: &str) -> Result<(), String> {
        self.lock_db().update_object_cover(obj_id, cover_image)
    }

    pub fn update_last_read(&self, obj_id: &str, idx: i64) -> Result<(), String> {
        self.ensure_not_migrating()?;
        self.lock_db().update_last_read(obj_id, idx)
    }

    // ── 系列 ───────────────────────────────────────────────────────────────

    pub fn list_series(&self, include_r18: bool) -> Result<Vec<SeriesRow>, String> {
        let mut rows = self.lock_db().list_series(include_r18)?;
        let root = self.cached_storage_root();
        for r in &mut rows {
            if let Some(cov) = &r.first_cover {
                if !cov.trim().is_empty() {
                    r.first_cover = Some(crate::library_manager::resolve_stored_path(cov, root.as_deref()));
                }
            }
        }
        Ok(rows)
    }

    /// 设置对象所属系列与卷号。
    /// series_name 为 None/空串 → series_id 置 NULL 且连带清除 volume；非空 → 按名查找或创建系列。
    /// 调用方若只想改卷号，应先读取当前 series_name 一并传入以保持不变。
    /// 系列/卷号写入的内部实现（调用方已持锁，可在事务内复用）
    fn apply_series(
        db: &Database,
        obj_id: &str,
        series_name: Option<&str>,
        volume: Option<i64>,
    ) -> Result<(), String> {
        let series_id = match series_name.filter(|s| !s.is_empty()) {
            Some(name) => Some(db.get_or_create_series_by_name(name)?),
            None => None,
        };
        let effective_vol = if series_id.is_some() { volume } else { None };
        // 卷号查重：同系列同卷号不允许重复占用
        if let (Some(sid), Some(vol)) = (&series_id, effective_vol) {
            if let Some(other) = db.find_series_volume_conflict(sid, vol, obj_id)? {
                return Err(format!("该系列已存在卷 {vol}：「{other}」，请使用其他卷号"));
            }
        }
        db.set_object_series(obj_id, series_id.as_deref(), effective_vol)?;
        // 对象移出原系列后，原系列可能已无引用——顺手清理空系列
        db.prune_empty_series()?;
        Ok(())
    }

    #[cfg(test)] // 同上：仅测试使用
    pub fn set_series_for_object(
        &self,
        obj_id: &str,
        series_name: Option<&str>,
        volume: Option<i64>,
    ) -> Result<(), String> {
        self.ensure_not_migrating()?;
        let db = self.lock_db();
        Self::apply_series(&db, obj_id, series_name, volume)
    }

    // ── 书签 ───────────────────────────────────────────────────────────────

    pub fn list_bookmarks(&self, obj_id: &str) -> Result<Vec<BookmarkRow>, String> {
        self.lock_db().list_bookmarks(obj_id)
    }

    pub fn add_bookmark(
        &self,
        obj_id: &str,
        idx: i64,
        note: Option<&str>,
    ) -> Result<BookmarkRow, String> {
        self.ensure_not_migrating()?;
        self.lock_db().add_bookmark(obj_id, idx, note)
    }

    pub fn remove_bookmark(&self, id: i64) -> Result<(), String> {
        self.ensure_not_migrating()?;
        self.lock_db().remove_bookmark(id)
    }

    /// 检查存储路径是否已被（其他）对象占用（索引初筛 + 词法规范化，锁内不触盘 canonicalize）
    /// 注意：调用方必须已持有 db 锁（对 std::sync::Mutex 重入加锁会死锁）
    fn storage_path_taken(
        db: &Database,
        path: &str,
        storage_root: Option<&str>,
        exclude_id: Option<&str>,
    ) -> bool {
        let resolved_target = crate::library_manager::resolve_stored_path(path, storage_root);
        let target_key = crate::library_manager::normalize_lexical_key(&resolved_target);
        let target_rel = storage_root
            .map(str::trim)
            .filter(|r| !r.is_empty())
            .map(|r| crate::library_manager::to_stored_rel_path(&resolved_target, r));

        if let Some(rel) = target_rel.as_deref() {
            if let Ok(mut stmt) = db
                .conn
                .prepare("SELECT id FROM objects WHERE LOWER(storage_path) = LOWER(?1)")
            {
                if let Ok(rows) = stmt.query_map([rel], |r| r.get::<_, String>(0)) {
                    for oid in rows.flatten() {
                        if exclude_id.is_none() || exclude_id != Some(oid.as_str()) {
                            return true;
                        }
                    }
                }
            }
        }

        let mut stmt = match db.conn.prepare(
            "SELECT id, storage_path FROM objects WHERE storage_path IS NOT NULL AND storage_path != ''",
        ) {
            Ok(s) => s,
            Err(_) => return false,
        };
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                ))
            })
            .ok();
        if let Some(rows) = rows {
            for r in rows.flatten() {
                let (oid, sp) = r;
                if exclude_id == Some(oid.as_str()) {
                    continue;
                }
                let sp_phys = crate::library_manager::resolve_stored_path(&sp, storage_root);
                if crate::library_manager::normalize_lexical_key(&sp_phys) == target_key {
                    return true;
                }
            }
        }
        false
    }

    /// 删除对象（DB + 可选本地文件 + 缩略图缓存）。
    /// 返回警告列表：文件删除失败、共享目录跳过等不阻断删除（DB 记录已删干净），
    /// 仅作为提示透出给前端。
    pub fn delete_object(
        &self,
        obj_id: &str,
        delete_files: bool,
        storage_root: Option<&str>,
    ) -> Result<Vec<String>, String> {
        self.ensure_not_migrating()?;
        let _del_guard = ActiveCountGuard::enter(&self.active_deletes);

        let (thumb_cleanup, disk_delete_plan) = {
            let db = self.lock_db();
            let obj = db.get_object_opt(obj_id)?;

            // 严格 Fail-Closed 读取权威 storage_root，不回退到 sp.parent()
            let root = match storage_root {
                Some(r) if !r.trim().is_empty() => {
                    Some(crate::library_manager::strip_win_verbatim(r).into_owned())
                }
                _ => db
                    .get_config("storage_root")?
                    .filter(|s| !s.trim().is_empty())
                    .map(|s| crate::library_manager::strip_win_verbatim(&s).into_owned()),
            };

            let thumb_cleanup = if let (Some(obj), Some(root)) = (&obj, &root) {
                let cache_dir = get_thumb_cache_dir(root);
                let mut paths: Vec<String> = Vec::new();
                if let Some(cover) = &obj.cover_image {
                    paths.push(crate::library_manager::resolve_stored_path(cover, Some(root)));
                }
                if let Ok(images) = db.get_images(obj_id) {
                    paths.extend(
                        images
                            .iter()
                            .map(|i| crate::library_manager::resolve_stored_path(&i.filepath, Some(root))),
                    );
                }
                Some((cache_dir, paths))
            } else {
                None
            };

            // 删除对象（tags / images 通过外键 CASCADE 一并删除）
            db.delete_object(obj_id)?;
            // 对象可能是其系列的最后一卷——顺手清理零引用系列
            db.prune_empty_series()?;

            // 先在锁内完成路径解析、归属与共享判定，慢速文件系统清理放锁外执行
            let disk_delete_plan = if delete_files {
                obj.as_ref()
                    .and_then(|o| o.storage_path.as_deref())
                    .filter(|s| !s.trim().is_empty())
                    .map(|sp_stored| {
                        let sp_phys =
                            crate::library_manager::resolve_stored_path(sp_stored, root.as_deref());
                        let inside_root = root
                            .as_deref()
                            .map(|r| crate::library_manager::is_relative_to(&sp_phys, r))
                            .unwrap_or(false);
                        let shared = if inside_root {
                            Self::storage_path_taken(&db, &sp_phys, root.as_deref(), None)
                        } else {
                            false
                        };
                        (sp_phys, root.is_some(), inside_root, shared)
                    })
            } else {
                None
            };

            (thumb_cleanup, disk_delete_plan)
        };

        // 缩略图清理与物理删除均在锁外执行，避免阻塞并发读请求
        if let Some((cache_dir, paths)) = thumb_cleanup {
            clear_cached_thumbs(&cache_dir, &paths);
        }

        // 物理删除文件（失败/跳过不回滚：DB 已删干净，仅向用户提示残留）
        let mut warnings: Vec<String> = Vec::new();
        if let Some((sp, has_root, inside_root, shared)) = disk_delete_plan {
            if !has_root {
                log::warn!("对象 {} 缺少权威库根，跳过物理删除: {}", obj_id, sp);
                warnings.push(format!("存储目录不在库根内或库根未配置，已跳过物理删除：{sp}"));
            } else if Path::new(&sp).is_dir() {
                if !inside_root {
                    log::warn!(
                        "对象 {} 的存储目录不在库根内或库根未配置，跳过物理删除: {}",
                        obj_id,
                        sp
                    );
                    warnings.push(format!(
                        "存储目录不在库根内或库根未配置，已跳过物理删除：{sp}"
                    ));
                } else if !shared {
                    if let Err(e) = fs::remove_dir_all(&sp) {
                        log::warn!("对象 {} 的本地文件删除失败: {sp}: {e}", obj_id);
                        warnings.push(format!(
                            "本地文件删除失败（可能被其他程序占用）：{sp}"
                        ));
                    }
                } else {
                    log::warn!(
                        "对象 {} 的存储目录与其他对象共享，跳过物理删除: {}",
                        obj_id,
                        sp
                    );
                    warnings.push(format!("存储目录与其他对象共享，已跳过物理删除：{sp}"));
                }
            }
        }
        Ok(warnings)
    }

    // ── 导入 ───────────────────────────────────────────────────────────────

    /// 追加导入时解析目标物理目录（必要时按对象名重建，DB 内保存相对路径）。
    /// db 由调用方持锁传入（本函数在导入流程的短锁阶段内调用）
    fn resolve_append_target_dir(
        db: &Database,
        obj_id: &str,
        _obj_name: &str,
        storage_root: &str,
    ) -> Result<String, String> {
        let clean_root = crate::library_manager::strip_win_verbatim(storage_root);
        let obj = db
            .get_object_opt(obj_id)?
            .ok_or_else(|| format!("对象不存在：{obj_id}"))?;
        let storage_path_stored = obj
            .storage_path
            .as_deref()
            .map(|s| s.trim().to_string())
            .unwrap_or_default();

        if !storage_path_stored.is_empty() {
            let resolved =
                crate::library_manager::resolve_stored_path(&storage_path_stored, Some(&clean_root));
            if Path::new(&resolved).is_dir() {
                return Ok(resolved);
            }
        }

        // 重建
        let name = obj.name.as_str();
        // 对象名可能来自旧版本/历史数据，重建目录前同样必须校验
        validate_windows_path_name(name)?;
        let rebuilt = Path::new(clean_root.as_ref())
            .join(name)
            .to_string_lossy()
            .to_string();
        if Self::storage_path_taken(db, &rebuilt, Some(&clean_root), Some(obj_id)) {
            return Err(format!("存储目录已被其他对象占用，无法重建：{rebuilt}"));
        }
        fs::create_dir_all(&rebuilt).map_err(|e| format!("创建目录失败: {e}"))?;
        let stored_rebuilt = crate::library_manager::to_stored_rel_path(&rebuilt, &clean_root);
        db.update_object_storage_path(obj_id, &stored_rebuilt)?;
        Ok(rebuilt)
    }

    /// 导入整个目录到 storage_root 下。返回 (成功数, 失败数)。
    ///
    /// 执行分三段，把慢速文件 IO 排除在 db 锁之外，导入期间其他命令不被阻塞：
    /// ① 短锁：建对象/标签，或解析追加目标目录；
    /// ② 无锁：复制文件（支持取消/进度回调）；
    /// ③ 短锁：图片记录入库 + 封面（写入相对路径）。
    /// 任一步失败统一走回滚，不残留半成品对象/目录/文件。
    #[allow(clippy::too_many_arguments)]  // 参数组与 Python 版导入语义一一对应
    pub fn import_directory(
        &self,
        obj_id: &str,
        name: &str,
        tags: &Tags,
        source_dir: &str,
        storage_root: &str,
        is_new: bool,
        progress_cb: Option<&dyn Fn(usize, usize)>,
        cancel_check: Option<&dyn Fn() -> bool>,
    ) -> Result<(i64, i64), String> {
        if !Path::new(source_dir).is_dir() {
            return Err(format!("源目录不存在：{source_dir}"));
        }
        self.ensure_not_migrating()?;
        let _import_guard = ActiveCountGuard::enter(&self.active_imports);
        let clean_root = crate::library_manager::strip_win_verbatim(storage_root).into_owned();

        let mut created_object = false;
        let mut created_dir = false;
        let mut created_images: Vec<(String, String)> = Vec::new();
        let mut copied_files: Vec<String> = Vec::new();
        let mut storage_obj_dir = String::new();

        let result: Result<(i64, i64), String> = (|| {
            // ── ① 短锁：建对象，或解析追加目标 ──
            if is_new {
                // 服务层必须自己校验：IPC 可绕过前端的 validate_name 直接调用本命令，
                // 未校验的 name 含 ".." 或路径分隔符时 join 会逃出库根
                validate_windows_path_name(name)?;
                let db = self.lock_db();
                let dir = Path::new(&clean_root)
                    .join(name)
                    .to_string_lossy()
                    .to_string();
                if Self::storage_path_taken(&db, &dir, Some(&clean_root), None) {
                    return Err(format!("存储目录已被其他对象占用：{name}"));
                }
                // M4 防御：库根下已存在同名非空目录
                if Path::new(&dir).is_dir()
                    && fs::read_dir(&dir)
                        .map(|mut d| d.next().is_some())
                        .unwrap_or(false)
                {
                    return Err(format!(
                        "目录已存在且非空（不属于任何对象），为避免误删其中文件已拒绝导入：{dir}"
                    ));
                }
                let dir_existed = Path::new(&dir).is_dir();
                created_dir = !dir_existed;
                fs::create_dir_all(&dir)
                    .map_err(|e| format!("创建存储目录失败: {e}"))?;

                let stored_dir = crate::library_manager::to_stored_rel_path(&dir, &clean_root);
                if !db.create_object(obj_id, "directory", name, source_dir, &stored_dir)? {
                    // ID 冲突：目录是我们刚建的，直接清理并复位标记
                    if created_dir {
                        let _ = fs::remove_dir_all(&dir);
                        created_dir = false;
                    }
                    return Err(format!("对象 ID 冲突，创建失败：{obj_id}"));
                }
                created_object = true;
                db.set_tags(obj_id, tags)?;
                storage_obj_dir = dir;
            } else {
                let db = self.lock_db();
                storage_obj_dir =
                    Self::resolve_append_target_dir(&db, obj_id, name, &clean_root)?;
            }

            // ── ② 无锁：复制文件（慢 IO），支持取消/进度 ──
            let images = collect_images(source_dir)?;
            let total = images.len();

            // .thumb 封面：源目录存在 .thumb 文件时，复制进存储目录（保持
            // dot 前缀命名，collect_images 的隐藏过滤保证它不进正文），
            // 并记为该对象封面。复制失败仅记录警告，不影响导入。
            let mut thumb_cover: Option<String> = None;
            if is_new {
                if let Some(src_thumb) = find_thumb_cover(source_dir) {
                    match copy_image_keep_name(&src_thumb, &storage_obj_dir) {
                        Some((_, dest)) => {
                            copied_files.push(dest.clone());
                            thumb_cover = Some(dest);
                        }
                        None => log::warn!(".thumb 封面复制失败: {src_thumb}"),
                    }
                }
            }

            let mut rows: Vec<(String, String)> = Vec::new(); // (filename, dest)
            let mut ok: i64 = 0;
            let mut fail: i64 = 0;

            for (i, src) in images.iter().enumerate() {
                // 检查取消（已复制文件由外层统一回滚清理）
                if let Some(cancel) = cancel_check {
                    if cancel() {
                        return Err("导入已取消".to_string());
                    }
                }

                if let Some((filename, dest)) = copy_image_keep_name(src, &storage_obj_dir) {
                    copied_files.push(dest.clone());
                    rows.push((filename, dest));
                    ok += 1;
                } else {
                    fail += 1;
                }

                if let Some(cb) = progress_cb {
                    cb(i + 1, total);
                }
            }

            let thumb_cover_file = thumb_cover.filter(|p| Path::new(p).is_file());

            // ── ③ 短锁：事务性入库（写入相对路径）+ 封面 ──
            let db = self.lock_db();
            let tx = db.conn.unchecked_transaction().map_err(|e| e.to_string())?;
            let sort_start = db.next_sort_order(obj_id)?;
            for (i, (filename, dest)) in rows.iter().enumerate() {
                let img_id = new_uuid();
                let stored_fp = crate::library_manager::to_stored_rel_path(dest, &clean_root);
                db.add_image(&img_id, obj_id, filename, &stored_fp, sort_start + i as i64)?;
                created_images.push((img_id, dest.clone()));
            }

            // 新建对象默认用第一张图作为封面；若导入了 .thumb 文件则优先用它
            if is_new {
                let images = db.get_images(obj_id)?;
                let obj = db.get_object_opt(obj_id)?;
                if let (Some(first_img), Some(obj)) = (images.first(), obj) {
                    if obj.cover_image.is_none() {
                        let first_phys = crate::library_manager::resolve_stored_path(
                            &first_img.filepath,
                            Some(&clean_root),
                        );
                        let cover_phys = thumb_cover_file.as_deref().unwrap_or(&first_phys);
                        let stored_cover =
                            crate::library_manager::to_stored_rel_path(cover_phys, &clean_root);
                        db.update_object_cover(obj_id, &stored_cover)?;
                    }
                }
            }
            tx.commit().map_err(|e| e.to_string())?;

            Ok((ok, fail))
        })();

        match result {
            Ok(r) => Ok(r),
            Err(e) => {
                self.rollback_import(
                    obj_id,
                    created_object,
                    created_dir,
                    &storage_obj_dir,
                    &created_images,
                    &copied_files,
                );
                Err(e)
            }
        }
    }

    /// 导入回滚：撤销一次 import 产生的全部副作用（best-effort，不吞原错误）。
    /// created_images 为已入库的 (img_id, dest)；copied_files 为已落盘的全部文件
    /// （含未入库的，入库失败/取消时也存在）。
    fn rollback_import(
        &self,
        obj_id: &str,
        created_object: bool,
        created_dir: bool,
        storage_obj_dir: &str,
        created_images: &[(String, String)],
        copied_files: &[String],
    ) {
        {
            let db = self.lock_db();
            if created_object {
                if let Err(err) = db.delete_object(obj_id) {
                    log::error!("回滚删除对象失败 {}: {}", obj_id, err);
                }
            } else {
                for (img_id, _) in created_images {
                    if let Err(err) = db.delete_image(img_id) {
                        log::error!("回滚删除图片记录失败 {}: {}", img_id, err);
                    }
                }
            }
        }
        if created_object && created_dir && Path::new(storage_obj_dir).is_dir() {
            let _ = fs::remove_dir_all(storage_obj_dir);
        }
        // 已复制文件逐个清理（目录整体已删时为无害空操作）
        for dest in copied_files {
            let _ = fs::remove_file(dest);
        }
    }

    /// 导入单张/多张图片到已有对象。返回 (成功数, 失败数)。
    /// 与目录导入相同：复制阶段不持 db 锁，失败统一回滚本次新增。
    pub fn import_single_files(
        &self,
        obj_id: &str,
        paths: &[String],
        storage_root: &str,
    ) -> Result<(i64, i64), String> {
        self.ensure_not_migrating()?;
        let _import_guard = ActiveCountGuard::enter(&self.active_imports);
        let clean_root = crate::library_manager::strip_win_verbatim(storage_root).into_owned();
        let mut created_images: Vec<(String, String)> = Vec::new();
        let mut copied_files: Vec<String> = Vec::new();

        let result: Result<(i64, i64), String> = (|| {
            // ── 短锁：解析目标目录 ──
            let storage_obj_dir = {
                let db = self.lock_db();
                Self::resolve_append_target_dir(&db, obj_id, "unnamed", &clean_root)?
            };

            // ── 无锁：复制文件 ──
            let mut sorted: Vec<String> = paths
                .iter()
                .filter(|p| !Path::new(p)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .map(|n| n.starts_with('.'))
                    .unwrap_or(true)).cloned()
                .collect();
            sorted.sort_by_key(|p| {
                let name = Path::new(p)
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_default();
                natural_key(&name)
            });

            let mut rows: Vec<(String, String)> = Vec::new(); // (filename, dest)
            let mut ok: i64 = 0;
            let mut fail: i64 = 0;

            for src in &sorted {
                if let Some((filename, dest)) = copy_image_keep_name(src, &storage_obj_dir) {
                    copied_files.push(dest.clone());
                    rows.push((filename, dest));
                    ok += 1;
                } else {
                    fail += 1;
                }
            }

            // ── 短锁：事务性入库（写入相对路径）──
            let db = self.lock_db();
            let tx = db.conn.unchecked_transaction().map_err(|e| e.to_string())?;
            let sort_start = db.next_sort_order(obj_id)?;
            for (i, (filename, dest)) in rows.iter().enumerate() {
                let img_id = new_uuid();
                let stored_fp = crate::library_manager::to_stored_rel_path(dest, &clean_root);
                db.add_image(&img_id, obj_id, filename, &stored_fp, sort_start + i as i64)?;
                created_images.push((img_id, dest.clone()));
            }
            tx.commit().map_err(|e| e.to_string())?;
            Ok((ok, fail))
        })();

        match result {
            Ok(r) => Ok(r),
            Err(e) => {
                self.rollback_import(obj_id, false, false, "", &created_images, &copied_files);
                Err(e)
            }
        }
    }

    // ── 库迁移 ──────────────────────────────────────────────────────────────

    pub fn migrate_library(
        &self,
        new_root: &str,
        progress_cb: crate::library_manager::ProgressCb,
    ) -> Result<(usize, Vec<String>), String> {
        crate::library_manager::migrate_library(self, new_root, progress_cb)
    }
}

// ── 辅助函数 ──────────────────────────────────────────────────────────────────

// normalize_path 统一由 library_manager 提供（路径比较/占用判定必须与迁移用同一套规范化规则）

// ── 单元测试（对标原 Python 版 test_library_service 语义）────────────────────
#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{TagValue, Tags};
    use std::collections::HashMap;
    use std::fs;
    use std::path::{Path, PathBuf};

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ms_test_{}_{}", tag, uuid::Uuid::new_v4()));
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn mk_img(dir: &Path, name: &str) -> String {
        let img = image::RgbImage::from_pixel(60, 90, image::Rgb([80, 120, 200]));
        let p = dir.join(name);
        img.save(&p).unwrap();
        p.to_string_lossy().to_string()
    }

    fn tags(pairs: Vec<(&str, TagValue)>) -> Tags {
        Tags(pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
    }

    fn list(vals: &[&str]) -> TagValue {
        TagValue::List(vals.iter().map(|s| s.to_string()).collect())
    }

    fn new_svc(tag: &str) -> (LibraryService, PathBuf) {
        let d = tmp(tag);
        let svc = LibraryService::new(d.join("lib.db").to_str().unwrap()).unwrap();
        (svc, d)
    }

    /// 造一个含 2 张图的对象，返回 (svc, 临时根, obj_id)
    fn seeded(tag: &str, name: &str, tg: Tags) -> (LibraryService, PathBuf, String) {
        let (svc, d) = new_svc(tag);
        let src = d.join("src");
        fs::create_dir_all(&src).unwrap();
        mk_img(&src, "a.png");
        mk_img(&src, "b.png");
        let root = d.join("storage");
        fs::create_dir_all(&root).unwrap();
        svc.set_config("storage_root", root.to_str().unwrap()).unwrap();
        let oid = uuid::Uuid::new_v4().to_string();
        let (ok, fail) = svc
            .import_directory(&oid, name, &tg, src.to_str().unwrap(), root.to_str().unwrap(), true, None, None)
            .unwrap();
        assert_eq!((ok, fail), (2, 0));
        // 库迁移从配置读取 storage_root
        svc.set_config("storage_root", root.to_str().unwrap()).unwrap();
        (svc, d, oid)
    }

    #[test]
    fn config_roundtrip() {
        let (svc, _d) = new_svc("cfg");
        assert_eq!(svc.get_config("k1").unwrap(), None);
        svc.set_config("k1", "v1").unwrap();
        assert_eq!(svc.get_config("k1").unwrap().as_deref(), Some("v1"));
        svc.set_config("k1", "v2").unwrap();
        assert_eq!(svc.get_config("k1").unwrap().as_deref(), Some("v2"));
    }

    #[test]
    fn import_new_object_copies_files_and_records() {
        let (svc, d, oid) = seeded("imp", "Alpha", tags(vec![("work", list(&["Alpha"]))]));
        let obj = svc.get_object(&oid).unwrap().unwrap();
        assert_eq!(obj.name, "Alpha");
        assert_eq!(obj.image_count, 2);
        let dir = d.join("storage").join("Alpha");
        assert!(dir.join("a.png").is_file(), "保留原文件名");
        assert!(dir.join("b.png").is_file());
        assert!(obj.first_image.as_deref().is_some());
    }

    #[test]
    fn thumb_cover_imported_as_cover_not_content() {
        // 源目录带 .thumb.jpg：导入后封面指向库内 .thumb 文件，且不进正文
        let (svc, d) = new_svc("thumbc");
        let src = d.join("src");
        fs::create_dir_all(&src).unwrap();
        mk_img(&src, "a.png");
        mk_img(&src, "b.png");
        mk_img(&src, ".thumb.jpg");
        let root = d.join("storage");
        fs::create_dir_all(&root).unwrap();
        svc.set_config("storage_root", root.to_str().unwrap()).unwrap();
        let oid = uuid::Uuid::new_v4().to_string();
        let (ok, fail) = svc.import_directory(&oid, "带thumb本", &tags(vec![]),
            src.to_str().unwrap(), root.to_str().unwrap(), true, None, None).unwrap();
        assert_eq!((ok, fail), (2, 0), ".thumb 不应计入正文图片");
        let obj = svc.get_object(&oid).unwrap().unwrap();
        assert_eq!(obj.image_count, 2, "正文不应包含 .thumb");
        let cover = obj.cover_image.clone().expect("应设置封面");
        let cover_name = Path::new(&cover).file_name().unwrap().to_string_lossy().to_string();
        assert!(cover_name.to_lowercase().starts_with(".thumb"), "封面应是 .thumb 文件: {cover_name}");
        // .thumb 已复制进存储目录
        let sp = PathBuf::from(obj.storage_path.clone().unwrap());
        assert!(sp.join(".thumb.jpg").is_file(), ".thumb 应复制到存储目录");
        // resolve_cover 优先显式封面
        assert_eq!(svc.resolve_cover(&obj).as_deref(), Some(cover.as_str()));
    }

    #[test]
    fn thumb_cover_rolls_back_with_import() {
        // 导入失败（目标目录被占用）时 .thumb 复制品随回滚清理
        let (svc, d) = new_svc("thumbrb");
        let src = d.join("src");
        fs::create_dir_all(&src).unwrap();
        mk_img(&src, "a.png");
        mk_img(&src, ".thumb.jpg");
        let root = d.join("storage");
        fs::create_dir_all(root.join("占用名")).unwrap();
        fs::write(root.join("占用名").join("keep.txt"), "x").unwrap();
        let oid = uuid::Uuid::new_v4().to_string();
        let res = svc.import_directory(&oid, "占用名", &tags(vec![]),
            src.to_str().unwrap(), root.to_str().unwrap(), true, None, None);
        assert!(res.is_err(), "应因目录占用失败");
        // .thumb 不应残留在被回滚的目录中（目录本身可能保留——占用检查在复制前拒绝，
        // 但防御性验证：存储目录内无新增 .thumb）
        let leftovers: Vec<_> = fs::read_dir(root.join("占用名")).unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().to_string())
            .collect();
        assert!(!leftovers.iter().any(|n| n.to_lowercase().starts_with(".thumb")),
            "回滚后不应残留 .thumb: {leftovers:?}");
    }

    #[test]
    fn fake_thumb_ignored_and_falls_back_to_first_image() {
        // 伪 .thumb（非图片）：忽略，封面回退首图
        let (svc, d) = new_svc("fakethumb");
        let src = d.join("src");
        fs::create_dir_all(&src).unwrap();
        mk_img(&src, "a.png");
        fs::write(src.join(".thumb"), "definitely not an image").unwrap();
        let root = d.join("storage");
        fs::create_dir_all(&root).unwrap();
        svc.set_config("storage_root", root.to_str().unwrap()).unwrap();
        let oid = uuid::Uuid::new_v4().to_string();
        let (ok, _) = svc.import_directory(&oid, "伪thumb本", &tags(vec![]),
            src.to_str().unwrap(), root.to_str().unwrap(), true, None, None).unwrap();
        assert_eq!(ok, 1);
        let obj = svc.get_object(&oid).unwrap().unwrap();
        let cover = obj.cover_image.expect("应回退首图为封面");
        assert!(cover.ends_with("a.png"), "伪 .thumb 应回退首图: {cover}");
        let sp = PathBuf::from(obj.storage_path.clone().unwrap());
        assert!(!sp.join(".thumb").exists(), "伪 .thumb 不应被复制");
    }

    #[test]
    fn r18_hidden_by_default() {
        let (svc, d, _) = seeded("r18a", "普通本", tags(vec![]));
        let _ = d;
        // 同一库里再造一个 r18 对象
        let src = tmp("r18src");
        mk_img(&src, "x.png");
        let oid2 = uuid::Uuid::new_v4().to_string();
        svc.import_directory(&oid2, "R18本", &tags(vec![("r18", TagValue::Bool(true))]),
            src.to_str().unwrap(), svc_r18_root(&svc, "普通本").to_str().unwrap(),
            true, None, None).unwrap();
        assert_eq!(svc.get_all_objects(false).unwrap().len(), 1, "默认应只见普通对象");
        assert_eq!(svc.get_all_objects(true).unwrap().len(), 2, "显式包含应见全部");
    }

    // 取已导入对象的存储根（storage_path 的父目录）
    fn svc_r18_root(svc: &LibraryService, name: &str) -> PathBuf {
        let obj = svc.get_all_objects(true).unwrap()
            .into_iter().find(|o| o.name == name).unwrap();
        PathBuf::from(obj.storage_path.clone().unwrap())
            .parent().unwrap().to_path_buf()
    }

    #[test]
    fn search_by_keyword_matches_name() {
        let (svc, d, _) = seeded("search", "深夜食堂画集", tags(vec![("work", list(&["深夜食堂"]))]));
        let _ = d;
        assert_eq!(svc.search_objects("深夜", true).unwrap().len(), 1);
        assert_eq!(svc.search_objects("不存在的关键字", true).unwrap().len(), 0);
    }

    #[test]
    fn search_combines_with_series_and_tag_filters() {
        // 原实现 q 非空时筛选被整体丢弃，此处验证三者取交集
        let (svc, d) = new_svc("searchfilter");
        let src = d.join("src");
        fs::create_dir_all(&src).unwrap();
        mk_img(&src, "a.png");
        let root = d.join("storage");
        fs::create_dir_all(&root).unwrap();
        let o1 = uuid::Uuid::new_v4().to_string();
        let o2 = uuid::Uuid::new_v4().to_string();
        svc.import_directory(&o1, "Alpha One", &tags(vec![("work", list(&["A"]))]), src.to_str().unwrap(), root.to_str().unwrap(), true, None, None).unwrap();
        svc.import_directory(&o2, "Alpha Two", &tags(vec![("work", list(&["B"]))]), src.to_str().unwrap(), root.to_str().unwrap(), true, None, None).unwrap();
        svc.set_series_for_object(&o1, Some("S1"), Some(1)).unwrap();

        let mut tag_filter = HashMap::new();
        tag_filter.insert("work".to_string(), vec!["A".to_string()]);
        let by_tag = svc.search_objects_filtered("Alpha", &[], &tag_filter, false).unwrap();
        assert_eq!(by_tag.len(), 1, "关键字 + 标签应取交集：{by_tag:?}");
        assert_eq!(by_tag[0].name, "Alpha One");

        let by_series = svc
            .search_objects_filtered("Alpha", &["S1".to_string()], &HashMap::new(), false)
            .unwrap();
        assert_eq!(by_series.len(), 1, "关键字 + 系列应取交集");
        assert_eq!(by_series[0].id, o1);

        // 无筛选时行为不变
        assert_eq!(svc.search_objects_filtered("Alpha", &[], &HashMap::new(), false).unwrap().len(), 2);
    }

    #[test]
    fn update_object_is_single_transaction() {
        // 卷号冲突发生在系列步骤：名称/标签不应被半途写进去
        let (svc, d) = new_svc("txrollback");
        let src = d.join("src");
        fs::create_dir_all(&src).unwrap();
        mk_img(&src, "a.png");
        let root = d.join("storage");
        fs::create_dir_all(&root).unwrap();
        let o1 = uuid::Uuid::new_v4().to_string();
        let o2 = uuid::Uuid::new_v4().to_string();
        svc.import_directory(&o1, "甲", &tags(vec![]), src.to_str().unwrap(), root.to_str().unwrap(), true, None, None).unwrap();
        svc.import_directory(&o2, "乙", &tags(vec![]), src.to_str().unwrap(), root.to_str().unwrap(), true, None, None).unwrap();
        svc.set_series_for_object(&o1, Some("S"), Some(1)).unwrap();

        let err = svc
            .update_object(
                &o2,
                ObjectUpdate {
                    name: Some("丙".to_string()),
                    tags: Some(tags(vec![("work", list(&["X"]))])),
                    cover_image: None,
                    series_name: Some(Some("S".to_string())),
                    volume: Some(Some(1)),
                },
            )
            .unwrap_err();
        assert!(err.contains("卷"), "应报卷号冲突：{err}");
        let obj2 = svc.get_object(&o2).unwrap().unwrap();
        assert_eq!(obj2.name, "乙", "名称不应被写入");
        assert!(obj2.tags.0.is_empty(), "标签不应被写入");
        assert!(obj2.series_id.is_none(), "系列不应被写入");

        // 正常路径：四项一起生效
        svc.update_object(
            &o2,
            ObjectUpdate {
                name: Some("丙".to_string()),
                tags: Some(tags(vec![("work", list(&["X"]))])),
                cover_image: None,
                series_name: Some(Some("S".to_string())),
                volume: Some(Some(2)),
            },
        )
        .unwrap();
        let obj2 = svc.get_object(&o2).unwrap().unwrap();
        assert_eq!(obj2.name, "丙");
        assert_eq!(obj2.series_name.as_deref(), Some("S"));
        assert_eq!(obj2.volume, Some(2));
        assert_eq!(obj2.tags.0.get("work").map(|v| match v { TagValue::List(l) => l.clone(), _ => vec![] }), Some(vec!["X".to_string()]));
    }

    #[test]
    fn filter_by_tag_category() {
        let (svc, _d, _) = seeded("filt", "星海航路", tags(vec![("author", list(&["水濑叶月"]))]));
        let mut f = HashMap::new();
        f.insert("author".to_string(), vec!["水濑叶月".to_string()]);
        assert_eq!(svc.filter_by_tags(&f, true).unwrap().len(), 1);
        let mut f2 = HashMap::new();
        f2.insert("author".to_string(), vec!["别人".to_string()]);
        assert_eq!(svc.filter_by_tags(&f2, true).unwrap().len(), 0);
    }

    #[test]
    fn tag_values_aggregate() {
        let (svc, _d, _) = seeded("tv", "作品一", tags(vec![("work", list(&["星海航路"]))]));
        let vals = svc.get_tag_values("work").unwrap();
        assert!(vals.contains(&"星海航路".to_string()));
    }

    #[test]
    fn update_name_tags_lastread() {
        let (svc, _d, oid) = seeded("upd", "旧名", tags(vec![("work", list(&["旧作"]))]));
        svc.update_object_name(&oid, "新名").unwrap();
        svc.set_object_tags(&oid, &tags(vec![("author", list(&["新作者"]))])).unwrap();
        svc.update_last_read(&oid, 1).unwrap();
        let obj = svc.get_object(&oid).unwrap().unwrap();
        assert_eq!(obj.name, "新名");
        assert!(obj.tags.0.contains_key("author"));
        assert!(!obj.tags.0.contains_key("work"), "set_tags 应整体替换");
        assert_eq!(obj.last_read_idx, 1);
    }

    #[test]
    fn resolve_cover_prefers_explicit_and_falls_back() {
        let (svc, _d, oid) = seeded("cov", "封面对象", tags(vec![]));
        // 未设置封面：回退到首图
        let obj = svc.get_object(&oid).unwrap().unwrap();
        let fallback = svc.resolve_cover(&obj).unwrap();
        assert!(fallback.ends_with("a.png"), "应回退首图: {fallback}");
        // 显式指定第二张为封面
        let explicit = PathBuf::from(obj.storage_path.clone().unwrap()).join("b.png");
        svc.update_object_cover(&oid, explicit.to_str().unwrap()).unwrap();
        let obj2 = svc.get_object(&oid).unwrap().unwrap();
        assert_eq!(svc.resolve_cover(&obj2).as_deref(), Some(explicit.to_string_lossy().to_string()).as_deref());
    }

    #[test]
    fn import_append_extends_existing_object() {
        let (svc, d, oid) = seeded("app", "合集", tags(vec![]));
        let more = d.join("more");
        fs::create_dir_all(&more).unwrap();
        mk_img(&more, "c.png");
        mk_img(&more, "d.png");
        let root = d.join("storage");
        let (ok, fail) = svc.import_directory(&oid, "合集", &tags(vec![]),
            more.to_str().unwrap(), root.to_str().unwrap(), false, None, None).unwrap();
        assert_eq!((ok, fail), (2, 0));
        assert_eq!(svc.get_object(&oid).unwrap().unwrap().image_count, 4);
        // 同名源再次导入：保留原名机制下生成 a(1)/b(1)
        let again = svc.import_directory(&oid, "合集", &tags(vec![]),
            d.join("src").to_str().unwrap(), root.to_str().unwrap(), false, None, None).unwrap();
        assert_eq!(again, (2, 0));
        let sp = PathBuf::from(svc.get_object(&oid).unwrap().unwrap().storage_path.clone().unwrap());
        assert!(sp.join("a(1).png").is_file(), "重名应加 (1) 标记");
        assert_eq!(svc.get_object(&oid).unwrap().unwrap().image_count, 6);
    }

    /// 删过页的对象再追加：新页必须排在末尾。用 COUNT(*) 当起点会让新页与已有页同号，
    /// 被 `ORDER BY sort_order, filename` 的文件名兜底插到已有页之前（0.png < b.png）
    #[test]
    fn append_after_removal_continues_from_max_sort_order() {
        let (svc, d, oid) = seeded("appmax", "续后", tags(vec![]));
        let first = svc.db.lock().unwrap().get_images(&oid).unwrap().remove(0);
        svc.db.lock().unwrap().delete_image(&first.id).unwrap();

        let more = d.join("more2");
        fs::create_dir_all(&more).unwrap();
        mk_img(&more, "0.png");
        let (ok, fail) = svc.import_directory(&oid, "续后", &tags(vec![]),
            more.to_str().unwrap(), d.join("storage").to_str().unwrap(), false, None, None).unwrap();
        assert_eq!((ok, fail), (1, 0));

        let order: Vec<String> = svc.db.lock().unwrap().get_images(&oid).unwrap()
            .into_iter().map(|i| i.filename).collect();
        assert_eq!(order, vec!["b.png".to_string(), "0.png".to_string()],
            "追加页应排在末尾而不是插到前面: {order:?}");
    }

    #[test]
    fn import_rejects_nonempty_unowned_dir() {
        let (svc, d) = new_svc("rej");
        let root = d.join("storage");
        // 目标位置预置一个非空目录（不属于任何对象）
        fs::create_dir_all(root.join("占用名")).unwrap();
        fs::write(root.join("占用名").join("keep.txt"), "x").unwrap();
        let src = d.join("src");
        fs::create_dir_all(&src).unwrap();
        mk_img(&src, "a.png");
        let oid = uuid::Uuid::new_v4().to_string();
        let res = svc.import_directory(&oid, "占用名", &tags(vec![]),
            src.to_str().unwrap(), root.to_str().unwrap(), true, None, None);
        assert!(res.is_err(), "非空且不属于任何对象的目录应拒绝导入");
        // 预置文件不受影响
        assert!(root.join("占用名").join("keep.txt").is_file());
    }

    #[test]
    fn delete_object_keep_files_vs_with_files() {
        // 仅删记录：文件保留
        let (svc, _d, oid) = seeded("del1", "保留文件", tags(vec![]));
        let dir1 = PathBuf::from(svc.get_object(&oid).unwrap().unwrap().storage_path.clone().unwrap());
        svc.delete_object(&oid, false, None).unwrap();
        assert!(svc.get_object(&oid).unwrap().is_none());
        assert!(dir1.join("a.png").is_file());
        // 连文件删除：存储目录移除
        let (svc2, _d2, oid2) = seeded("del2", "连文件删", tags(vec![]));
        let sp = PathBuf::from(svc2.get_object(&oid2).unwrap().unwrap().storage_path.clone().unwrap());
        let root2 = sp.parent().unwrap();
        let warnings = svc2.delete_object(&oid2, true, Some(root2.to_str().unwrap())).unwrap();
        assert!(warnings.is_empty(), "正常删除不应有警告: {warnings:?}");
        assert!(svc2.get_object(&oid2).unwrap().is_none());
        assert!(!sp.exists(), "存储目录应被删除");
    }

    #[test]
    fn delete_object_warns_on_shared_storage_dir() {
        // 两对象人为共享存储目录：删除其一应产生警告、不物理删目录、DB 记录删干净
        let (svc, d) = new_svc("delshared");
        let root = d.join("storage");
        fs::create_dir_all(&root).unwrap();
        svc.set_config("storage_root", root.to_str().unwrap()).unwrap();
        let src = d.join("src");
        fs::create_dir_all(&src).unwrap();
        mk_img(&src, "a.png");
        let oid1 = uuid::Uuid::new_v4().to_string();
        let oid2 = uuid::Uuid::new_v4().to_string();
        svc.import_directory(&oid1, "甲", &tags(vec![]), src.to_str().unwrap(), root.to_str().unwrap(), true, None, None).unwrap();
        svc.import_directory(&oid2, "乙", &tags(vec![]), src.to_str().unwrap(), root.to_str().unwrap(), true, None, None).unwrap();
        let sp1 = svc.get_object(&oid1).unwrap().unwrap().storage_path.clone().unwrap();
        svc.db.lock().unwrap().update_object_storage_path(&oid2, &sp1).unwrap();
        let warnings = svc.delete_object(&oid1, true, Some(root.to_str().unwrap())).unwrap();
        assert_eq!(warnings.len(), 1, "共享目录应产生警告: {warnings:?}");
        assert!(Path::new(&sp1).is_dir(), "共享目录不应被物理删除");
        assert!(svc.get_object(&oid1).unwrap().is_none(), "DB 记录应已删除");
        assert!(svc.get_object(&oid2).unwrap().is_some(), "另一对象不受影响");
    }

    #[test]
    fn import_rejects_unsafe_object_name() {
        // IPC 可绕过前端 validate_name 直接调用服务层，校验必须在服务层再做一次，
        // 否则 ".."、分隔符等会让 join 逃出库根
        let (svc, d) = new_svc("traversal");
        let src = d.join("src");
        fs::create_dir_all(&src).unwrap();
        mk_img(&src, "a.png");
        let root = d.join("storage");
        fs::create_dir_all(&root).unwrap();
        for bad in ["..", "../escape", "a/b", "a\\b", "CON", "\u{0}null"] {
            let oid = uuid::Uuid::new_v4().to_string();
            let err = svc
                .import_directory(&oid, bad, &tags(vec![]), src.to_str().unwrap(), root.to_str().unwrap(), true, None, None)
                .unwrap_err();
            assert!(!err.is_empty(), "应给出可读错误：{bad}");
            assert!(svc.get_object(&oid).unwrap().is_none(), "不应创建对象：{bad}");
        }
        assert!(!d.join("escape").exists(), "不应在库根外创建目录");
        assert_eq!(fs::read_dir(&root).unwrap().count(), 0, "库根内不应残留目录");
    }

    #[test]
    fn rename_allows_unchanged_legacy_name() {
        // 历史对象名可能含旧版本允许的字符；只改标签时名称原样回传，不应被新校验拦下
        let (svc, _d, oid) = seeded("renamelegacy", "Alpha", tags(vec![]));
        svc.db.lock().unwrap().update_object_name(&oid, "旧:名字").unwrap();
        assert!(svc.update_object_name(&oid, "旧:名字").is_ok(), "未改名应放行");
        assert!(svc.update_object_name(&oid, "旧:新名").is_err(), "改名仍应校验");
    }

    #[test]
    fn rename_rejects_unsafe_name() {
        let (svc, _d, oid) = seeded("renametraversal", "Alpha", tags(vec![]));
        assert!(svc.update_object_name(&oid, "../evil").is_err());
        assert_eq!(svc.get_object(&oid).unwrap().unwrap().name, "Alpha");
    }

    #[test]
    fn delete_skips_storage_dir_outside_root() {
        // 人为把 storage_path 指到库根之外：记录照删，但库外目录不得物理删除
        let (svc, d, oid) = seeded("deloutside", "越界", tags(vec![]));
        let outside = d.join("outside");
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("keep.txt"), b"keep").unwrap();
        svc.db
            .lock()
            .unwrap()
            .update_object_storage_path(&oid, outside.to_str().unwrap())
            .unwrap();
        let root = d.join("storage");
        let warnings = svc.delete_object(&oid, true, Some(root.to_str().unwrap())).unwrap();
        assert!(warnings.iter().any(|w| w.contains("库根")), "应提示跳过：{warnings:?}");
        assert!(outside.join("keep.txt").is_file(), "库外目录不应被删除");
        assert!(svc.get_object(&oid).unwrap().is_none());
    }

    #[test]
    fn import_single_files_appends() {
        let (svc, d, oid) = seeded("single", "散图目标", tags(vec![]));
        let loose = d.join("loose");
        fs::create_dir_all(&loose).unwrap();
        mk_img(&loose, "p1.png");
        mk_img(&loose, "p2.png");
        let root = d.join("storage").to_string_lossy().to_string();
        let (ok, fail) = svc.import_single_files(&oid, &[
            loose.join("p1.png").to_string_lossy().to_string(),
            loose.join("p2.png").to_string_lossy().to_string(),
            loose.join("nope.png").to_string_lossy().to_string(),
        ], &root).unwrap();
        assert_eq!((ok, fail), (2, 1), "缺失文件计入失败");
        assert_eq!(svc.get_object(&oid).unwrap().unwrap().image_count, 4);
    }

    #[test]
    fn import_cancel_rolls_back_partial_work() {
        use std::cell::Cell;
        let (svc, d) = new_svc("cancel");
        let src = d.join("src");
        fs::create_dir_all(&src).unwrap();
        mk_img(&src, "a.png");
        mk_img(&src, "b.png");
        mk_img(&src, "c.png");
        let root = d.join("storage");
        fs::create_dir_all(&root).unwrap();
        svc.set_config("storage_root", root.to_str().unwrap()).unwrap();
        let oid = uuid::Uuid::new_v4().to_string();
        let calls = Cell::new(0i32);
        // 第一次取消检查放行（复制完第一张后），第二次取消 → 应整体回滚
        let res = svc.import_directory(
            &oid, "取消对象", &tags(vec![]),
            src.to_str().unwrap(), root.to_str().unwrap(), true,
            Some(&|_, _| {}),
            Some(&|| { calls.set(calls.get() + 1); calls.get() > 1 }),
        );
        assert!(res.is_err(), "应以取消失败: {res:?}");
        assert!(svc.get_object(&oid).unwrap().is_none(), "半成品对象应被回滚");
        assert!(!root.join("取消对象").exists(), "新建存储目录应被回滚删除");
    }

    #[test]
    fn migrate_library_moves_dir_and_updates_paths() {
        let (svc, d, oid) = seeded("mig", "迁移对象", tags(vec![]));
        let old_dir = PathBuf::from(svc.get_object(&oid).unwrap().unwrap().storage_path.clone().unwrap());
        let new_root = d.join("new_root");
        fs::create_dir_all(&new_root).unwrap();
        let (moved, warnings) = svc.migrate_library(new_root.to_str().unwrap(), None).unwrap();
        assert_eq!(moved, 1);
        assert!(warnings.is_empty(), "不应有库外警告: {warnings:?}");
        assert!(!old_dir.exists(), "旧目录应被移走");
        let obj = svc.get_object(&oid).unwrap().unwrap();
        let new_dir_str = obj.storage_path.clone().unwrap();
        assert!(!new_dir_str.starts_with(r"\\?\"), "不得带 \\\\?\\ 前缀: {new_dir_str}");
        assert!(
            crate::library_manager::is_relative_to(&new_dir_str, new_root.to_str().unwrap()),
            "路径应指向新根: {new_dir_str}"
        );
        let new_dir = PathBuf::from(&new_dir_str);
        assert!(new_dir.join("a.png").is_file());
        let imgs = svc.get_images(&oid).unwrap();
        assert!(PathBuf::from(&imgs[0].filepath).is_file(), "图片路径应指向新位置");
    }

    #[test]
    fn migrate_same_name_dir_auto_renames() {
        let (svc, d, oid) = seeded("mig2", "同名目录", tags(vec![]));
        let new_root = d.join("new_root2");
        // 新根下预置同名非空目录 → 迁移应自动重命名而非失败
        fs::create_dir_all(new_root.join("同名目录")).unwrap();
        fs::write(new_root.join("同名目录").join("keep.txt"), "x").unwrap();
        let res = svc.migrate_library(new_root.to_str().unwrap(), None);
        assert!(res.is_ok(), "同名目录应自动重命名: {res:?}");
        let obj = svc.get_object(&oid).unwrap().unwrap();
        let new_dir_str = obj.storage_path.clone().unwrap();
        assert!(crate::library_manager::is_relative_to(&new_dir_str, new_root.to_str().unwrap()));
        let new_dir = PathBuf::from(&new_dir_str);
        assert!(new_dir.join("a.png").is_file());
        assert!(new_root.join("同名目录").join("keep.txt").is_file(), "预置文件不应被破坏");
    }

    #[test]
    fn verify_library_reports_missing_unregistered_and_orphans() {
        let (svc, _d, oid) = seeded("verify", "校验对象", tags(vec![]));
        let obj = svc.get_object(&oid).unwrap().unwrap();
        let sp = PathBuf::from(obj.storage_path.clone().unwrap());
        let imgs = svc.get_images(&oid).unwrap();
        // 外部删除一张已登记图片 + 手动塞一张未登记图片 + 库根造孤儿目录
        fs::remove_file(&imgs[0].filepath).unwrap();
        image::RgbImage::from_pixel(30, 40, image::Rgb([1, 2, 3]))
            .save(sp.join("zz_new.png")).unwrap();
        let root = sp.parent().unwrap();
        fs::create_dir_all(root.join("孤儿目录")).unwrap();

        let report = svc.verify_library().unwrap();
        assert_eq!(report.objects_total, 1);
        let ab = report.abnormal.iter().find(|o| o.obj_id == oid).expect("应报告异常对象");
        assert_eq!(ab.missing_images, vec![imgs[0].filename.clone()], "缺失文件名应入报告");
        assert_eq!(ab.unregistered_files, vec!["zz_new.png".to_string()]);
        assert!(report.orphan_dirs.contains(&"孤儿目录".to_string()));
    }

    #[test]
    fn verify_library_reports_healthy_object_as_clean() {
        let (svc, _d, oid) = seeded("verifyok", "健康对象", tags(vec![]));
        let report = svc.verify_library().unwrap();
        assert!(report.abnormal.iter().all(|o| o.obj_id != oid));
        assert!(report.orphan_dirs.is_empty());
    }

    #[test]
    fn apply_verify_fixes_repairs_and_is_idempotent() {
        let (svc, _d, oid) = seeded("vfix", "修复对象", tags(vec![]));
        let obj = svc.get_object(&oid).unwrap().unwrap();
        let sp = PathBuf::from(obj.storage_path.clone().unwrap());
        let imgs = svc.get_images(&oid).unwrap();
        fs::remove_file(&imgs[0].filepath).unwrap();
        image::RgbImage::from_pixel(30, 40, image::Rgb([4, 5, 6]))
            .save(sp.join("zz_new.png")).unwrap();

        let plan = VerifyFixPlan {
            remove_missing: vec![oid.clone()],
            register: vec![oid.clone()],
            remove_empty: vec![],
        };
        let r = svc.apply_verify_fixes(&plan).unwrap();
        assert_eq!(r.removed_rows, 1, "应移除 1 条失效记录");
        assert_eq!(r.registered, 1, "应补登记 1 张");
        // 修复后复审无异常；重复应用无变化（幂等）
        let report = svc.verify_library().unwrap();
        assert!(report.abnormal.is_empty(), "修复后应无异常: {:?}", report.abnormal);
        let r2 = svc.apply_verify_fixes(&plan).unwrap();
        assert_eq!(r2.removed_rows + r2.registered + r2.removed_objects, 0, "重复应用应为零操作");
        // 对象保留且仍为 2 张（删 1 补 1）
        assert!(svc.get_object(&oid).unwrap().is_some());
        assert_eq!(svc.get_object(&oid).unwrap().unwrap().image_count, 2);
    }

    /// 补登记的序号必须各自连续：用跨对象累计的计数器时，第二个对象的新页会从
    /// 上一个对象的累计数之后开始，与自身已有页号脱节
    #[test]
    fn apply_verify_fixes_registers_pages_contiguously_per_object() {
        let (svc, d) = new_svc("vfix2obj");
        let src = d.join("src");
        fs::create_dir_all(&src).unwrap();
        mk_img(&src, "a.png");
        let root = d.join("storage");
        fs::create_dir_all(&root).unwrap();
        svc.set_config("storage_root", root.to_str().unwrap()).unwrap();

        let mut ids = Vec::new();
        for name in ["对象一", "对象二"] {
            let oid = uuid::Uuid::new_v4().to_string();
            svc.import_directory(&oid, name, &tags(vec![]), src.to_str().unwrap(),
                root.to_str().unwrap(), true, None, None).unwrap();
            ids.push(oid);
        }
        for oid in &ids {
            let sp = PathBuf::from(svc.get_object(oid).unwrap().unwrap().storage_path.clone().unwrap());
            image::RgbImage::from_pixel(30, 40, image::Rgb([7, 8, 9]))
                .save(sp.join("zz.png")).unwrap();
        }

        let plan = VerifyFixPlan { register: ids.clone(), ..Default::default() };
        let r = svc.apply_verify_fixes(&plan).unwrap();
        assert_eq!(r.registered, 2, "两个对象各补登记 1 张");
        for oid in &ids {
            let orders: Vec<i64> = svc.get_images(oid).unwrap()
                .into_iter().map(|i| i.sort_order).collect();
            assert_eq!(orders, vec![0, 1], "补登记序号应紧接本对象已有页: {orders:?}");
        }
    }

    #[test]
    fn apply_verify_fixes_removes_empty_object_keeps_files() {
        let (svc, _d, oid) = seeded("vfixempty", "空对象", tags(vec![]));
        let obj = svc.get_object(&oid).unwrap().unwrap();
        let sp = PathBuf::from(obj.storage_path.clone().unwrap());
        for i in svc.get_images(&oid).unwrap() {
            fs::remove_file(&i.filepath).unwrap();
        }
        let plan = VerifyFixPlan {
            remove_empty: vec![oid.clone()],
            ..Default::default()
        };
        let r = svc.apply_verify_fixes(&plan).unwrap();
        assert_eq!(r.removed_objects, 1);
        assert!(svc.get_object(&oid).unwrap().is_none(), "空对象应被移除");
        assert!(sp.is_dir(), "不删文件：目录应保留");
    }

    #[test]
    fn series_grouping_idempotent_with_count_and_first_cover() {
        let (svc, d, oid1) = seeded("series1", "卷一", tags(vec![]));
        let src = d.join("src");
        let root = d.join("storage");
        let oid2 = uuid::Uuid::new_v4().to_string();
        svc.import_directory(&oid2, "卷二", &tags(vec![]),
            src.to_str().unwrap(), root.to_str().unwrap(), true, None, None).unwrap();
        let oid3 = uuid::Uuid::new_v4().to_string();
        svc.import_directory(&oid3, "卷三", &tags(vec![]),
            src.to_str().unwrap(), root.to_str().unwrap(), true, None, None).unwrap();

        // 设置系列：oid1 vol=3, oid2 vol=1, oid3 vol=NULL
        svc.set_series_for_object(&oid1, Some("系列A"), Some(3)).unwrap();
        svc.set_series_for_object(&oid2, Some("系列A"), Some(1)).unwrap();
        svc.set_series_for_object(&oid3, Some("系列A"), None).unwrap();

        // 同名系列幂等：三个对象共用一个系列，不重复创建
        let series = svc.list_series(true).unwrap();
        assert_eq!(series.len(), 1, "同名系列不应重复创建");
        assert_eq!(series[0].name, "系列A");
        assert_eq!(series[0].count, 3);
        let sid = series[0].id.clone();

        // first_cover 取 volume 最小（=1，oid2）对象的封面；NULLS LAST
        let obj2 = svc.get_object(&oid2).unwrap().unwrap();
        assert_eq!(series[0].first_cover.as_deref(), obj2.cover_image.as_deref(),
            "first_cover 应来自 volume 最小的对象（NULLS LAST）");

        // 按名幂等获取返回同一 ID
        let sid_again = svc.db.lock().unwrap()
            .get_or_create_series_by_name("系列A").unwrap();
        assert_eq!(sid_again, sid);
    }

    #[test]
    fn set_series_for_object_set_clear_and_volume_only() {
        let (svc, _d, oid) = seeded("setser", "对象", tags(vec![]));

        // 设置系列 + 卷号
        svc.set_series_for_object(&oid, Some("系列X"), Some(1)).unwrap();
        let obj = svc.get_object(&oid).unwrap().unwrap();
        assert_eq!(obj.series_name.as_deref(), Some("系列X"));
        assert!(obj.series_id.is_some());
        assert_eq!(obj.volume, Some(1));

        // 只改卷号：当前 series_name 原样传入（命令层正是这样保持系列不变）
        svc.set_series_for_object(&oid, Some("系列X"), Some(2)).unwrap();
        let obj = svc.get_object(&oid).unwrap().unwrap();
        assert_eq!(obj.series_name.as_deref(), Some("系列X"), "系列应保持不变");
        assert_eq!(obj.volume, Some(2), "卷号应更新");
        assert_eq!(svc.list_series(true).unwrap().len(), 1, "不应产生重复系列");

        // 空串视为清除系列，同时清除孤儿卷号
        svc.set_series_for_object(&oid, Some(""), Some(3)).unwrap();
        let obj = svc.get_object(&oid).unwrap().unwrap();
        assert!(obj.series_id.is_none(), "空串应清除系列");
        assert!(obj.series_name.is_none());
        assert!(obj.volume.is_none(), "清除系列时应连带清空卷号");

        // None 清除：series 与 volume 都置空
        svc.set_series_for_object(&oid, None, None).unwrap();
        let obj = svc.get_object(&oid).unwrap().unwrap();
        assert!(obj.series_id.is_none());
        assert!(obj.series_name.is_none());
        assert!(obj.volume.is_none());
    }

    #[test]
    fn bookmarks_add_list_update_remove() {
        let (svc, _d, oid) = seeded("bm1", "书签对象", tags(vec![]));

        // 乱序添加
        svc.add_bookmark(&oid, 5, Some("note5")).unwrap();
        svc.add_bookmark(&oid, 1, Some("note1")).unwrap();
        svc.add_bookmark(&oid, 3, None).unwrap();

        // 列表按 page_idx 升序
        let bms = svc.list_bookmarks(&oid).unwrap();
        assert_eq!(bms.len(), 3);
        assert_eq!(
            bms.iter().map(|b| b.page_idx).collect::<Vec<_>>(),
            vec![1, 3, 5],
            "应按 page_idx 排序"
        );
        assert_eq!(bms[0].note.as_deref(), Some("note1"));
        assert!(bms[1].note.is_none());
        assert_eq!(bms[0].object_id, oid);

        // 同页重加 → 更新备注（幂等，不新增行）
        svc.add_bookmark(&oid, 1, Some("updated1")).unwrap();
        let bms2 = svc.list_bookmarks(&oid).unwrap();
        assert_eq!(bms2.len(), 3, "同页重加不应新增书签");
        let bm1 = bms2.iter().find(|b| b.page_idx == 1).unwrap();
        assert_eq!(bm1.note.as_deref(), Some("updated1"));

        // 删除指定书签
        svc.remove_bookmark(bm1.id).unwrap();
        let bms3 = svc.list_bookmarks(&oid).unwrap();
        assert_eq!(bms3.len(), 2);
        assert!(!bms3.iter().any(|b| b.page_idx == 1));
    }

    #[test]
    fn bookmarks_cascade_on_object_delete() {
        let (svc, _d, oid) = seeded("bm2", "级联对象", tags(vec![]));
        svc.add_bookmark(&oid, 1, Some("a")).unwrap();
        svc.add_bookmark(&oid, 2, Some("b")).unwrap();
        assert_eq!(svc.list_bookmarks(&oid).unwrap().len(), 2);

        // 删除对象 → 书签靠外键 CASCADE 自动清理
        svc.delete_object(&oid, false, None).unwrap();
        let bms = svc.list_bookmarks(&oid).unwrap();
        assert!(bms.is_empty(), "对象删除后书签应级联清理");
    }

    #[test]
    fn series_volume_duplicate_rejected() {
        let (svc, d, oid1) = seeded("voldup", "卷一", tags(vec![]));
        let src = d.join("src");
        let root = d.join("storage");
        let oid2 = uuid::Uuid::new_v4().to_string();
        svc.import_directory(&oid2, "卷二", &tags(vec![]),
            src.to_str().unwrap(), root.to_str().unwrap(), true, None, None).unwrap();
        svc.set_series_for_object(&oid1, Some("同系列"), Some(1)).unwrap();
        // 同系列同卷号 → 拒绝并提示冲突对象
        let err = svc.set_series_for_object(&oid2, Some("同系列"), Some(1)).unwrap_err();
        assert!(err.contains("卷一"), "错误应指出冲突对象: {err}");
        // 不同卷号 → 允许；无卷号 → 允许（卷号可不填不查重）
        svc.set_series_for_object(&oid2, Some("同系列"), Some(2)).unwrap();
        svc.set_series_for_object(&oid1, Some("同系列"), None).unwrap();
        // 自身重复设置同卷号（幂等场景）→ 允许
        svc.set_series_for_object(&oid2, Some("同系列"), Some(2)).unwrap();
    }

    #[test]
    fn series_volumes_ordered_by_volume() {
        let (svc, d, oid_v2) = seeded("volorder", "卷二", tags(vec![]));
        let src = d.join("src");
        let root = d.join("storage");
        let oid_v1 = uuid::Uuid::new_v4().to_string();
        let oid_none = uuid::Uuid::new_v4().to_string();
        svc.import_directory(&oid_v1, "卷一", &tags(vec![]),
            src.to_str().unwrap(), root.to_str().unwrap(), true, None, None).unwrap();
        svc.import_directory(&oid_none, "无卷号", &tags(vec![]),
            src.to_str().unwrap(), root.to_str().unwrap(), true, None, None).unwrap();
        svc.set_series_for_object(&oid_v2, Some("排序系列"), Some(2)).unwrap();
        svc.set_series_for_object(&oid_v1, Some("排序系列"), Some(1)).unwrap();
        svc.set_series_for_object(&oid_none, Some("排序系列"), None).unwrap();

        let sid = svc.get_object(&oid_v1).unwrap().unwrap().series_id.unwrap();
        let vols = svc.get_series_volumes(&sid, true).unwrap();
        assert_eq!(vols.len(), 3, "系列应有 3 卷");
        assert_eq!(vols[0].name, "卷一");
        assert_eq!(vols[1].name, "卷二");
        assert_eq!(vols[2].name, "无卷号", "无卷号殿后");
        assert_eq!(vols[0].series_name.as_deref(), Some("排序系列"));
    }

    #[test]
    fn empty_series_pruned_after_reference_changes() {
        let (svc, d, oid1) = seeded("sprune", "甲卷", tags(vec![]));
        let src = d.join("src");
        let root = d.join("storage");
        let oid2 = uuid::Uuid::new_v4().to_string();
        svc.import_directory(&oid2, "乙卷", &tags(vec![]),
            src.to_str().unwrap(), root.to_str().unwrap(), true, None, None).unwrap();
        svc.set_series_for_object(&oid1, Some("会空的系列"), Some(1)).unwrap();
        svc.set_series_for_object(&oid2, Some("会空的系列"), Some(2)).unwrap();

        // 移出一卷：系列仍有引用 → 保留
        svc.set_series_for_object(&oid1, None, None).unwrap();
        assert!((store_series_names(&svc)).iter().any(|n| n == "会空的系列"));
        // 移出最后一卷：系列零引用 → 被清理
        svc.set_series_for_object(&oid2, None, None).unwrap();
        assert!(!(store_series_names(&svc)).iter().any(|n| n == "会空的系列"));

        // 删除对象路径：重建系列仅含一卷后删除该对象 → 系列随之清理
        svc.set_series_for_object(&oid1, Some("随删系列"), Some(1)).unwrap();
        svc.delete_object(&oid1, false, None).unwrap();
        assert!(!(store_series_names(&svc)).iter().any(|n| n == "随删系列"));
    }

    fn store_series_names(svc: &LibraryService) -> Vec<String> {
        svc.list_series(true).unwrap().into_iter().map(|s| s.name).collect()
    }

    #[test]
    fn list_series_hides_r18_only_series_and_r18_volumes_by_default() {
        let (svc, d, oid_r18_only) = seeded("lsr18a", "纯R18卷1", tags(vec![("r18", TagValue::Bool(true))]));
        let src = d.join("src");
        let root = d.join("storage");
        let oid_mix_r18 = uuid::Uuid::new_v4().to_string();
        let oid_mix_ok = uuid::Uuid::new_v4().to_string();
        svc.import_directory(&oid_mix_r18, "混合卷1_R18", &tags(vec![("r18", TagValue::Bool(true))]),
            src.to_str().unwrap(), root.to_str().unwrap(), true, None, None).unwrap();
        svc.import_directory(&oid_mix_ok, "混合卷2_普通", &tags(vec![]),
            src.to_str().unwrap(), root.to_str().unwrap(), true, None, None).unwrap();

        svc.set_series_for_object(&oid_r18_only, Some("仅R18系列"), Some(1)).unwrap();
        svc.set_series_for_object(&oid_mix_r18, Some("混合系列"), Some(1)).unwrap();
        svc.set_series_for_object(&oid_mix_ok, Some("混合系列"), Some(2)).unwrap();

        let obj_mix_ok = svc.get_object(&oid_mix_ok).unwrap().unwrap();
        let obj_mix_r18 = svc.get_object(&oid_mix_r18).unwrap().unwrap();

        let hidden = svc.list_series(false).unwrap();
        assert_eq!(hidden.len(), 1, "关闭 R-18 时应隐藏纯 R-18 系列");
        assert_eq!(hidden[0].name, "混合系列");
        assert_eq!(hidden[0].count, 1, "关闭 R-18 时只统计非 R-18 分卷数");
        assert_eq!(
            hidden[0].first_cover.as_deref(),
            obj_mix_ok.cover_image.as_deref(),
            "关闭 R-18 时首封面应取首个非 R-18 分卷"
        );

        let all = svc.list_series(true).unwrap();
        assert_eq!(all.len(), 2, "开启 R-18 时应返回全部系列");
        let mix_all = all.iter().find(|s| s.name == "混合系列").unwrap();
        assert_eq!(mix_all.count, 2);
        assert_eq!(
            mix_all.first_cover.as_deref(),
            obj_mix_r18.cover_image.as_deref()
        );
    }

    #[test]
    fn set_cover_from_file_copies_valid_image_into_object_dir_and_updates_cover() {
        let (svc, d, oid) = seeded("setcov", "封面测试", tags(vec![]));
        let ext_dir = d.join("external");
        fs::create_dir_all(&ext_dir).unwrap();
        let ext_cover = mk_img(&ext_dir, "custom.png");
        let ext_cover2 = mk_img(&ext_dir, "custom2.jpg");

        svc.set_cover_from_file(&oid, &ext_cover).unwrap();
        let obj = svc.get_object(&oid).unwrap().unwrap();
        let cov1 = obj.cover_image.expect("应写入 cover_image");
        assert!(Path::new(&cov1).is_file());
        assert!(cov1.contains(".cover_"), "应复制到对象目录为 .cover_* 文件: {cov1}");
        assert!(crate::library_manager::is_relative_to(&cov1, obj.storage_path.as_deref().unwrap()));

        // 二次换封面：旧 .cover_* 文件应被清理，新封面生效
        svc.set_cover_from_file(&oid, &ext_cover2).unwrap();
        let obj2 = svc.get_object(&oid).unwrap().unwrap();
        let cov2 = obj2.cover_image.unwrap();
        assert_ne!(cov1, cov2);
        assert!(!Path::new(&cov1).exists(), "旧 .cover_* 应被清理");
        assert!(Path::new(&cov2).is_file());
    }

    #[test]
    fn set_cover_from_file_rejects_non_image_file_disguised_as_jpg() {
        let (svc, d, oid) = seeded("badcov", "伪图测试", tags(vec![]));
        let fake = d.join("secret.jpg");
        fs::write(&fake, b"not a real jpeg file").unwrap();
        let err = svc.set_cover_from_file(&oid, fake.to_str().unwrap()).unwrap_err();
        assert_eq!(err.code, crate::error::ErrorCode::Validation);
    }

    #[test]
    fn update_object_rejects_cover_outside_object_dir() {
        let (svc, d, oid) = seeded("covbound", "越界封面", tags(vec![]));
        let outside = d.join("outside.png");
        image::RgbImage::from_pixel(10, 10, image::Rgb([1, 2, 3])).save(&outside).unwrap();

        let err = svc
            .update_object(
                &oid,
                ObjectUpdate {
                    cover_image: Some(outside.to_string_lossy().to_string()),
                    ..Default::default()
                },
            )
            .unwrap_err();
        assert!(err.contains("存储目录"), "应拒绝对象目录外封面: {err}");
    }

    #[test]
    fn delete_object_fail_closed_when_storage_root_missing() {
        let (svc, d) = new_svc("del_fail_closed");
        let src = d.join("src");
        fs::create_dir_all(&src).unwrap();
        mk_img(&src, "a.png");
        let root = d.join("storage");
        fs::create_dir_all(&root).unwrap();
        let oid = uuid::Uuid::new_v4().to_string();
        svc.import_directory(
            &oid,
            "保留测试",
            &tags(vec![]),
            src.to_str().unwrap(),
            root.to_str().unwrap(),
            true,
            None,
            None,
        )
        .unwrap();
        // 注意：此处故意不配置 config["storage_root"]，验证 delete_object(true, None) 不会回退 sp.parent()
        let _stored_sp = svc.get_object(&oid).unwrap().unwrap().storage_path.unwrap();
        let warnings = svc.delete_object(&oid, true, None).unwrap();
        assert!(warnings.iter().any(|w| w.contains("库根")), "缺少库根必须警告并跳过删盘: {warnings:?}");
        assert!(root.join("保留测试").is_dir(), "缺少库根时不得删除目录");
    }

    #[test]
    fn import_append_rejects_nonexistent_object() {
        let (svc, d) = new_svc("append_missing");
        let src = d.join("src");
        fs::create_dir_all(&src).unwrap();
        mk_img(&src, "a.png");
        let root = d.join("storage");
        fs::create_dir_all(&root).unwrap();

        let err = svc
            .import_directory(
                "missing-oid",
                "幽灵对象",
                &tags(vec![]),
                src.to_str().unwrap(),
                root.to_str().unwrap(),
                false,
                None,
                None,
            )
            .unwrap_err();
        assert!(err.contains("不存在"), "应拒绝向不存在对象追加: {err}");
        assert!(!root.join("幽灵对象").exists(), "不得创建孤儿目录");
        assert!(!root.join("unnamed").exists(), "不得创建 unnamed 孤儿目录");
    }

    #[test]
    fn get_cover_info_returns_cover_and_first_image_without_full_load() {
        let (svc, _d, oid) = seeded("cov_info", "轻量封面", tags(vec![]));
        let info = svc.get_cover_info(&oid).unwrap().unwrap();
        assert!(info.cover_image.as_deref().unwrap_or("").ends_with("a.png"));
        assert!(info.first_image.as_deref().unwrap_or("").ends_with("a.png"));
        assert!(svc.get_cover_info("missing-oid").unwrap().is_none());
    }

    #[test]
    fn verify_library_reports_effectively_empty_accounting_for_unregistered() {
        let (svc, _d, oid) = seeded("verify_eff", "空对象判定", tags(vec![]));
        let obj = svc.get_object(&oid).unwrap().unwrap();
        let sp = obj.storage_path.unwrap();
        // 先删光已登记图片记录，使对象 DB image_count = 0，而磁盘仍留有未登记图片
        {
            let db = svc.lock_db();
            for img in db.get_images(&oid).unwrap() {
                db.delete_image(&img.id).unwrap();
            }
        }
        let rep1 = svc.verify_library().unwrap();
        let ov1 = rep1.abnormal.iter().find(|o| o.obj_id == oid).unwrap();
        assert!(!ov1.effectively_empty, "含未登记图片时不应判定为有效空对象");

        // 再删光目录中的未登记图片文件，此时修复后才会成为真正的空对象
        for name in ["a.png", "b.png"] {
            fs::remove_file(Path::new(&sp).join(name)).unwrap();
        }
        let rep2 = svc.verify_library().unwrap();
        let ov2 = rep2.abnormal.iter().find(|o| o.obj_id == oid).unwrap();
        assert!(ov2.effectively_empty, "无未登记图片且 DB 无图时应判定为有效空对象");
    }

    #[test]
    fn update_object_rejected_during_migration() {
        let (svc, _d, oid) = seeded("mig_upd", "迁移锁测试", tags(vec![]));
        svc.migrating.store(true, std::sync::atomic::Ordering::SeqCst);
        let err = svc
            .update_object(
                &oid,
                ObjectUpdate {
                    name: Some("改名".into()),
                    tags: None,
                    cover_image: None,
                    series_name: None,
                    volume: None,
                },
            )
            .unwrap_err();
        svc.migrating.store(false, std::sync::atomic::Ordering::SeqCst);
        assert!(err.contains("迁移"), "迁移中必须拒绝 update_object: {err}");
    }

    #[test]
    fn cached_storage_root_updates_on_set_config_and_migration() {
        let (svc, d) = new_svc("cache_root");
        assert_eq!(svc.cached_storage_root(), None);
        let root1 = d.join("r1");
        fs::create_dir_all(&root1).unwrap();
        svc.set_config("storage_root", root1.to_str().unwrap()).unwrap();
        assert_eq!(svc.cached_storage_root().as_deref(), Some(root1.to_str().unwrap()));

        let root2 = d.join("r2");
        fs::create_dir_all(&root2).unwrap();
        svc.migrate_library(root2.to_str().unwrap(), None).unwrap();
        assert_eq!(svc.cached_storage_root(), svc.get_config("storage_root").unwrap());
        assert!(svc
            .cached_storage_root()
            .as_deref()
            .map(|p| crate::library_manager::normalize_path(p) == crate::library_manager::normalize_path(&root2.to_string_lossy()))
            .unwrap_or(false));
    }

    #[test]
    fn drive_letter_change_works_with_relative_paths() {
        let d = tmp("reldrive");
        let db_path = d.join("lib.db");
        let src = d.join("src");
        fs::create_dir_all(&src).unwrap();
        mk_img(&src, "01.png");
        let root1 = d.join("drive_e/Manga");
        fs::create_dir_all(&root1).unwrap();
        let oid = uuid::Uuid::new_v4().to_string();

        {
            let svc = LibraryService::new(db_path.to_str().unwrap()).unwrap();
            svc.set_config("storage_root", root1.to_str().unwrap()).unwrap();
            svc.import_directory(
                &oid,
                "跨盘测试书",
                &tags(vec![]),
                src.to_str().unwrap(),
                root1.to_str().unwrap(),
                true,
                None,
                None,
            )
            .unwrap();
        }

        // 模拟整盘拷到新盘符，无需数据迁移脚本即可切换 storage_root 访问
        let root2 = d.join("drive_f/Manga");
        fs::create_dir_all(root2.parent().unwrap()).unwrap();
        fs::rename(&root1, &root2).unwrap();

        let svc2 = LibraryService::new(db_path.to_str().unwrap()).unwrap();
        svc2.set_config("storage_root", root2.to_str().unwrap()).unwrap();
        let obj = svc2.get_object(&oid).unwrap().unwrap();
        let expected_dir = root2.join("跨盘测试书");
        assert_eq!(
            crate::library_manager::normalize_lexical_key(obj.storage_path.as_deref().unwrap()),
            crate::library_manager::normalize_lexical_key(&expected_dir.to_string_lossy())
        );
        assert!(Path::new(obj.cover_image.as_deref().unwrap()).is_file());
        assert!(Path::new(obj.first_image.as_deref().unwrap()).is_file());
    }

    #[test]
    fn verify_library_handles_windows_case_differences() {
        let (svc, _d, oid) = seeded("wincase", "大小写测试", tags(vec![]));
        let obj = svc.get_object(&oid).unwrap().unwrap();
        let sp = PathBuf::from(obj.storage_path.unwrap());
        let old_p = sp.join("a.png");
        let tmp_p = sp.join("__tmp_case_rename.png");
        let upper_p = sp.join("A.PNG");
        fs::rename(&old_p, &tmp_p).unwrap();
        fs::rename(&tmp_p, &upper_p).unwrap();

        let rep = svc.verify_library().unwrap();
        if cfg!(target_os = "windows") {
            assert_eq!(rep.unregistered_total, 0, "Windows 仅大小写差异不应重复识别为未登记");
            assert!(rep.abnormal.is_empty(), "Windows 仅大小写差异应判定为健康: {:?}", rep.abnormal);
        } else {
            assert_eq!(rep.unregistered_total, 1);
        }
    }
}
