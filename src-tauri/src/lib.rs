//! MangaShelf — Tauri 2 应用入口 (lib)
//!
//! 初始化 LibraryService、注册 commands、配置插件。

use tauri::Manager;

mod commands;
mod config;
mod db;
mod error;
mod file_ops;
mod library_manager;
mod service;
mod thumbnail;

use commands::{
    cached_thumb_path, get_thumbnail_path, is_path_within_storage_root, resolve_image_url,
};
use service::LibraryService;

/// 缩略图生成并发上限。
/// 首次打开详情页时 WebView 会同时涌入上百个图片请求，若每个都裸开线程
/// 各自解码+Lanczos 缩放，会瞬间吃满所有核心（风扇狂转）。用计数信号量
/// 把"重活"（缓存未命中的缩略图生成）限制在少数几个线程，其余排队。
const THUMB_CONCURRENCY: usize = 2;

struct Semaphore {
    count: std::sync::Mutex<usize>,
    cond: std::sync::Condvar,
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
            count: std::sync::Mutex::new(permits),
            cond: std::sync::Condvar::new(),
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

static THUMB_SEMAPHORE: std::sync::OnceLock<Semaphore> = std::sync::OnceLock::new();

fn thumb_semaphore() -> &'static Semaphore {
    THUMB_SEMAPHORE.get_or_init(|| Semaphore::new(THUMB_CONCURRENCY))
}

/// 自定义协议有界工作线程池：避免数百张封面/页图并发加载时无上限 spawn 系统线程
const PROTOCOL_WORKERS: usize = 8;
/// 协议单文件响应大小上限（128 MB），避免超大原图并发读入内存引发 OOM
const MAX_SERVE_IMAGE_BYTES: u64 = 128 * 1024 * 1024;

type ProtocolJob = Box<dyn FnOnce() + Send + 'static>;

struct ProtocolPool {
    tx: std::sync::mpsc::Sender<ProtocolJob>,
}

