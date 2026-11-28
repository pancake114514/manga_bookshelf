//! Tauri commands 层 — 替代 Python 版 backend/api.py 的 FastAPI 路由
//!
//! 通过 Tauri IPC 暴露给前端调用的命令，每个命令对应一个原 API 端点。
//! 使用 tauri::State 共享 LibraryService 实例。
//! 图片/缩略图通过 convert_file_src 以前端可访问的 URL 返回。

use std::collections::HashMap;
use std::path::Path;

use serde::{Deserialize, Serialize};
use tauri::State;

use crate::config::{tag_category_order, THUMBNAIL_SIZE, GRID_THUMB_SIZE, COVER_THUMB_SIZE};
use crate::db::{AssembledObject, BookmarkRow, ImageRow, SeriesRow, TagValue, Tags, new_uuid};
use crate::error::AppError;
use crate::library_manager;
use crate::service::LibraryService;
use crate::thumbnail::generate_thumbnail;
use crate::file_ops::{validate_windows_path_name, collect_images};
// ── 请求体 ────────────────────────────────────────────────────────────────────

#[derive(Deserialize)]
pub struct SetupBody {
    pub path: String,
}

#[derive(Deserialize)]
pub struct ObjectPatch {
    pub name: Option<String>,
    pub tags: Option< serde_json::Value>,
    pub cover_image: Option<String>,
    /// 三态：字段缺省（None）= 不改；传 null（Some(None)）= 清除；传字符串（Some(Some(..))）= 设置
    #[serde(default, deserialize_with = "opt_opt")]
    pub series_name: Option<Option<String>>,
    /// 三态：字段缺省（None）= 不改；传 null（Some(None)）= 清除；传整数（Some(Some(..))）= 设置
    #[serde(default, deserialize_with = "opt_opt")]
    pub volume: Option<Option<i64>>,
}

#[derive(Deserialize)]
pub struct LastReadBody {
    pub idx: i64,
}

#[derive(Deserialize)]
pub struct ImportDirectoryBody {
    pub source_dir: String,
    pub name: String,
    #[serde(default)]
    pub tags: serde_json::Value,
    #[serde(default = "default_true")]
    pub is_new: bool,
    pub obj_id: Option<String>,
}

fn default_true() -> bool {
    true
}

#[derive(Deserialize)]
pub struct ImportFilesBody {
    pub obj_id: String,
    pub paths: Vec<String>,
}

#[derive(Deserialize)]
pub struct MigrateBody {
    pub new_root: String,
}

#[derive(Deserialize)]
pub struct ConfigBody {
    pub key: String,
    pub value: String,
}

#[derive(Deserialize)]
pub struct NameBody {
    pub name: String,
}

#[derive(Deserialize)]
pub struct AddBookmarkBody {
    pub obj_id: String,
    pub page_idx: i64,
    pub note: Option<String>,
}

// ── 响应体 ────────────────────────────────────────────────────────────────────

#[derive(Serialize)]
pub struct StateResponse {
    pub storage_root: Option<String>,
    pub valid: bool,
    pub supported_extensions: Vec<String>,
}

#[derive(Serialize)]
pub struct ObjectSummary {
    pub id: String,
    pub name: String,
    #[serde(rename = "type")]
    pub obj_type: String,
    pub tags: serde_json::Value,
    pub image_count: i64,
    pub last_read_idx: i64,
    pub created_at: Option<String>,
    pub cover_url: String,
    pub series_id: Option<String>,
    pub series_name: Option<String>,
    pub volume: Option<i64>,
}

#[derive(Serialize)]
pub struct ObjectDetail {
    pub id: String,
    pub name: String,
    #[serde(rename = "type")]
    pub obj_type: String,
    pub tags: serde_json::Value,
    pub image_count: i64,
    pub last_read_idx: i64,
    pub created_at: Option<String>,
    pub cover_url: String,
    pub images: Vec<ImageSummary>,
    pub series_id: Option<String>,
    pub series_name: Option<String>,
    pub volume: Option<i64>,
}

#[derive(Serialize)]
pub struct ImageSummary {
    pub id: String,
    pub filename: String,
    pub thumb_url: String,
    pub image_url: String,
}

#[derive(Serialize)]
pub struct ImportResult {
    pub ok: bool,
    pub obj_id: Option<String>,
    pub success: i64,
    pub failed: i64,
}

/// 批量导入：统计单个文件夹中受支持图片的数量。
#[tauri::command(async)]
pub fn count_images(dir: String) -> Result<i64, String> {
    if !Path::new(&dir).is_dir() {
        return Err(format!("目录不存在：{dir}"));
    }
    Ok(collect_images(&dir)?.len() as i64)
}

#[derive(Serialize)]
pub struct MigrateResult {
    pub ok: bool,
    pub moved: usize,
    pub warnings: Vec<String>,
}

