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
mod path_utils;
mod protocol;
mod service;
mod thumbnail;

use service::LibraryService;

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
            protocol::protocol_pool().spawn(move || {
                let svc = app.state::<LibraryService>();
                let response = protocol::handle_mangashelf_request(&svc, &url);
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
            commands::get_object_storage_path,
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