impl ProtocolPool {
    fn new(workers: usize) -> Self {
        let (tx, rx) = std::sync::mpsc::channel::<ProtocolJob>();
        let rx = std::sync::Arc::new(std::sync::Mutex::new(rx));
        for idx in 0..workers {
            let rx = std::sync::Arc::clone(&rx);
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

    fn spawn(&self, job: impl FnOnce() + Send + 'static) {
        let _ = self.tx.send(Box::new(job));
    }
}

fn protocol_pool() -> &'static ProtocolPool {
    static POOL: std::sync::OnceLock<ProtocolPool> = std::sync::OnceLock::new();
    POOL.get_or_init(|| ProtocolPool::new(PROTOCOL_WORKERS))
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    env_logger::init();

    let db_path = config::db_path();
    log::info!("数据库路径: {db_path}");

    // 服务推迟到 Builder::build() 之后建立：
    // 1) 单实例插件在 build 阶段完成判重，二次启动的进程此时已退出，不会并发打开 SQLite；
    // 2) 配置窗口要到 App::run() 才创建，因此不存在"协议请求早于服务注册"的窗口期。
    let app = tauri::Builder::default()
        // 单实例：二次启动时唤起已有主窗口，随后新进程立即退出
        // （须注册为第一个插件；避免多进程并发写同一 SQLite 库）
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            if let Some(win) = app.get_webview_window("main") {
                let _ = win.show();
                let _ = win.unminimize();
                let _ = win.set_focus();
            }
        }))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .register_asynchronous_uri_scheme_protocol("mangashelf", move |ctx, request, responder| {
            // wry 在 Windows 上将 http://mangashelf.localhost/path 还原为
            // mangashelf://localhost/path 后传给此 handler
            let url = request.uri().to_string();
            log::info!("mangashelf URI request: {}", url);

            // 异步协议交由有界工作线程池处理，既不堵塞 WebView2 UI 线程，也防止线程暴涨
            let app = ctx.app_handle().clone();
            protocol_pool().spawn(move || {
                let svc = app.state::<LibraryService>();
                let Some(_read_guard) = svc.try_begin_protocol_read() else {
                    let resp = tauri::http::Response::builder()
                        .status(503)
                        .body(std::borrow::Cow::Borrowed("Library migration in progress".as_bytes()))
                        .unwrap();
                    responder.respond(resp);
                    return;
                };
                let response = match resolve_image_url(&svc, &url) {
                    Ok((path, thumb_size)) => {
                        if !is_path_within_storage_root(&svc, &path) {
                            log::warn!("拒绝读取图库目录之外的路径: {path} | {url}");
                            tauri::http::Response::builder()
                                .status(403)
                                .body(std::borrow::Cow::Borrowed("Forbidden".as_bytes()))
                                .unwrap()
                        } else if let Some(size) = thumb_size {
                            if !config::is_supported_image(&path) {
                                log::warn!("拒绝将非图片文件作为缩略图源直出: {path}");
                                tauri::http::Response::builder()
                                    .status(415)
                                    .body(std::borrow::Cow::Borrowed(
                                        "Unsupported Media Type".as_bytes(),
                                    ))
                                    .unwrap()
                            } else {
                                // 需要缩略图：先无锁探测缓存，命中则直接读文件（轻，
                                // 不占许可）；未命中则排队生成（重活，受并发上限约束）
                                let sem = thumb_semaphore();
                                let kind = format!("{}_{}", size.0, size.1);
                                if let Some(cached) = cached_thumb_path(&svc, &path, &kind) {
                                    read_file_response(&cached)
                                } else {
                                    let _permit = sem.acquire();
                                    get_thumbnail_path(&svc, &path, &kind)
                                        .map(|p| read_file_response(&p))
                                        .unwrap_or_else(|_| read_file_response(&path))
                                }
                            }
                        } else if !config::is_supported_image(&path) {
                            // 原图或 .thumb 直出时也必须确保是受支持图片（或经魔数验证）
                            match file_ops::sniff_image_file(std::path::Path::new(&path)) {
                                Ok(Some(_)) => read_file_response(&path),
                                _ => tauri::http::Response::builder()
                                    .status(415)
                                    .body(std::borrow::Cow::Borrowed(
                                        "Unsupported Media Type".as_bytes(),
                                    ))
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
                };
                responder.respond(response);
            });
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_state,
            commands::setup,
            commands::validate_name,
            commands::get_objects,
            commands::get_object_detail,
            commands::get_tag_values,
            commands::update_object,
            commands::set_cover_from_file,
            commands::set_last_read,
            commands::get_series,
            commands::list_bookmarks,
            commands::add_bookmark,
            commands::remove_bookmark,
            commands::delete_object,
            commands::import_directory,
            commands::import_files,
            commands::count_images,
            commands::migrate,
            commands::get_config_value,
            commands::set_config_value,
            commands::prune_thumb_cache,
            commands::verify_library,
            commands::apply_verify_fixes,
            commands::get_series_volumes,
            commands::open_in_explorer,
        ])
        // 关闭拦截：迁移/删除/导入/修复进行中时阻止直接退出，确认后才放行
        .on_window_event({
            use std::sync::atomic::{AtomicBool, Ordering};
            let exiting = std::sync::Arc::new(AtomicBool::new(false));
            let dialog_open = std::sync::Arc::new(AtomicBool::new(false));
            move |window, event| {
                if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                    let blocker = window
                        .app_handle()
                        .try_state::<LibraryService>()
                        .and_then(|s| s.active_close_blocker());
                    // 已确认退出（或无后台写任务在跑）：放行
                    if exiting.load(Ordering::SeqCst) || blocker.is_none() {
                        return;
                    }
                    api.prevent_close();
                    // 避免连续点击关闭按钮叠弹多个原生模态框
                    if dialog_open
                        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
                        .is_err()
                    {
                        return;
                    }
                    let message = blocker.unwrap();
                    let win = window.clone();
                    let exiting = exiting.clone();
                    let dialog_open = dialog_open.clone();
                    // 原生模态框会阻塞，放独立线程跑，避免卡死主线程事件循环
                    std::thread::spawn(move || {
                        struct ResetFlag(std::sync::Arc<AtomicBool>);
                        impl Drop for ResetFlag {
                            fn drop(&mut self) {
                                self.0.store(false, Ordering::SeqCst);
                            }
                        }
                        let _reset = ResetFlag(dialog_open);
                        use tauri_plugin_dialog::{DialogExt, MessageDialogButtons};
                        let confirmed = win
                            .app_handle()
                            .dialog()
                            .message(message)
                            .title("MangaShelf")
                            .buttons(MessageDialogButtons::OkCancelCustom(
                                "退出".into(),
                                "取消".into(),
                            ))
                            .blocking_show();
                        if confirmed {
                            exiting.store(true, Ordering::SeqCst);
                            let _ = win.close();
                        }
                    });
                }
            }
        })
        .build(tauri::generate_context!())
        .unwrap_or_else(|e| {
            log::error!("构建 MangaShelf 失败: {e}");
            eprintln!("构建 MangaShelf 失败: {e}");
            std::process::exit(1);
        });

    // 数据库初始化失败不再 panic：release 是 windows_subsystem="windows" 无控制台，
    // panic 表现为进程静默消失。改为弹原生错误对话框后以非零码退出。
    let service = match LibraryService::new(&db_path) {
        Ok(s) => s,
        Err(e) => {
            log::error!("初始化数据库失败: {e}");
            show_startup_error(app.handle(), &db_path, &e);
            std::process::exit(1);
        }
    };
    app.manage(service);
    app.run(|_app, _event| {});
}

/// 启动期致命错误：release 下没有控制台，必须用原生对话框把原因告诉用户
fn show_startup_error(app: &tauri::AppHandle, db_path: &str, err: &str) {
    use tauri_plugin_dialog::{DialogExt, MessageDialogKind};
    app.dialog()
        .message(format!(
            "数据库初始化失败，MangaShelf 无法启动。\n\n数据库：{db_path}\n原因：{err}\n\n若数据库损坏，可尝试用同目录下的 .bak 备份覆盖后重试。"
        ))
        .title("MangaShelf 启动失败")
        .kind(MessageDialogKind::Error)
        .blocking_show();
}

fn read_file_response(path: &str) -> tauri::http::Response<std::borrow::Cow<'static, [u8]>> {
    match std::fs::metadata(path) {
        Ok(meta) if meta.len() > MAX_SERVE_IMAGE_BYTES => {
            log::warn!("拒绝读取超大文件（{} 字节）: {path}", meta.len());
            return tauri::http::Response::builder()
                .status(413)
                .body(std::borrow::Cow::Borrowed("Payload Too Large".as_bytes()))
                .unwrap();
        }
        Err(_) => {
            return tauri::http::Response::builder()
                .status(404)
                .body(std::borrow::Cow::Borrowed("File not found".as_bytes()))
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
                .body(std::borrow::Cow::Owned(data))
                .unwrap()
        }
        Err(_) => tauri::http::Response::builder()
            .status(404)
            .body(std::borrow::Cow::Borrowed("File not found".as_bytes()))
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
