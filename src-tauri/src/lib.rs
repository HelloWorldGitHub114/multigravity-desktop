mod env_config;
mod mgy;

use env_config::{load_env_settings_strict, save_env_settings, EnvSettings, EnvSettingsPatch};
use mgy::{
    AppPreferences, DevicesListView, GatewayManager, GatewayOverview, LogEntry, PairWaitResult,
    PairingSessionInfo, ServiceUninstallView, UpdateApplyView, UpdateCheckView,
};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, RunEvent, State, WebviewUrl, WebviewWindowBuilder};
use tauri_plugin_opener::OpenerExt;

struct AppState {
    manager: Arc<GatewayManager>,
}

#[tauri::command]
async fn get_overview(
    state: State<'_, AppState>,
    check_service: bool,
) -> Result<GatewayOverview, String> {
    let mgr = Arc::clone(&state.manager);
    tauri::async_runtime::spawn_blocking(move || mgr.get_overview(check_service))
        .await
        .map_err(|e| format!("task join error: {e}"))
}

#[tauri::command]
async fn start_gateway(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<GatewayOverview, String> {
    let mgr = Arc::clone(&state.manager);
    tauri::async_runtime::spawn_blocking(move || mgr.start_managed(&app))
        .await
        .map_err(|e| format!("task join error: {e}"))?
}

#[tauri::command]
async fn stop_gateway(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<GatewayOverview, String> {
    let mgr = Arc::clone(&state.manager);
    tauri::async_runtime::spawn_blocking(move || {
        mgr.stop_managed(Some(&app))?;
        Ok(mgr.get_overview(false))
    })
    .await
    .map_err(|e| format!("task join error: {e}"))?
}

#[tauri::command]
async fn restart_gateway(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<GatewayOverview, String> {
    let mgr = Arc::clone(&state.manager);
    tauri::async_runtime::spawn_blocking(move || mgr.restart_managed(&app))
        .await
        .map_err(|e| format!("task join error: {e}"))?
}

#[tauri::command]
async fn takeover_external_gateway(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<GatewayOverview, String> {
    let mgr = Arc::clone(&state.manager);
    tauri::async_runtime::spawn_blocking(move || mgr.takeover_external_instance(&app))
        .await
        .map_err(|e| format!("task join error: {e}"))?
}

#[tauri::command]
async fn uninstall_os_service(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<ServiceUninstallView, String> {
    let mgr = Arc::clone(&state.manager);
    tauri::async_runtime::spawn_blocking(move || mgr.uninstall_os_service(&app))
        .await
        .map_err(|e| format!("task join error: {e}"))?
}

#[tauri::command]
async fn create_pairing_session(state: State<'_, AppState>) -> Result<PairingSessionInfo, String> {
    let mgr = Arc::clone(&state.manager);
    tauri::async_runtime::spawn_blocking(move || mgr.create_pairing_session())
        .await
        .map_err(|e| format!("task join error: {e}"))?
}

#[tauri::command]
async fn wait_pairing_session(
    state: State<'_, AppState>,
    session_id: String,
    timeout_sec: u32,
) -> Result<PairWaitResult, String> {
    // 派发前同步预留代际票据，保证主线程窗口销毁信号绝不会被排队中的阻塞任务覆盖
    let ticket = state.manager.reserve_pair_wait_ticket()?;
    let mgr = Arc::clone(&state.manager);
    tauri::async_runtime::spawn_blocking(move || {
        mgr.wait_pairing_session_with_ticket(&session_id, timeout_sec, ticket)
    })
    .await
    .map_err(|e| format!("task join error: {e}"))?
}

#[tauri::command]
async fn cancel_pair_wait(state: State<'_, AppState>) -> Result<(), String> {
    let mgr = Arc::clone(&state.manager);
    tauri::async_runtime::spawn_blocking(move || mgr.cancel_pair_wait())
        .await
        .map_err(|e| format!("task join error: {e}"))
}

#[tauri::command]
async fn list_devices(state: State<'_, AppState>) -> Result<DevicesListView, String> {
    let mgr = Arc::clone(&state.manager);
    tauri::async_runtime::spawn_blocking(move || mgr.list_devices())
        .await
        .map_err(|e| format!("task join error: {e}"))?
}

#[tauri::command]
async fn revoke_device(state: State<'_, AppState>, device_id: String) -> Result<(), String> {
    let mgr = Arc::clone(&state.manager);
    tauri::async_runtime::spawn_blocking(move || mgr.revoke_device(&device_id))
        .await
        .map_err(|e| format!("task join error: {e}"))?
}

#[tauri::command]
async fn revoke_all_devices(state: State<'_, AppState>) -> Result<usize, String> {
    let mgr = Arc::clone(&state.manager);
    tauri::async_runtime::spawn_blocking(move || mgr.revoke_all_devices())
        .await
        .map_err(|e| format!("task join error: {e}"))?
}

#[tauri::command]
fn get_logs(state: State<'_, AppState>) -> Vec<LogEntry> {
    state.manager.list_logs()
}

#[tauri::command]
fn clear_logs(state: State<'_, AppState>) -> u64 {
    state.manager.clear_logs()
}

#[tauri::command]
fn export_logs(state: State<'_, AppState>) -> String {
    state.manager.export_sanitized_logs()
}

#[tauri::command]
fn get_env_settings(state: State<'_, AppState>) -> Result<EnvSettings, String> {
    let dir = state.manager.active_data_dir_strict()?;
    load_env_settings_strict(&dir)
}

#[tauri::command]
fn save_env_settings_cmd(
    state: State<'_, AppState>,
    patch: EnvSettingsPatch,
    draft_seq: Option<u64>,
) -> Result<EnvSettings, String> {
    let dir = state.manager.active_data_dir_strict()?;
    let saved = save_env_settings(&dir, &patch)?;
    state.manager.mark_env_config_saved();
    if let Some(seq) = draft_seq {
        state.manager.clear_staged_env_up_to(seq);
    }
    Ok(saved)
}

#[tauri::command]
fn stage_pending_env(
    state: State<'_, AppState>,
    seq: u64,
    patch: Option<EnvSettingsPatch>,
) {
    state.manager.stage_pending_env(seq, patch);
}

#[tauri::command]
fn get_app_preferences(state: State<'_, AppState>) -> AppPreferences {
    state.manager.get_preferences()
}

#[tauri::command]
fn save_app_preferences_cmd(
    state: State<'_, AppState>,
    prefs: AppPreferences,
    draft_seq: Option<u64>,
) -> Result<AppPreferences, String> {
    let saved = state.manager.update_preferences(prefs)?;
    if let Some(seq) = draft_seq {
        state.manager.clear_staged_prefs_up_to(seq);
    }
    Ok(saved)
}

#[tauri::command]
fn stage_pending_prefs(
    state: State<'_, AppState>,
    seq: u64,
    prefs: Option<AppPreferences>,
) {
    state.manager.stage_pending_prefs(seq, prefs);
}

#[tauri::command]
fn get_autostart_enabled(app: AppHandle) -> bool {
    let exe = tauri::process::current_binary(&app.env())
        .or_else(|_| std::env::current_exe())
        .ok();
    mgy::get_autostart_enabled(exe.as_deref())
}

#[tauri::command]
fn set_autostart_enabled(app: AppHandle, enabled: bool) -> Result<bool, String> {
    let exe = tauri::process::current_binary(&app.env())
        .or_else(|_| std::env::current_exe())
        .map_err(|e| format!("无法获取当前程序路径: {e}"))?;
    mgy::set_autostart_enabled(enabled, &exe)
}

#[tauri::command]
async fn check_mgy_update(state: State<'_, AppState>) -> Result<UpdateCheckView, String> {
    let mgr = Arc::clone(&state.manager);
    tauri::async_runtime::spawn_blocking(move || mgr.check_mgy_update())
        .await
        .map_err(|e| format!("task join error: {e}"))?
}

#[tauri::command]
async fn apply_mgy_update(
    app: AppHandle,
    state: State<'_, AppState>,
    expected_path: Option<String>,
    expected_version: Option<String>,
) -> Result<UpdateApplyView, String> {
    let mgr = Arc::clone(&state.manager);
    tauri::async_runtime::spawn_blocking(move || {
        mgr.apply_mgy_update_verified(&app, expected_path.as_deref(), expected_version.as_deref())
    })
    .await
    .map_err(|e| format!("task join error: {e}"))?
}

#[tauri::command]
async fn stop_and_apply_mgy_update(
    app: AppHandle,
    state: State<'_, AppState>,
    expected_path: Option<String>,
    expected_version: Option<String>,
) -> Result<UpdateApplyView, String> {
    let mgr = Arc::clone(&state.manager);
    tauri::async_runtime::spawn_blocking(move || {
        mgr.apply_mgy_update_verified(&app, expected_path.as_deref(), expected_version.as_deref())
    })
    .await
    .map_err(|e| format!("task join error: {e}"))?
}

/// 仅允许定位三个已知受控路径（mgy 可执行文件 / 数据目录 / .env 文件），避免暴露任意文件系统路径
#[tauri::command]
fn reveal_known_path(
    app: AppHandle,
    state: State<'_, AppState>,
    kind: String,
) -> Result<(), String> {
    let target = match kind.as_str() {
        "mgy" => state
            .manager
            .resolve_mgy_binary()
            .ok_or_else(|| "尚未配置有效的 mgy 路径".to_string())?,
        "data_dir" => state.manager.active_data_dir(),
        "env" => {
            let dir = state.manager.active_data_dir();
            let env_file = env_config::resolve_env_path(&dir);
            if env_file.exists() {
                env_file
            } else {
                dir
            }
        }
        _ => return Err("不支持的路径类型".to_string()),
    };
    app.opener()
        .reveal_item_in_dir(target)
        .map_err(|e| format!("打开系统文件管理器失败: {e}"))
}

/// 为 Windows 主窗口加载与当前系统 DPI 精确 1:1 匹配的原生 icon.ico 帧（避免 32x32 被 GDI 拉伸发糊）。
#[cfg(windows)]
fn apply_native_window_icons(win: &tauri::WebviewWindow) {
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetSystemMetrics, LoadImageW, SendMessageW, ICON_BIG, ICON_SMALL, IMAGE_ICON, LR_SHARED,
        SM_CXICON, SM_CXSMICON, SM_CYICON, SM_CYSMICON, WM_SETICON,
    };

    let Ok(hwnd) = win.hwnd() else {
        return;
    };
    unsafe {
        let hinst = GetModuleHandleW(std::ptr::null());
        // tauri-build 默认将 icons/icon.ico 嵌入为 Win32 资源 ID 32512
        let res_id = 32512usize as *const u16;
        let big_w = GetSystemMetrics(SM_CXICON).max(32);
        let big_h = GetSystemMetrics(SM_CYICON).max(32);
        let small_w = GetSystemMetrics(SM_CXSMICON).max(16);
        let small_h = GetSystemMetrics(SM_CYSMICON).max(16);

        let h_big = LoadImageW(hinst, res_id, IMAGE_ICON, big_w, big_h, LR_SHARED);
        if !h_big.is_null() {
            SendMessageW(hwnd.0 as _, WM_SETICON, ICON_BIG as usize, h_big as isize);
        }
        let h_small = LoadImageW(hinst, res_id, IMAGE_ICON, small_w, small_h, LR_SHARED);
        if !h_small.is_null() {
            SendMessageW(hwnd.0 as _, WM_SETICON, ICON_SMALL as usize, h_small as isize);
        }
    }
}

/// 按当前系统托盘小图标像素尺寸（16/20/24/32/48）挑选原生矢量栅格化 PNG，避免托盘被系统二次缩放发糊。
#[cfg(windows)]
fn load_dpi_matched_tray_icon() -> Option<tauri::image::Image<'static>> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSMICON};

    let target = unsafe { GetSystemMetrics(SM_CXSMICON) };
    let bytes: &'static [u8] = if target <= 16 {
        include_bytes!("../icons/16x16.png")
    } else if target <= 20 {
        include_bytes!("../icons/20x20.png")
    } else if target <= 24 {
        include_bytes!("../icons/24x24.png")
    } else if target <= 32 {
        include_bytes!("../icons/32x32.png")
    } else {
        include_bytes!("../icons/48x48.png")
    };
    tauri::image::Image::from_bytes(bytes).ok()
}

/// 在主 UI 线程显示或按需重建主窗口（Win32 窗口必须归属于跑消息循环的主线程）。
fn ensure_main_window(app: &AppHandle) {
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.unminimize();
        let _ = win.show();
        let _ = win.set_focus();
        return;
    }

    #[cfg(target_os = "macos")]
    let builder = WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
        .title("Multigravity Desktop")
        .inner_size(940.0, 620.0)
        .min_inner_size(780.0, 520.0)
        .title_bar_style(tauri::TitleBarStyle::Overlay)
        .hidden_title(true)
        .resizable(true)
        .center();

    #[cfg(not(target_os = "macos"))]
    let builder = WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
        .title("Multigravity Desktop")
        .inner_size(940.0, 620.0)
        .min_inner_size(780.0, 520.0)
        .decorations(false)
        .shadow(true)
        .resizable(true)
        .center();

    match builder.build() {
        Ok(win) => {
            #[cfg(windows)]
            apply_native_window_icons(&win);
            #[cfg(not(windows))]
            if let Some(icon) = app.default_window_icon() {
                let _ = win.set_icon(icon.clone());
            }
            let _ = win.show();
            let _ = win.set_focus();
        }
        Err(err) => {
            let log_path = std::env::temp_dir().join("multigravity-desktop-error.log");
            let _ = std::fs::write(log_path, format!("build main window failed: {err}"));
        }
    }
}

struct ShutdownState {
    started: bool,
    done: bool,
}

struct ShutdownCoordinator {
    state: std::sync::Mutex<ShutdownState>,
    cvar: std::sync::Condvar,
}

impl ShutdownCoordinator {
    fn new() -> Self {
        Self {
            state: std::sync::Mutex::new(ShutdownState {
                started: false,
                done: false,
            }),
            cvar: std::sync::Condvar::new(),
        }
    }

    /// 幂等协调退出清理：首次调用者执行停机并广播完成信号，并发的二次退出/原生退出等待同一完成信号
    fn run_once(
        &self,
        mgr: &Arc<GatewayManager>,
        app: Option<&AppHandle>,
        max_wait: std::time::Duration,
    ) -> bool {
        let mut guard = self.state.lock().unwrap();
        if guard.started {
            if !guard.done {
                let (g, _) = self
                    .cvar
                    .wait_timeout_while(guard, max_wait, |s| !s.done)
                    .unwrap();
                return g.done;
            }
            return true;
        }
        guard.started = true;
        drop(guard);

        // 先同步落盘所有防抖中的设置草稿（覆盖托盘退出与 macOS Cmd+Q / Dock Quit），再停机受管网关
        mgr.flush_staged_settings();
        mgr.stop_managed_for_shutdown(app, max_wait);

        let mut done_guard = self.state.lock().unwrap();
        done_guard.done = true;
        self.cvar.notify_all();
        true
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let manager = Arc::new(GatewayManager::new());
    let tray_mgr = Arc::clone(&manager);
    let startup_mgr = Arc::clone(&manager);
    let exit_mgr = Arc::clone(&manager);
    let win_event_mgr = Arc::clone(&manager);
    let allow_exit = Arc::new(AtomicBool::new(false));
    let tray_allow_exit = Arc::clone(&allow_exit);
    let run_allow_exit = Arc::clone(&allow_exit);
    let shutdown_coord = Arc::new(ShutdownCoordinator::new());
    let tray_shutdown_coord = Arc::clone(&shutdown_coord);
    let exit_shutdown_coord = Arc::clone(&shutdown_coord);
    let minimized_launch = std::env::args().any(|a| a == "--minimized");

    let app = tauri::Builder::default()
        // 三端统一单实例插件（须最先注册）：仅非 --minimized 二次启动时在主线程唤醒已有主窗口
        .plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
            if args.iter().any(|a| a == "--minimized") {
                return;
            }
            let h = app.clone();
            let _ = app.run_on_main_thread(move || {
                ensure_main_window(&h);
            });
        }))
        .plugin(tauri_plugin_opener::init())
        .on_window_event(move |window, event| {
            // 原生窗口销毁会绕过 React unmount：先同步推进代际作废排队中的配对等待，再异步回收已有子进程
            if window.label() == "main" && matches!(event, tauri::WindowEvent::Destroyed) {
                win_event_mgr.bump_pair_wait_gen();
                let mgr = Arc::clone(&win_event_mgr);
                std::thread::spawn(move || mgr.cancel_pair_wait());
            }
        })
        .manage(AppState { manager })
        .setup(move |app| {
            // 系统托盘右键菜单
            let item_open = MenuItem::with_id(app, "open", "打开主界面", true, None::<&str>)?;
            let item_web = MenuItem::with_id(app, "workbench", "打开桌面工作台", true, None::<&str>)?;
            let sep1 = PredefinedMenuItem::separator(app)?;
            let item_start = MenuItem::with_id(app, "start", "启动网关", true, None::<&str>)?;
            let item_stop = MenuItem::with_id(app, "stop", "停止网关", true, None::<&str>)?;
            let item_restart = MenuItem::with_id(app, "restart", "重启网关", true, None::<&str>)?;
            let sep2 = PredefinedMenuItem::separator(app)?;
            let item_quit =
                MenuItem::with_id(app, "quit", "退出 Multigravity Desktop", true, None::<&str>)?;

            let menu = Menu::with_items(
                app,
                &[
                    &item_open,
                    &item_web,
                    &sep1,
                    &item_start,
                    &item_stop,
                    &item_restart,
                    &sep2,
                    &item_quit,
                ],
            )?;

            let mut tray_builder = TrayIconBuilder::with_id("main-tray")
                .tooltip("Multigravity Desktop")
                .menu(&menu)
                .show_menu_on_left_click(false)
                .on_tray_icon_event(|tray, event| {
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = event
                    {
                        ensure_main_window(tray.app_handle());
                    }
                })
                .on_menu_event(move |app, event| {
                    let mgr = Arc::clone(&tray_mgr);
                    match event.id.as_ref() {
                        "open" => ensure_main_window(app),
                        "workbench" => {
                            let h = app.clone();
                            std::thread::spawn(move || {
                                let ov = mgr.get_overview(false);
                                let url = if !ov.workbench_url.is_empty() {
                                    ov.workbench_url
                                } else if let Some(first) = ov.lan_addresses.first() {
                                    first.url.clone()
                                } else {
                                    return;
                                };
                                let _ = h.opener().open_url(url, None::<&str>);
                            });
                        }
                        "start" => {
                            let h = app.clone();
                            std::thread::spawn(move || {
                                let _ = mgr.start_managed(&h);
                            });
                        }
                        "stop" => {
                            let h = app.clone();
                            std::thread::spawn(move || {
                                let _ = mgr.stop_managed(Some(&h));
                            });
                        }
                        "restart" => {
                            let h = app.clone();
                            std::thread::spawn(move || {
                                let _ = mgr.restart_managed(&h);
                            });
                        }
                        "quit" => {
                            let h = app.clone();
                            let allow_flag = Arc::clone(&tray_allow_exit);
                            let coord = Arc::clone(&tray_shutdown_coord);
                            std::thread::spawn(move || {
                                coord.run_once(&mgr, Some(&h), std::time::Duration::from_secs(6));
                                allow_flag.store(true, Ordering::SeqCst);
                                h.exit(0);
                            });
                        }
                        _ => {}
                    }
                });

            #[cfg(windows)]
            let tray_icon = load_dpi_matched_tray_icon().or_else(|| app.default_window_icon().cloned());
            #[cfg(not(windows))]
            let tray_icon = app.default_window_icon().cloned();

            if let Some(icon) = tray_icon {
                tray_builder = tray_builder.icon(icon);
            }
            tray_builder.build(app)?;

            // 非静默启动时按需创建主窗口；开机 --minimized 启动则全程不拉起 WebView
            if !minimized_launch {
                ensure_main_window(app.handle());
            }

            // 如开启“随桌面端自动启动网关”，后台尝试拉起受管 mgy
            if startup_mgr.get_preferences().auto_start_gateway_on_launch {
                let h = app.handle().clone();
                std::thread::spawn(move || {
                    let _ = startup_mgr.start_managed(&h);
                });
            }

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_overview,
            start_gateway,
            stop_gateway,
            restart_gateway,
            takeover_external_gateway,
            uninstall_os_service,
            create_pairing_session,
            wait_pairing_session,
            cancel_pair_wait,
            list_devices,
            revoke_device,
            revoke_all_devices,
            get_logs,
            clear_logs,
            export_logs,
            get_env_settings,
            save_env_settings_cmd,
            stage_pending_env,
            get_app_preferences,
            save_app_preferences_cmd,
            stage_pending_prefs,
            get_autostart_enabled,
            set_autostart_enabled,
            check_mgy_update,
            apply_mgy_update,
            stop_and_apply_mgy_update,
            reveal_known_path,
        ])
        .build(tauri::generate_context!())
        .expect("error while building Multigravity Desktop");

    app.run(move |app_handle, event| {
        match event {
            // 最后一个窗口被关闭销毁时拦截非显式退出以维持托盘常驻；若窗口仍打开时收到系统级退出（如 ⌘Q），放行并走 RunEvent::Exit 清理
            RunEvent::ExitRequested { api, code, .. } => {
                if code.is_none()
                    && !run_allow_exit.load(Ordering::SeqCst)
                    && app_handle.webview_windows().is_empty()
                {
                    api.prevent_exit();
                }
            }
            // macOS 点击 Dock / Finder 重新激活已关闭窗口的常驻应用时重建主窗口
            #[cfg(target_os = "macos")]
            RunEvent::Reopen { .. } => {
                ensure_main_window(app_handle);
            }
            // 兜底覆盖 macOS ⌘Q / Dock Quit / 系统关机等原生退出路径，确保受管子进程必定被终结并回收
            RunEvent::Exit => {
                let done = exit_shutdown_coord.run_once(
                    &exit_mgr,
                    None,
                    std::time::Duration::from_secs(6),
                );
                if !done {
                    exit_mgr.force_kill_managed_child(None);
                }
            }
            _ => {}
        }
    });
}