#[derive(Serialize)]
pub struct SimpleResult {
    pub ok: bool,
    pub error: Option<String>,
}

/// 删除结果：ok 表示 DB 记录已删除；warnings 为不阻断删除的提示
/// （文件被占用删除失败、共享目录跳过等），由前端展示
#[derive(Serialize)]
pub struct DeleteResult {
    pub ok: bool,
    pub warnings: Vec<String>,
}

/// 缩略图缓存清理结果
#[derive(Serialize)]
pub struct PruneResult {
    pub ok: bool,
    pub removed: usize,
    pub freed_bytes: u64,
}

#[derive(Serialize)]
pub struct ConfigResponse {
    pub key: String,
    pub value: Option<String>,
}

// ── 序列化辅助 ────────────────────────────────────────────────────────────────

fn tags_to_json(tags: &Tags) -> serde_json::Value {
    let mut map = serde_json::Map::new();
    for (cat, val) in &tags.0 {
        match val {
            TagValue::Bool(b) => {
                map.insert(cat.clone(), serde_json::Value::Bool(*b));
            }
            TagValue::List(v) => {
                map.insert(
                    cat.clone(),
                    serde_json::Value::Array(v.iter().map(|s| serde_json::Value::String(s.clone())).collect()),
                );
            }
        }
    }
    serde_json::Value::Object(map)
}

fn json_to_tags(value: &serde_json::Value) -> Tags {
    let mut map: HashMap<String, TagValue> = HashMap::new();
    if let Some(obj) = value.as_object() {
        for (cat, val) in obj {
            if cat == "r18" {
                map.insert("r18".into(), TagValue::Bool(val.as_bool().unwrap_or(false)));
            } else if let Some(arr) = val.as_array() {
                let vals: Vec<String> = arr
                    .iter()
                    .filter_map(|v| v.as_str().map(|s| s.to_string()))
                    .collect();
                map.insert(cat.clone(), TagValue::List(vals));
            } else if let Some(s) = val.as_str() {
                map.insert(cat.clone(), TagValue::List(vec![s.to_string()]));
            }
        }
    }
    Tags(map)
}

/// 三态补丁字段反序列化：JSON 缺省 → None（不改）；null → Some(None)（清除）；值 → Some(Some(v))（设置）。
/// serde_json 会把显式 null 映射为 Option 的 None，导致"未传"与"传 null"无法区分；
/// 此访问器拦截 visit_none 并映射为 Some(None)，保留三态语义。
fn opt_opt<'de, D, T>(d: D) -> Result<Option<Option<T>>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::Deserialize<'de>,
{
    struct OptOptVisitor<T>(std::marker::PhantomData<T>);

    impl<'v, U: serde::Deserialize<'v>> serde::de::Visitor<'v> for OptOptVisitor<U> {
        type Value = Option<Option<U>>;

        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("null 或有效值")
        }

        fn visit_none<E>(self) -> Result<Self::Value, E> {
            Ok(Some(None))
        }

        fn visit_unit<E>(self) -> Result<Self::Value, E> {
            Ok(Some(None))
        }

        fn visit_some<D2>(self, d: D2) -> Result<Self::Value, D2::Error>
        where
            D2: serde::Deserializer<'v>,
        {
            Ok(Some(Some(U::deserialize(d)?)))
        }
    }

    d.deserialize_option(OptOptVisitor(std::marker::PhantomData))
}

/// 封面缓存版本：由生效封面的路径派生。
/// WebView 对相同 URL 复用缓存，换封面后路径必变而 URL 不变会继续显示旧图，
/// 故把路径摘要作为查询参数，路径一变 URL 即变（设置封面/封面失效回退首图都覆盖）。
fn cover_version(o: &AssembledObject) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(o.cover_image.as_deref().unwrap_or("").as_bytes());
    hasher.update(b"|");
    hasher.update(o.first_image.as_deref().unwrap_or("").as_bytes());
    hex::encode(&hasher.finalize()[..6])
}

fn serialize_object(o: &AssembledObject) -> ObjectSummary {
    ObjectSummary {
        id: o.id.clone(),
        name: o.name.clone(),
        obj_type: o.obj_type.clone(),
        tags: tags_to_json(&o.tags),
        image_count: o.image_count,
        last_read_idx: o.last_read_idx,
        created_at: o.created_at.clone(),
        cover_url: asset_url(&format!("object/{}/cover?v={}", o.id, cover_version(o))),
        series_id: o.series_id.clone(),
        series_name: o.series_name.clone(),
        volume: o.volume,
    }
}

fn serialize_image(img: &ImageRow, obj_id: &str) -> ImageSummary {
    ImageSummary {
        id: img.id.clone(),
        filename: img.filename.clone(),
        thumb_url: asset_url(&format!("object/{}/thumb/{}", obj_id, img.id)),
        image_url: asset_url(&format!("object/{}/image/{}", obj_id, img.id)),
    }
}

