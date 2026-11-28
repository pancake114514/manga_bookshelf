//! `mangashelf://` 自定义协议解析、有界线程池与缩略图按需管线

use std::borrow::Cow;
use std::path::Path;
use std::sync::{Arc, Condvar, Mutex, OnceLock};

use crate::config::{COVER_THUMB_SIZE, GRID_THUMB_SIZE, is_supported_image};
use crate::file_ops;
use crate::path_utils;
use crate::service::LibraryService;
use crate::thumbnail::{self, generate_thumbnail, get_thumb_cache_dir};

/// 缩略图生成并发上限。
/// 首次打开详情页时 WebView 会同时涌入上百个图片请求，若每个都裸开线程
/// 各自解码+Lanczos 缩放，会瞬间吃满所有核心（风扇狂转）。用计数信号量
/// 把"重活"（缓存未命中的缩略图生成）限制在少数几个线程，其余排队。
const THUMB_CONCURRENCY: usize = 2;

/// 自定义协议有界工作线程池：避免数百张封面/页图并发加载时无上限 spawn 系统线程
const PROTOCOL_WORKERS: usize = 8;

/// 协议单文件响应大小上限（128 MB），避免超大原图并发读入内存引发 OOM
const MAX_SERVE_IMAGE_BYTES: u64 = 128 * 1024 * 1024;

struct Semaphore {
    count: Mutex<usize>,
    cond: Condvar,
}

struct SemaphorePermit<'a>(&'a Semaphore);

impl Drop for SemaphorePermit<'_> {
    fn drop(&mut self) {
        self.0.release();
    }
}

impl Semaphore {
    fn new(permits: usize) -> Self {
        Self {
            count: Mutex::new(permits),
            cond: Condvar::new(),
        }
    }

    /// 获取一个 RAII 许可（无可用时阻塞排队，Drop 时自动归还，防 panic 永久死锁）
    fn acquire(&self) -> SemaphorePermit<'_> {
        let mut n = self.count.lock().unwrap_or_else(|p| p.into_inner());
        while *n == 0 {
            n = self.cond.wait(n).unwrap_or_else(|p| p.into_inner());
        }
        *n -= 1;
        SemaphorePermit(self)
    }

    /// 归还一个许可
    fn release(&self) {
        let mut n = self.count.lock().unwrap_or_else(|p| p.into_inner());
        *n += 1;
        self.cond.notify_one();
    }
}

fn thumb_semaphore() -> &'static Semaphore {
    static THUMB_SEMAPHORE: OnceLock<Semaphore> = OnceLock::new();
    THUMB_SEMAPHORE.get_or_init(|| Semaphore::new(THUMB_CONCURRENCY))
}

type ProtocolJob = Box<dyn FnOnce() + Send + 'static>;

pub(crate) struct ProtocolPool {
    tx: std::sync::mpsc::Sender<ProtocolJob>,
}

impl ProtocolPool {
    fn new(workers: usize) -> Self {
        let (tx, rx) = std::sync::mpsc::channel::<ProtocolJob>();
        let rx = Arc::new(Mutex::new(rx));
        for idx in 0..workers {
            let rx = Arc::clone(&rx);
            let _ = std::thread::Builder::new()
                .name(format!("mangashelf-proto-{idx}"))
                .spawn(move || loop {
                    let job = {
                        let guard = rx.lock().unwrap_or_else(|p| p.into_inner());
                        guard.recv()
                    };
                    match job {
                        Ok(job) => job(),
                        Err(_) => break,
                    }
                });
        }
        Self { tx }
    }

    pub(crate) fn spawn(&self, job: impl FnOnce() + Send + 'static) {
        let _ = self.tx.send(Box::new(job));
    }
}

pub(crate) fn protocol_pool() -> &'static ProtocolPool {
    static POOL: OnceLock<ProtocolPool> = OnceLock::new();
    POOL.get_or_init(|| ProtocolPool::new(PROTOCOL_WORKERS))
}

