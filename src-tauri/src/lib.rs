mod env_config;
mod mgy;

use env_config::{load_env_settings, save_env_settings, EnvSettings, EnvSettingsPatch};
use mgy::{
    get_windows_autostart, set_windows_autostart, AppPreferences, DevicesListView, GatewayManager,
    GatewayOverview, LogEntry, PairWaitResult, PairingSessionInfo, ServiceUninstallView,
    UpdateApplyView, UpdateCheckView,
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
    let mgr = Arc::clone(&state.manager);
    tauri::async_runtime::spawn_blocking(move || mgr.wait_pairing_session(&session_id, timeout_sec))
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
fn clear_logs(state: State<'_, AppState>) {
    state.manager.clear_logs();
}

#[tauri::command]
fn export_logs(state: State<'_, AppState>) -> String {
    state.manager.export_sanitized_logs()
}

#[tauri::command]
fn get_env_settings(state: State<'_, AppState>) -> EnvSettings {
    let dir = state.manager.active_data_dir();
    load_env_settings(&dir)
}

#[tauri::command]
fn save_env_settings_cmd(
    state: State<'_, AppState>,
    patch: EnvSettingsPatch,
) -> Result<EnvSettings, String> {
    let dir = state.manager.active_data_dir();
    save_env_settings(&dir, &patch)
}

#[tauri::command]
fn get_app_preferences(state: State<'_, AppState>) -> AppPreferences {
    state.manager.get_preferences()
}

#[tauri::command]
fn save_app_preferences_cmd(
    state: State<'_, AppState>,
    prefs: AppPreferences,
) -> Result<AppPreferences, String> {
    state.manager.update_preferences(prefs)
}

#[tauri::command]
fn get_autostart_enabled() -> bool {
    get_windows_autostart()
}

#[tauri::command]
fn set_autostart_enabled(enabled: bool) -> Result<bool, String> {
    set_windows_autostart(enabled)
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
) -> Result<UpdateApplyView, String> {
    let mgr = Arc::clone(&state.manager);
    tauri::async_runtime::spawn_blocking(move || mgr.apply_mgy_update(&app))
        .await
        .map_err(|e| format!("task join error: {e}"))?
}

#[tauri::command]
async fn stop_and_apply_mgy_update(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<UpdateApplyView, String> {
    let mgr = Arc::clone(&state.manager);
    tauri::async_runtime::spawn_blocking(move || mgr.stop_and_apply_mgy_update(&app))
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

#[cfg(windows)]
mod single_instance {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use tauri::AppHandle;
    use windows_sys::Win32::Foundation::{
        CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, INVALID_HANDLE_VALUE,
    };
    use windows_sys::Win32::System::Threading::{
        CreateEventW, CreateMutexW, OpenEventW, SetEvent, WaitForSingleObject,
        EVENT_MODIFY_STATE, INFINITE,
    };

    const MUTEX_NAME: &str = "Local\\MultigravityDesktop_SingleInstance_v1";
    const EVENT_NAME: &str = "Local\\MultigravityDesktop_ShowMain_v1";

    fn to_wide(s: &str) -> Vec<u16> {
        OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
    }

    pub struct InstanceGuard {
        mutex: HANDLE,
        event: HANDLE,
    }

    unsafe impl Send for InstanceGuard {}
    unsafe impl Sync for InstanceGuard {}

    impl Drop for InstanceGuard {
        fn drop(&mut self) {
            unsafe {
                if !self.event.is_null() && self.event != INVALID_HANDLE_VALUE {
                    CloseHandle(self.event);
                }
                if !self.mutex.is_null() && self.mutex != INVALID_HANDLE_VALUE {
                    CloseHandle(self.mutex);
                }
            }
        }
    }

    /// 尝试获取单实例锁。若已有实例在运行，触发唤醒事件并返回 None，由调用方直接退出。
    pub fn acquire_or_signal_existing() -> Option<InstanceGuard> {
        unsafe {
            let mutex_w = to_wide(MUTEX_NAME);
            let mutex = CreateMutexW(std::ptr::null(), 0, mutex_w.as_ptr());
            if mutex.is_null() {
                return None;
            }
            if GetLastError() == ERROR_ALREADY_EXISTS {
                CloseHandle(mutex);
                let event_w = to_wide(EVENT_NAME);
                let existing_ev = OpenEventW(EVENT_MODIFY_STATE, 0, event_w.as_ptr());
                if !existing_ev.is_null() {
                    SetEvent(existing_ev);
                    CloseHandle(existing_ev);
                }
                return None;
            }

            let event_w = to_wide(EVENT_NAME);
            let event = CreateEventW(std::ptr::null(), 0, 0, event_w.as_ptr());
            Some(InstanceGuard { mutex, event })
        }
    }

    /// 启动零占用后台监听线程，收到第二次启动信号时立即重新拉起主窗口。
    pub fn start_wakeup_listener(guard: &InstanceGuard, app: AppHandle) {
        let raw_event = guard.event as usize;
        if raw_event == 0 {
            return;
        }
        std::thread::spawn(move || {
            let ev = raw_event as HANDLE;
            loop {
                let wait = unsafe { WaitForSingleObject(ev, INFINITE) };
                if wait != 0 {
                    break;
                }
                let h = app.clone();
                let _ = app.run_on_main_thread(move || {
                    super::ensure_main_window(&h);
                });
            }
        });
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    #[cfg(windows)]
    let _instance_guard = match single_instance::acquire_or_signal_existing() {
        Some(guard) => Arc::new(guard),
        None => return,
    };
    #[cfg(windows)]
    let setup_guard = Arc::clone(&_instance_guard);

    let manager = Arc::new(GatewayManager::new());
    let tray_mgr = Arc::clone(&manager);
    let startup_mgr = Arc::clone(&manager);
    let allow_exit = Arc::new(AtomicBool::new(false));
    let tray_allow_exit = Arc::clone(&allow_exit);
    let run_allow_exit = Arc::clone(&allow_exit);
    let minimized_launch = std::env::args().any(|a| a == "--minimized");

    let app = tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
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
                                let url = mgr.get_overview(false).workbench_url;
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
                            tray_allow_exit.store(true, Ordering::SeqCst);
                            let h = app.clone();
                            std::thread::spawn(move || {
                                mgr.cancel_pair_wait();
                                let _ = mgr.stop_managed(Some(&h));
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

            // 监听单实例唤醒信号（用户再次双击 exe 时直接弹出主窗口，避免多开冲突）
            #[cfg(windows)]
            single_instance::start_wakeup_listener(&setup_guard, app.handle().clone());

            // 非静默启动时按需创建主窗口；开机 --minimized 启动则全程不拉起 WebView2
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
            get_app_preferences,
            save_app_preferences_cmd,
            get_autostart_enabled,
            set_autostart_enabled,
            check_mgy_update,
            apply_mgy_update,
            stop_and_apply_mgy_update,
            reveal_known_path,
        ])
        .build(tauri::generate_context!())
        .expect("error while building Multigravity Desktop");

    app.run(move |_app_handle, event| {
        // 最后一个窗口被关闭销毁时，仅当显式通过托盘点击退出才结束进程，否则保持后台托盘常驻
        if let RunEvent::ExitRequested { api, code, .. } = event {
            if code.is_none() && !run_allow_exit.load(Ordering::SeqCst) {
                api.prevent_exit();
            }
        }
    });
}