fn storage_root_of(svc: &LibraryService) -> Option<String> {
    svc.cached_storage_root()
}

fn asset_url(path: &str) -> String {
    // Tauri 2 自定义协议 URL 格式因平台而异：
    // Windows (WebView2):  http://mangashelf.localhost/{path}  (默认 http, 非 https)
    // macOS/Linux:         mangashelf://localhost/{path}
    if cfg!(target_os = "windows") {
        format!("http://mangashelf.localhost/{}", path)
    } else {
        format!("mangashelf://localhost/{}", path)
    }
}

// ── Tauri Commands ────────────────────────────────────────────────────────────

#[tauri::command(async)]
pub fn get_state(svc: State<'_, LibraryService>) -> Result<StateResponse, String> {
    let root = svc.get_config("storage_root").ok().flatten();
    let valid = root
        .as_ref()
        .map(|r| Path::new(r).is_dir() && library_manager::check_writable(r).is_ok())
        .unwrap_or(false);
    Ok(StateResponse {
        storage_root: root,
        valid,
        supported_extensions: crate::config::supported_extensions(),
    })
}

#[tauri::command(async)]
pub fn setup(svc: State<'_, LibraryService>, body: SetupBody) -> Result<SimpleResult, String> {
    if let Err(e) = library_manager::check_writable(&body.path) {
        return Ok(SimpleResult { ok: false, error: Some(e) });
    }
    svc.set_config("storage_root", &body.path)?;
    Ok(SimpleResult { ok: true, error: None })
}

#[tauri::command]
pub fn validate_name(body: NameBody) -> Result<SimpleResult, String> {
    match validate_windows_path_name(&body.name) {
        Ok(()) => Ok(SimpleResult { ok: true, error: None }),
        Err(e) => Ok(SimpleResult { ok: false, error: Some(e) }),
    }
}

fn split_object_filters(
    filters: Option<HashMap<String, Vec<String>>>,
) -> (Vec<String>, HashMap<String, Vec<String>>) {
    let mut series_filter: Vec<String> = Vec::new();
    let mut tag_filters: HashMap<String, Vec<String>> = HashMap::new();
    if let Some(map) = filters {
        for (cat, vals) in map {
            if vals.is_empty() {
                continue;
            }
            if cat == "series" {
                series_filter = vals;
            } else {
                tag_filters.insert(cat, vals);
            }
        }
    }
    (series_filter, tag_filters)
}

#[tauri::command(async)]
pub fn get_objects(
    svc: State<'_, LibraryService>,
    q: Option<String>,
    include_r18: Option<bool>,
    filters: Option<HashMap<String, Vec<String>>>,
) -> Result<Vec<ObjectSummary>, String> {
    let q = q.unwrap_or_default();
    let include_r18 = include_r18.unwrap_or(false);
    let (series_filter, tag_filters) = split_object_filters(filters);

    let objects = svc.query_objects(&q, &series_filter, &tag_filters, include_r18)?;
    Ok(objects.iter().map(serialize_object).collect())
}

#[tauri::command(async)]
pub fn get_object_detail(
    svc: State<'_, LibraryService>,
    oid: String,
) -> Result<ObjectDetail, String> {
    let (obj, images) = svc
        .get_object_with_images(&oid)?
        .ok_or("对象不存在")?;
    let image_count = images.len() as i64;
    let detail = ObjectDetail {
        id: obj.id.clone(),
        name: obj.name.clone(),
        obj_type: obj.obj_type.clone(),
        tags: tags_to_json(&obj.tags),
        image_count,
        last_read_idx: obj.last_read_idx,
        created_at: obj.created_at.clone(),
        cover_url: asset_url(&format!(
            "object/{}/cover?v={}",
            obj.id,
            cover_version(&obj)
        )),
        images: images
            .iter()
            .map(|i| serialize_image(i, &obj.id))
            .collect(),
        series_id: obj.series_id.clone(),
        series_name: obj.series_name.clone(),
        volume: obj.volume,
    };
    Ok(detail)
}

#[tauri::command(async)]
pub fn get_tag_values(
    svc: State<'_, LibraryService>,
) -> Result<HashMap<String, Vec<String>>, String> {
    let cats: Vec<&str> = tag_category_order()
        .iter()
        .copied()
        .filter(|&c| c != "r18")
        .collect();
    svc.get_all_tag_values(&cats)
}

#[tauri::command(async)]
pub fn update_object(
    svc: State<'_, LibraryService>,
    oid: String,
    body: ObjectPatch,
) -> Result<SimpleResult, String> {
    // 三态：缺省=不改，null=清除，传值=设置。
    // 四项写在同一个事务里——原实现分四次提交，中途失败会留下"部分保存"。
    let patch = crate::service::ObjectUpdate {
        name: body.name,
        tags: body.tags.map(|t| json_to_tags(&t)),
        cover_image: body.cover_image,
        series_name: body.series_name,
        volume: body.volume,
    };
    svc.update_object(&oid, patch)?;
    Ok(SimpleResult { ok: true, error: None })
}