/// 解析自定义协议 URL 并返回本地文件路径与可选缩略图尺寸。
/// Tauri 2 自定义协议在不同平台上 URI 格式不同：
///   Windows:  https://mangashelf.localhost/object/{oid}/cover
///   macOS/Linux: mangashelf://localhost/object/{oid}/cover
/// 统一提取 `/object/{oid}/...` 路径部分进行解析。
pub(crate) fn resolve_image_url(
    svc: &LibraryService,
    url: &str,
) -> Result<(String, Option<(u32, u32)>), String> {
    // 先剥离查询串/片段：封面 URL 带 ?v=<版本> 用于绕过 WebView 缓存，
    // 若直接按完整 URL 分割路径，"cover?v=xxx" 会被当成 kind 而匹配失败
    let bare = url.split(['?', '#']).next().unwrap_or(url);
    let path = bare
        .find("/object/")
        .map(|i| &bare[i + 1..])
        .ok_or("无效的 URL: 缺少 /object/ 路径")?;

    let parts: Vec<&str> = path.split('/').collect();
    if parts.len() < 3 {
        return Err("URL 路径不完整".to_string());
    }
    let oid = parts[1];
    let kind = parts[2];

    match kind {
        "cover" => {
            let info = svc.get_cover_info(oid)?.ok_or("对象不存在")?;
            let cover = info.resolve_file().ok_or("无封面")?;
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
            let img = svc.get_image_by_id(oid, img_id)?.ok_or("图片不存在")?;
            if kind == "thumb" {
                Ok((img.filepath.clone(), Some(GRID_THUMB_SIZE)))
            } else {
                Ok((img.filepath.clone(), None))
            }
        }
        _ => Err(format!("未知的图片类型: {kind}")),
    }
}

/// 判断路径是否严格位于权威 `storage_root` 之内（Fail-Closed：未配置或读库失败一律返回 false）。
pub(crate) fn is_path_within_storage_root(svc: &LibraryService, path: &str) -> bool {
    let Ok(Some(root)) = svc.get_config("storage_root") else {
        return false;
    };
    if root.trim().is_empty() {
        return false;
    }
    path_utils::is_relative_to(path, &root)
}

/// 探测缩略图缓存（不生成）：直接传 `(u32, u32)` 尺寸元组，命中返回路径。
fn cached_thumb_path(
    svc: &LibraryService,
    source_path: &str,
    size: (u32, u32),
) -> Option<String> {
    let root = svc.cached_storage_root()?;
    let cache_dir = get_thumb_cache_dir(&root);
    thumbnail::cached_thumb_path(source_path, &cache_dir, size)
}

/// 生成缩略图并返回路径：直接传 `(u32, u32)` 尺寸元组。
fn get_thumbnail_path(
    svc: &LibraryService,
    source_path: &str,
    size: (u32, u32),
) -> Result<String, String> {
    let root = svc.cached_storage_root().ok_or("图库未配置")?;
    let cache_dir = get_thumb_cache_dir(&root);
    generate_thumbnail(source_path, &cache_dir, size).ok_or_else(|| "缩略图生成失败".to_string())
}