/// 从本地文件设置封面：校验并复制到对象存储目录内，杜绝将任意库外路径写入 cover_image。
#[tauri::command(async)]
pub fn set_cover_from_file(
    svc: State<'_, LibraryService>,
    oid: String,
    path: String,
) -> Result<SimpleResult, AppError> {
    svc.set_cover_from_file(&oid, &path)?;
    Ok(SimpleResult { ok: true, error: None })
}

#[tauri::command(async)]
pub fn set_last_read(
    svc: State<'_, LibraryService>,
    oid: String,
    body: LastReadBody,
) -> Result<SimpleResult, String> {
    svc.update_last_read(&oid, body.idx)?;
    Ok(SimpleResult { ok: true, error: None })
}

// ── 系列 ──────────────────────────────────────────────────────────────────────

pub(crate) fn resolve_series(
    svc: &LibraryService,
    include_r18: Option<bool>,
) -> Result<Vec<SeriesRow>, String> {
    svc.list_series(include_r18.unwrap_or(false))
}

#[tauri::command(async)]
pub fn get_series(
    svc: State<'_, LibraryService>,
    include_r18: Option<bool>,
) -> Result<Vec<SeriesRow>, String> {
    resolve_series(&svc, include_r18)
}

// ── 书签 ──────────────────────────────────────────────────────────────────────

#[tauri::command(async)]
pub fn list_bookmarks(
    svc: State<'_, LibraryService>,
    oid: String,
) -> Result<Vec<BookmarkRow>, String> {
    svc.list_bookmarks(&oid)
}

#[tauri::command(async)]
pub fn add_bookmark(
    svc: State<'_, LibraryService>,
    body: AddBookmarkBody,
) -> Result<BookmarkRow, String> {
    svc.add_bookmark(&body.obj_id, body.page_idx, body.note.as_deref())
}

#[tauri::command(async)]
pub fn remove_bookmark(
    svc: State<'_, LibraryService>,
    id: i64,
) -> Result<SimpleResult, String> {
    svc.remove_bookmark(id)?;
    Ok(SimpleResult { ok: true, error: None })
}

/// 判断路径是否严格位于权威 `storage_root` 之内（Fail-Closed：未配置或读库失败一律返回 false）。
pub fn is_path_within_storage_root(svc: &LibraryService, path: &str) -> bool {
    let Ok(Some(root)) = svc.get_config("storage_root") else {
        return false;
    };
    if root.trim().is_empty() {
        return false;
    }
    library_manager::is_relative_to(path, &root)
}

/// async：文件删除可能持续数秒（大目录/机械盘），跑独立线程保证
/// 主线程可继续处理窗口事件（含关闭确认），由 LibraryService::active_deletes 守卫计数。
#[tauri::command(async)]
pub fn delete_object(
    svc: State<'_, LibraryService>,
    oid: String,
    delete_files: Option<bool>,
) -> Result<DeleteResult, String> {
    let delete_files = delete_files.unwrap_or(false);
    // 传 None 让 service::delete_object 在锁内直接读取权威 storage_root，避免吞错降级
    let warnings = svc.delete_object(&oid, delete_files, None)?;
    Ok(DeleteResult { ok: true, warnings })
}

/// 重活命令标记 async：在独立线程执行而非 UI 主线程，
/// 避免大库导入/迁移期间窗口冻结（配合服务层"复制阶段不持锁"保证并发命令可用）
#[tauri::command(async)]
pub fn import_directory(
    svc: State<'_, LibraryService>,
    body: ImportDirectoryBody,
) -> Result<ImportResult, String> {
    if !Path::new(&body.source_dir).is_dir() {
        return Err(format!("源目录不存在：{}", body.source_dir));
    }
    let obj_id = body.obj_id.unwrap_or_else(new_uuid);
    let tags = json_to_tags(&body.tags);
    let root = storage_root_of(&svc).ok_or("图库未配置")?;

    let (ok, fail) = svc.import_directory(
        &obj_id,
        &body.name,
        &tags,
        &body.source_dir,
        &root,
        body.is_new,
        None,
        None,
    )?;
    Ok(ImportResult {
        ok: true,
        obj_id: Some(obj_id),
        success: ok,
        failed: fail,
    })
}

#[tauri::command(async)]
pub fn import_files(
    svc: State<'_, LibraryService>,
    body: ImportFilesBody,
) -> Result<ImportResult, String> {
    for p in &body.paths {
        if !Path::new(p).is_file() {
            return Err(format!("文件不存在：{p}"));
        }
    }
    let root = storage_root_of(&svc).ok_or("图库未配置")?;
    let (ok, fail) = svc.import_single_files(&body.obj_id, &body.paths, &root)?;
    Ok(ImportResult {
        ok: true,
        obj_id: Some(body.obj_id),
        success: ok,
        failed: fail,
    })
}

#[tauri::command(async)]
pub fn migrate(
    svc: State<'_, LibraryService>,
    body: MigrateBody,
) -> Result<MigrateResult, String> {
    let (moved, warnings) = svc.migrate_library(&body.new_root, None)?;
    Ok(MigrateResult {
        ok: true,
        moved,
        warnings,
    })
}

#[tauri::command(async)]
pub fn get_config_value(
    svc: State<'_, LibraryService>,
    key: String,
) -> Result<ConfigResponse, String> {
    let value = svc.get_config(&key)?;
    Ok(ConfigResponse { key, value })
}

/// 允许经 IPC 写入的配置键：只放行 UI 偏好（`ui_` 前缀）。
/// `storage_root` 必须走 setup / migrate（带可写校验与迁移流程），
/// 其余内部键（如 `schema_version`）也不接受 IPC 直写——
/// 否则任意 WebView 脚本都能绕过校验改掉库根。
fn is_writable_config_key(key: &str) -> bool {
    let k = key.trim();
    !k.is_empty() && k.len() <= 64 && k.starts_with("ui_")
}

#[tauri::command(async)]
pub fn set_config_value(
    svc: State<'_, LibraryService>,
    body: ConfigBody,
) -> Result<SimpleResult, String> {
    if !is_writable_config_key(&body.key) {
        return Err(format!("不是可写的配置项：{}", body.key));
    }
    svc.set_config(&body.key, &body.value)?;
    Ok(SimpleResult { ok: true, error: None })
}

// ── 图片/缩略图 URL scheme 处理 ───────────────────────────────────────────────

/// 解析自定义协议 URL 并返回本地文件路径
/// Tauri 2 自定义协议在不同平台上 URI 格式不同：
///   Windows:  https://mangashelf.localhost/object/{oid}/cover
///   macOS/Linux: mangashelf://localhost/object/{oid}/cover
/// 统一提取 /object/{oid}/... 路径部分进行解析。
pub fn resolve_image_url(svc: &LibraryService, url: &str) -> Result<(String, Option<(u32, u32)>), String> {
    // 先剥离查询串/片段：封面 URL 带 ?v=<版本> 用于绕过 WebView 缓存，
    // 若直接按完整 URL 分割路径，"cover?v=xxx" 会被当成 kind 而匹配失败
    let bare = url.split(['?', '#']).next().unwrap_or(url);
    // 提取 path 部分：找到 "/object/" 的位置
    let path = bare
        .find("/object/")
        .map(|i| &bare[i + 1..])  // 去掉前导 '/'
        .ok_or("无效的 URL: 缺少 /object/ 路径")?;

    // 分割路径
    let parts: Vec<&str> = path.split('/').collect();
    // parts: ["object", oid, "cover" | "image" | "thumb", img_id?]
    if parts.len() < 3 {
        return Err("URL 路径不完整".to_string());
    }
    let oid = parts[1];
    let kind = parts[2];

    match kind {
        "cover" => {
            let info = svc
                .get_cover_info(oid)?
                .ok_or("对象不存在")?;
            let cover = info.resolve_file().ok_or("无封面")?;
            // .thumb 封面（源目录自带的封面缩略图）本身就是缩放好的小图，
            // 直出原图，跳过缩略图生成；其余封面正常走缩略图管线
            let is_thumb = Path::new(&cover)
                .file_name()
                .and_then(|n| n.to_str())
                .map(|n| n.to_lowercase().starts_with(".thumb"))
                .unwrap_or(false);
            if is_thumb {
                Ok((cover, None))
            } else {
                Ok((cover, Some(COVER_THUMB_SIZE)))
            }
        }
        "image" | "thumb" => {
            if parts.len() < 4 {
                return Err("缺少图片 ID".to_string());
            }
            let img_id = parts[3];
            let img = svc
                .get_image_by_id(oid, img_id)?
                .ok_or("图片不存在")?;
            if kind == "thumb" {
                Ok((img.filepath.clone(), Some(GRID_THUMB_SIZE)))
            } else {
                Ok((img.filepath.clone(), None))
            }
        }
        _ => Err(format!("未知的图片类型: {kind}")),
    }
}

/// 解析缩略图 kind（"{w}_{h}"）为尺寸
fn parse_thumb_kind(kind: &str) -> (u32, u32) {
    kind.split_once('_')
        .and_then(|(w, h)| {
            let w: u32 = w.parse().ok()?;
            let h: u32 = h.parse().ok()?;
            Some((w, h))
        })
        .unwrap_or(THUMBNAIL_SIZE)
}