pub(crate) fn handle_mangashelf_request(
    svc: &LibraryService,
    url: &str,
) -> tauri::http::Response<Cow<'static, [u8]>> {
    let Some(_read_guard) = svc.try_begin_protocol_read() else {
        return tauri::http::Response::builder()
            .status(503)
            .body(Cow::Borrowed("Library migration in progress".as_bytes()))
            .unwrap();
    };
    match resolve_image_url(svc, url) {
        Ok((path, thumb_size)) => {
            if !is_path_within_storage_root(svc, &path) {
                log::warn!("拒绝读取图库目录之外的路径: {path} | {url}");
                return tauri::http::Response::builder()
                    .status(403)
                    .body(Cow::Borrowed("Forbidden".as_bytes()))
                    .unwrap();
            }
            if let Some(size) = thumb_size {
                if !is_supported_image(&path) {
                    log::warn!("拒绝将非图片文件作为缩略图源直出: {path}");
                    return tauri::http::Response::builder()
                        .status(415)
                        .body(Cow::Borrowed("Unsupported Media Type".as_bytes()))
                        .unwrap();
                }
                if let Some(cached) = cached_thumb_path(svc, &path, size) {
                    read_file_response(&cached)
                } else {
                    let _permit = thumb_semaphore().acquire();
                    get_thumbnail_path(svc, &path, size)
                        .map(|p| read_file_response(&p))
                        .unwrap_or_else(|_| read_file_response(&path))
                }
            } else if !is_supported_image(&path) {
                match file_ops::sniff_image_file(Path::new(&path)) {
                    Ok(Some(_)) => read_file_response(&path),
                    _ => tauri::http::Response::builder()
                        .status(415)
                        .body(Cow::Borrowed("Unsupported Media Type".as_bytes()))
                        .unwrap(),
                }
            } else {
                read_file_response(&path)
            }
        }
        Err(e) => {
            log::warn!("解析图片 URL 失败: {e} | {url}");
            tauri::http::Response::builder()
                .status(404)
                .body(e.into_bytes().into())
                .unwrap()
        }
    }
}

fn read_file_response(path: &str) -> tauri::http::Response<Cow<'static, [u8]>> {
    match std::fs::metadata(path) {
        Ok(meta) if meta.len() > MAX_SERVE_IMAGE_BYTES => {
            log::warn!("拒绝读取超大文件（{} 字节）: {path}", meta.len());
            return tauri::http::Response::builder()
                .status(413)
                .body(Cow::Borrowed("Payload Too Large".as_bytes()))
                .unwrap();
        }
        Err(_) => {
            return tauri::http::Response::builder()
                .status(404)
                .body(Cow::Borrowed("File not found".as_bytes()))
                .unwrap();
        }
        Ok(_) => {}
    }
    match std::fs::read(path) {
        Ok(data) => {
            let mime = guess_mime(path);
            tauri::http::Response::builder()
                .status(200)
                .header("Content-Type", mime)
                .header("X-Content-Type-Options", "nosniff")
                .header("Cache-Control", "max-age=3600")
                .body(Cow::Owned(data))
                .unwrap()
        }
        Err(_) => tauri::http::Response::builder()
            .status(404)
            .body(Cow::Borrowed("File not found".as_bytes()))
            .unwrap(),
    }
}

fn guess_mime(path: &str) -> &'static str {
    let lower = path.to_lowercase();
    if lower.ends_with(".jpg") || lower.ends_with(".jpeg") {
        "image/jpeg"
    } else if lower.ends_with(".png") {
        "image/png"
    } else if lower.ends_with(".webp") {
        "image/webp"
    } else if lower.ends_with(".gif") {
        "image/gif"
    } else if lower.ends_with(".bmp") {
        "image/bmp"
    } else if lower.ends_with(".tif") || lower.ends_with(".tiff") {
        "image/tiff"
    } else {
        "application/octet-stream"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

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
        assert!(!is_path_within_storage_root(&svc, inside_file.to_str().unwrap()));
        svc.set_config("storage_root", d.join("storage").to_str().unwrap())
            .unwrap();
        assert!(is_path_within_storage_root(&svc, inside_file.to_str().unwrap()));
        assert!(!is_path_within_storage_root(&svc, outside_file.to_str().unwrap()));
    }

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
        svc.set_config("storage_root", d.join("storage").to_str().unwrap())
            .unwrap();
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
        let (with_q, _) =
            resolve_image_url(&svc, &format!("{base}?v=abc123")).expect("带缓存参数的封面 URL 应能解析");
        let (without_q, _) = resolve_image_url(&svc, &base).expect("无查询串应能解析");
        assert_eq!(with_q, without_q, "缓存参数不应影响解析结果");
        assert!(Path::new(&with_q).is_file(), "应解析到真实封面文件");
    }
}