/// 生成缩略图并返回路径，供 Tauri 的 asset protocol 使用。
/// kind 格式为 "{w}_{h}"，直接解析为尺寸。
pub fn get_thumbnail_path(
    svc: &LibraryService,
    source_path: &str,
    kind: &str,
) -> Result<String, String> {
    let root = storage_root_of(svc).ok_or("图库未配置")?;
    let cache_dir = crate::thumbnail::get_thumb_cache_dir(&root);
    let size = parse_thumb_kind(kind);
    let thumb = generate_thumbnail(source_path, &cache_dir, size)
        .ok_or("缩略图生成失败")?;
    Ok(thumb)
}

/// 探测缩略图缓存（不生成）：命中返回缓存路径，未命中返回 None。
/// 协议层用它把"读缓存"与"排队生成"分开，缓存命中不占并发许可。
pub fn cached_thumb_path(
    svc: &LibraryService,
    source_path: &str,
    kind: &str,
) -> Option<String> {
    let root = storage_root_of(svc)?;
    let cache_dir = crate::thumbnail::get_thumb_cache_dir(&root);
    let size = parse_thumb_kind(kind);
    crate::thumbnail::cached_thumb_path(source_path, &cache_dir, size)
}

// ── 系统集成 ──────────────────────────────────────────────────────────────────

/// 清理缩略图缓存（正确性清理 + 总量上限）。磁盘遍历可能耗时，标记 async。
#[tauri::command(async)]
pub fn prune_thumb_cache(
    svc: State<'_, LibraryService>,
) -> Result<PruneResult, String> {
    let (removed, freed) = svc.prune_thumbnail_cache()?;
    Ok(PruneResult { ok: true, removed, freed_bytes: freed })
}

fn resolve_series_volumes(
    svc: &LibraryService,
    sid: &str,
    include_r18: Option<bool>,
) -> Result<Vec<ObjectSummary>, String> {
    let objects = svc.get_series_volumes(sid, include_r18.unwrap_or(false))?;
    Ok(objects.iter().map(serialize_object).collect())
}

/// 按系列 ID 取全部分卷（详情页侧栏分卷导航）
#[tauri::command(async)]
pub fn get_series_volumes(
    svc: State<'_, LibraryService>,
    sid: String,
    include_r18: Option<bool>,
) -> Result<Vec<ObjectSummary>, String> {
    resolve_series_volumes(&svc, &sid, include_r18)
}

/// 库校验（只读报告）。文件系统遍历可能耗时，标记 async。
#[tauri::command(async)]
pub fn verify_library(
    svc: State<'_, LibraryService>,
) -> Result<crate::service::VerifyReport, String> {
    svc.verify_library()
}

/// 应用库校验修复（三类操作按前端勾选，幂等）
#[tauri::command(async)]
pub fn apply_verify_fixes(
    svc: State<'_, LibraryService>,
    plan: crate::service::VerifyFixPlan,
) -> Result<crate::service::VerifyFixResult, String> {
    svc.apply_verify_fixes(&plan)
}

/// 在系统资源管理器中打开对象的存储目录（Windows: explorer 选中该文件夹）
#[tauri::command(async)]
pub fn open_in_explorer(
    app: tauri::AppHandle,
    svc: State<'_, LibraryService>,
    oid: String,
) -> Result<(), String> {
    let obj = svc
        .get_object(&oid)?
        .ok_or("对象不存在")?;
    let path = obj.storage_path.ok_or("该对象没有存储目录")?;
    if !is_path_within_storage_root(&svc, &path) {
        return Err("存储目录不在当前图库根目录之内，已拒绝打开".to_string());
    }
    if !Path::new(&path).is_dir() {
        return Err(format!("目录不存在：{path}"));
    }
    let display_path = if cfg!(target_os = "windows") {
        path.strip_prefix(r"\\?\").unwrap_or(&path).to_string()
    } else {
        path
    };
    use tauri_plugin_opener::OpenerExt;
    app.opener()
        .reveal_item_in_dir(display_path)
        .map_err(|e| format!("打开资源管理器失败: {e}"))
}


// ── 单元测试 ────────────────────────────────────────────────────────────────
#[cfg(test)]
mod tests {
    use super::*;

    fn sample(cover: Option<&str>) -> crate::db::AssembledObject {
        crate::db::AssembledObject {
            id: "oid".into(),
            obj_type: "directory".into(),
            name: "作品".into(),
            source_path: None,
            storage_path: None,
            cover_image: cover.map(|s| s.to_string()),
            last_read_idx: 0,
            created_at: Some("2026-01-01".into()),
            series_id: None,
            series_name: None,
            volume: None,
            tags: crate::db::Tags(Default::default()),
            image_count: 0,
            first_image: Some("/lib/封面目录/0001.png".into()),
        }
    }

    #[test]
    fn config_key_whitelist_only_allows_ui_prefs() {
        assert!(is_writable_config_key("ui_theme"));
        assert!(is_writable_config_key("ui_sidebar_w_shelf"));
        assert!(is_writable_config_key("ui_reader_double"));
        assert!(!is_writable_config_key("storage_root"));
        assert!(!is_writable_config_key("schema_version"));
        assert!(!is_writable_config_key(""));
        assert!(!is_writable_config_key("   "));
        assert!(!is_writable_config_key(&format!("ui_{}", "x".repeat(80))));
    }

    /// 封面 URL 的版本参数必须随封面路径变化，否则 WebView 会一直显示缓存旧图
    #[test]
    fn cover_version_changes_with_cover_path() {
        let v1 = cover_version(&sample(Some("/lib/封面目录/a.png")));
        let v2 = cover_version(&sample(Some("/lib/封面目录/b.png")));
        assert_ne!(v1, v2, "换封面路径必须改变缓存版本");
        assert_eq!(v1, cover_version(&sample(Some("/lib/封面目录/a.png"))), "同路径版本应稳定");
        assert_ne!(v1, cover_version(&sample(None)), "无显式封面（回退首图）版本应不同");
    }
    use std::fs;

    /// 封面 URL 的缓存参数（?v=...）不能被路径解析当成 kind，
    /// 否则所有封面请求都会 404（封面整片不显示）
    #[test]
    fn resolve_image_url_ignores_cache_buster_query() {
        let d = std::env::temp_dir().join(format!("ms_url_{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(d.join("src")).unwrap();
        image::RgbImage::from_pixel(40, 60, image::Rgb([120, 30, 30]))
            .save(d.join("src/p.png"))
            .unwrap();
        fs::create_dir_all(d.join("storage")).unwrap();
        let svc = LibraryService::new(d.join("lib.db").to_str().unwrap()).unwrap();
        svc.set_config("storage_root", d.join("storage").to_str().unwrap()).unwrap();
        let oid = uuid::Uuid::new_v4().to_string();
        svc.import_directory(
            &oid,
            "封面对象",
            &crate::db::Tags(Default::default()),
            d.join("src").to_str().unwrap(),
            d.join("storage").to_str().unwrap(),
            true,
            None,
            None,
        )
        .unwrap();

        let base = format!("http://mangashelf.localhost/object/{oid}/cover");
        let (with_q, _) = resolve_image_url(&svc, &format!("{base}?v=abc123"))
            .expect("带缓存参数的封面 URL 应能解析");
        let (without_q, _) = resolve_image_url(&svc, &base).expect("无查询串应能解析");
        assert_eq!(with_q, without_q, "缓存参数不应影响解析结果");
        assert!(std::path::Path::new(&with_q).is_file(), "应解析到真实封面文件");
    }

    #[test]
    fn count_images_counts_supported_only() {
        let d = std::env::temp_dir().join(format!("ms_count_{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&d).unwrap();
        for name in ["a.png", "b.jpg", "c.txt", ".thumb.jpg", "d.webp"] {
            if name.ends_with(".txt") {
                fs::write(d.join(name), "x").unwrap();
            } else {
                let p = d.join(name);
                image::RgbImage::from_pixel(20, 30, image::Rgb([9, 9, 9]))
                    .save(&p)
                    .unwrap();
            }
        }
        // a/b/d 三张受支持图片；.thumb.jpg 是隐藏文件不计数，c.txt 非图片
        assert_eq!(count_images(d.to_str().unwrap().to_string()).unwrap(), 3);
    }

    #[test]
    fn count_images_rejects_missing_dir() {
        let d = std::env::temp_dir().join(format!("ms_count_none_{}", uuid::Uuid::new_v4()));
        assert!(count_images(d.to_str().unwrap().to_string()).is_err());
    }

    #[test]
    fn object_patch_distinguishes_missing_and_null() {
        // 字段缺省：None（不改）
        let p: ObjectPatch = serde_json::from_str(r#"{"name":"x"}"#).unwrap();
        assert_eq!(p.series_name, None, "缺省应解析为 None（不改）");
        assert_eq!(p.volume, None);

        // 传 null：Some(None)（清除）
        let p: ObjectPatch =
            serde_json::from_str(r#"{"series_name":null,"volume":null}"#).unwrap();
        assert_eq!(p.series_name, Some(None), "显式 null 应解析为 Some(None)（清除）");
        assert_eq!(p.volume, Some(None));

        // 传值：Some(Some(v))（设置）
        let p: ObjectPatch =
            serde_json::from_str(r#"{"series_name":"S","volume":2}"#).unwrap();
        assert_eq!(p.series_name, Some(Some("S".to_string())));
        assert_eq!(p.volume, Some(Some(2)));

        // 只传其一：另一字段仍为 None（不改）
        let p: ObjectPatch = serde_json::from_str(r#"{"volume":5}"#).unwrap();
        assert_eq!(p.series_name, None);
        assert_eq!(p.volume, Some(Some(5)));
    }

    #[test]
    fn state_response_includes_supported_extensions_without_dots() {
        let exts = crate::config::supported_extensions();
        assert!(!exts.is_empty());
        assert!(exts.iter().all(|e| !e.starts_with('.')));
        assert!(exts.contains(&"jpg".to_string()));
        assert!(exts.contains(&"tiff".to_string()));
        let resp = StateResponse {
            storage_root: Some("/lib".into()),
            valid: true,
            supported_extensions: exts,
        };
        let json = serde_json::to_value(&resp).unwrap();
        assert_eq!(json["valid"], true);
        assert!(json["supported_extensions"].is_array());
    }

    #[test]
    fn app_error_serializes_with_code_and_message() {
        let err = crate::error::AppError::permission_denied("越出图库目录");
        let json = serde_json::to_value(&err).unwrap();
        assert_eq!(json["code"], "PERMISSION_DENIED");
        assert_eq!(json["message"], "越出图库目录");
    }

    #[test]
    fn storage_root_boundary_is_fail_closed() {
        let d = std::env::temp_dir().join(format!("ms_bound_{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(d.join("storage/book")).unwrap();
        fs::create_dir_all(d.join("outside")).unwrap();
        let inside_file = d.join("storage/book/a.png");
        let outside_file = d.join("outside/secret.txt");
        fs::write(&inside_file, b"x").unwrap();
        fs::write(&outside_file, b"secret").unwrap();

        let svc = LibraryService::new(d.join("lib.db").to_str().unwrap()).unwrap();
        // 未配置 storage_root 时必须 Fail-Closed 拒绝
        assert!(!is_path_within_storage_root(&svc, inside_file.to_str().unwrap()));

        svc.set_config("storage_root", d.join("storage").to_str().unwrap()).unwrap();
        assert!(is_path_within_storage_root(&svc, inside_file.to_str().unwrap()));
        assert!(!is_path_within_storage_root(&svc, outside_file.to_str().unwrap()));
    }

    #[test]
    fn series_volumes_hides_r18_by_default() {
        use crate::db::{TagValue, Tags};
        let d = std::env::temp_dir().join(format!("ms_cmd_r18_{}", uuid::Uuid::new_v4()));
        let src1 = d.join("src1");
        let src2 = d.join("src2");
        let root = d.join("storage");
        fs::create_dir_all(&src1).unwrap();
        fs::create_dir_all(&src2).unwrap();
        fs::create_dir_all(&root).unwrap();
        let px = image::RgbImage::from_pixel(4, 4, image::Rgb([10, 20, 30]));
        px.save(src1.join("1.png")).unwrap();
        px.save(src2.join("1.png")).unwrap();

        let svc = LibraryService::new(d.join("lib.db").to_str().unwrap()).unwrap();
        svc.import_directory(
            "vol-normal",
            "正常卷",
            &Tags::default(),
            src1.to_str().unwrap(),
            root.to_str().unwrap(),
            true,
            None,
            None,
        )
        .unwrap();
        let mut r18_map = std::collections::HashMap::new();
        r18_map.insert("r18".to_string(), TagValue::Bool(true));
        svc.import_directory(
            "vol-r18",
            "R18卷",
            &Tags(r18_map),
            src2.to_str().unwrap(),
            root.to_str().unwrap(),
            true,
            None,
            None,
        )
        .unwrap();
        svc.set_series_for_object("vol-normal", Some("测试系列"), Some(1)).unwrap();
        svc.set_series_for_object("vol-r18", Some("测试系列"), Some(2)).unwrap();
        let series_hidden = resolve_series(&svc, None).unwrap();
        assert_eq!(series_hidden.len(), 1);
        assert_eq!(series_hidden[0].count, 1);
        let series_shown = resolve_series(&svc, Some(true)).unwrap();
        assert_eq!(series_shown[0].count, 2);
        let sid = series_shown[0].id.clone();

        let hidden = resolve_series_volumes(&svc, &sid, None).unwrap();
        assert_eq!(hidden.len(), 1);
        assert_eq!(hidden[0].id, "vol-normal");

        let explicit_off = resolve_series_volumes(&svc, &sid, Some(false)).unwrap();
        assert_eq!(explicit_off.len(), 1);

        let shown = resolve_series_volumes(&svc, &sid, Some(true)).unwrap();
        assert_eq!(shown.len(), 2);
    }

    #[test]
    fn get_objects_accepts_structured_filters_map() {
        let json = serde_json::json!({
            "series": ["系列A"],
            "author": ["作者甲", "作者乙"],
            "empty": []
        });
        let map: HashMap<String, Vec<String>> = serde_json::from_value(json).unwrap();
        let (series_filter, tag_filters) = split_object_filters(Some(map));
        assert_eq!(series_filter, vec!["系列A".to_string()]);
        assert_eq!(tag_filters.get("author").unwrap(), &vec!["作者甲".to_string(), "作者乙".to_string()]);
        assert!(!tag_filters.contains_key("empty"));
    }
}