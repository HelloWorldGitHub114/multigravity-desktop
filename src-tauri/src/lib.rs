mod env_config;
mod mgy;

use env_config::{load_env_settings_strict, EnvSettings, EnvSettingsPatch};
use mgy::{
    AppPreferences, DevicesListView, GatewayManager, GatewayOverview, LogEntry, PairWaitResult,
    PairingSessionInfo, RevokeDevicesResult, ServiceUninstallView, StagedSettingsView,
    UpdateApplyView, UpdateCheckView,
};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, RunEvent, State, WebviewUrl, WebviewWindowBuilder};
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
async fn create_pairing_session(
    state: State<'_, AppState>,
    window_session: u64,
    attempt_id: u64,
) -> Result<PairingSessionInfo, String> {
    let mgr = Arc::clone(&state.manager);
    tauri::async_runtime::spawn_blocking(move || {
        mgr.create_pairing_session(window_session, attempt_id)
    })
    .await
    .map_err(|e| format!("task join error: {e}"))?
}

#[tauri::command]
fn init_document_session(state: State<'_, AppState>) -> u64 {
    let (id, detached) = state.manager.rotate_document_session();
    if let Some(old) = detached {
        std::thread::spawn(move || old.terminate_and_reap());
    }
    id
}

#[tauri::command]
fn ack_quit_prepare(state: State<'_, AppState>, req_id: u64) {
    state.manager.ack_quit_prepare(req_id);
}

#[tauri::command]
async fn wait_pairing_session(
    state: State<'_, AppState>,
    session_id: String,
    timeout_sec: u32,
    window_session: u64,
    attempt_id: u64,
) -> Result<PairWaitResult, String> {
    // 校验窗口会话与尝试编号并同步预留票据；旧窗口或旧尝试的延迟派发绝不会启动等待或误伤新等待
    let Some(ticket) = state
        .manager
        .reserve_pair_wait_ticket_for_window(window_session, attempt_id)?
    else {
        return Ok(PairWaitResult {
            status: "cancelled".to_string(),
            device: None,
            message: String::new(),
        });
    };
    let mgr = Arc::clone(&state.manager);
    tauri::async_runtime::spawn_blocking(move || {
        mgr.wait_pairing_session_with_ticket(
            &session_id,
            timeout_sec,
            ticket,
            window_session,
            attempt_id,
        )
    })
    .await
    .map_err(|e| format!("task join error: {e}"))?
}

#[tauri::command]
async fn cancel_pair_wait(
    state: State<'_, AppState>,
    window_session: Option<u64>,
    attempt_id: Option<u64>,
) -> Result<(), String> {
    let mgr = Arc::clone(&state.manager);
    tauri::async_runtime::spawn_blocking(move || {
        mgr.cancel_pair_wait_scoped(window_session, attempt_id)
    })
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
async fn revoke_devices(
    state: State<'_, AppState>,
    device_ids: Vec<String>,
) -> Result<RevokeDevicesResult, String> {
    let mgr = Arc::clone(&state.manager);
    tauri::async_runtime::spawn_blocking(move || mgr.revoke_devices(&device_ids))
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
fn get_staged_settings(state: State<'_, AppState>) -> StagedSettingsView {
    state.manager.get_staged_settings()
}

#[tauri::command]
fn discard_staged_settings(
    state: State<'_, AppState>,
    window_session: u64,
    env_gen: u64,
    prefs_gen: u64,
) -> Result<(), String> {
    state
        .manager
        .discard_staged_settings(window_session, env_gen, prefs_gen)
}

#[tauri::command]
fn save_env_settings_cmd(
    state: State<'_, AppState>,
    window_session: u64,
    write_gen: u64,
    patch: EnvSettingsPatch,
) -> Result<EnvSettings, String> {
    state
        .manager
        .save_env_settings_checked(window_session, write_gen, &patch)
}

#[tauri::command]
fn stage_pending_env(
    state: State<'_, AppState>,
    window_session: u64,
    stage_gen: u64,
    patch: Option<EnvSettingsPatch>,
) -> Result<(), String> {
    state
        .manager
        .stage_pending_env(window_session, stage_gen, patch)
}

#[tauri::command]
fn get_app_preferences(state: State<'_, AppState>) -> AppPreferences {
    state.manager.get_preferences()
}

#[tauri::command]
fn save_app_preferences_cmd(
    state: State<'_, AppState>,
    window_session: u64,
    write_gen: u64,
    prefs: AppPreferences,
) -> Result<AppPreferences, String> {
    state
        .manager
        .save_app_preferences_checked(window_session, write_gen, prefs)
}

#[tauri::command]
fn stage_pending_prefs(
    state: State<'_, AppState>,
    window_session: u64,
    stage_gen: u64,
    prefs: Option<AppPreferences>,
) -> Result<(), String> {
    state
        .manager
        .stage_pending_prefs(window_session, stage_gen, prefs)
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
    target_tag: Option<String>,
    expected_check_id: Option<u64>,
) -> Result<UpdateApplyView, String> {
    let mgr = Arc::clone(&state.manager);
    tauri::async_runtime::spawn_blocking(move || {
        mgr.apply_mgy_update_verified(
            &app,
            expected_path.as_deref(),
            expected_version.as_deref(),
            target_tag.as_deref(),
            expected_check_id,
        )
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
    target_tag: Option<String>,
    expected_check_id: Option<u64>,
) -> Result<UpdateApplyView, String> {
    let mgr = Arc::clone(&state.manager);
    tauri::async_runtime::spawn_blocking(move || {
        mgr.apply_mgy_update_verified(
            &app,
            expected_path.as_deref(),
            expected_version.as_deref(),
            target_tag.as_deref(),
            expected_check_id,
        )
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

    let mgr = Arc::clone(&app.state::<AppState>().manager);
    mgr.open_window_session();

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
            let _ = mgr.on_main_window_destroyed();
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

    /// 幂等协调退出清理：全程受单一绝对截止时间约束；首次调用者执行草稿落盘与停机并广播完成信号，并发退出方等待同一信号
    fn run_once(
        &self,
        mgr: &Arc<GatewayManager>,
        app: Option<&AppHandle>,
        deadline: Instant,
    ) -> bool {
        let mut guard = self.state.lock().unwrap();
        if guard.started {
            if !guard.done {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    return false;
                }
                let (g, _) = self
                    .cvar
                    .wait_timeout_while(guard, remaining, |s| !s.done)
                    .unwrap();
                return g.done;
            }
            return true;
        }
        guard.started = true;
        drop(guard);

        let _ = mgr.flush_staged_settings(app);
        mgr.stop_managed_for_shutdown(app, deadline);

        let mut done_guard = self.state.lock().unwrap();
        done_guard.done = true;
        self.cvar.notify_all();
        true
    }
}

#[derive(Debug, Clone, serde::Serialize)]
struct QuitBlockedPayload {
    req_id: u64,
    phase: &'static str,
    reason: String,
}

/// 可恢复退出流程（覆盖托盘退出与 macOS 原生 applicationShouldTerminate）：
/// 为每一次退出尝试（含仅托盘退出）分配唯一非零请求 ID；若主窗口存活，先通知前端冻结编辑并排空全部在途暂存 IPC；
/// 确认交接后再冻结并落盘 Rust 暂存区，失败时在主线程原子消费 macOS 原生回复标记、派发事件并释放互斥锁。
fn spawn_recoverable_quit(
    app: AppHandle,
    mgr: Arc<GatewayManager>,
    allow_exit: Arc<AtomicBool>,
    coord: Arc<ShutdownCoordinator>,
    quit_in_progress: Arc<AtomicBool>,
    #[cfg(target_os = "macos")] pending_ns_reply: Arc<AtomicBool>,
) {
    if quit_in_progress
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return;
    }
    std::thread::spawn(move || {
        let quit_req_id = mgr.next_quit_req_id();

        let abort_quit = |phase: &'static str, err: String| {
            mgr.mark_quit_blocked_notice(true);
            let h_ui = app.clone();
            let q_flag = Arc::clone(&quit_in_progress);
            #[cfg(target_os = "macos")]
            let ns_reply = Arc::clone(&pending_ns_reply);
            let payload = QuitBlockedPayload {
                req_id: quit_req_id,
                phase,
                reason: err,
            };
            if app
                .run_on_main_thread(move || {
                    // 在主线程内原子消费 pending_ns_reply 并回复 AppKit，随后再释放 quit_in_progress，彻底避免与并发 Dock Quit 竞态
                    #[cfg(target_os = "macos")]
                    if ns_reply.swap(false, Ordering::SeqCst) {
                        macos_quit::reply_should_terminate(false);
                    }
                    ensure_main_window(&h_ui);
                    let _ = h_ui.emit("mgy-quit-blocked", payload);
                    q_flag.store(false, Ordering::SeqCst);
                })
                .is_err()
            {
                quit_in_progress.store(false, Ordering::SeqCst);
            }
        };

        // 若主窗口当前存在，先等待前端冻结编辑并确认已把最新草稿交接给 Rust，再冻结落盘
        if app.get_webview_window("main").is_some() {
            let done = mgr.begin_quit_prepare_with_id(quit_req_id);
            let _ = app.emit("mgy-prepare-quit", quit_req_id);
            let acked = {
                let (lock, cvar) = &*done;
                let g = lock.lock().unwrap();
                let (res_g, _) = cvar
                    .wait_timeout_while(g, Duration::from_millis(1800), |ready| !*ready)
                    .unwrap();
                *res_g
            };
            mgr.clear_quit_prepare(quit_req_id);
            if !acked && app.get_webview_window("main").is_some() {
                abort_quit(
                    "prepare_timeout",
                    "前台设置草稿尚未完成交接，已取消本次退出，请确认保存后再试。".to_string(),
                );
                return;
            }
        }

        let deadline = Instant::now() + Duration::from_secs(6);
        if let Err(err) = mgr.freeze_and_flush_staged_settings(Some(&app)) {
            abort_quit("native_flush_failed", err);
            return;
        }
        mgr.mark_quit_blocked_notice(false);
        coord.run_once(&mgr, Some(&app), deadline);
        allow_exit.store(true, Ordering::SeqCst);
        #[cfg(target_os = "macos")]
        {
            let h_exit = app.clone();
            let ns_reply = Arc::clone(&pending_ns_reply);
            if app
                .run_on_main_thread(move || {
                    if ns_reply.swap(false, Ordering::SeqCst) {
                        macos_quit::reply_should_terminate(true);
                    } else {
                        h_exit.exit(0);
                    }
                })
                .is_ok()
            {
                return;
            }
        }
        app.exit(0);
    });
}

/// macOS 原生退出拦截：在现有 Tao AppDelegate 类上挂载 `applicationShouldTerminate:`，
/// 使 ⌘Q / 菜单栏 Quit / Dock Quit 均可返回 NSTerminateLater 并在草稿落盘失败时安全取消退出，不破坏 Tao 委托类型。
#[cfg(target_os = "macos")]
mod macos_quit {
    use super::{spawn_recoverable_quit, GatewayManager, ShutdownCoordinator};
    use objc2::runtime::{AnyObject, Bool, Sel};
    use objc2::{class, msg_send, sel};
    use std::ffi::{c_char, c_void};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, OnceLock};
    use tauri::AppHandle;

    const NS_TERMINATE_NOW: usize = 1;
    const NS_TERMINATE_LATER: usize = 2;

    extern "C" {
        fn object_getClass(obj: *mut c_void) -> *mut c_void;
        fn class_addMethod(
            cls: *mut c_void,
            name: Sel,
            imp: *const c_void,
            types: *const c_char,
        ) -> i8;
    }

    pub struct MacQuitContext {
        pub app: AppHandle,
        pub mgr: Arc<GatewayManager>,
        pub allow_exit: Arc<AtomicBool>,
        pub coord: Arc<ShutdownCoordinator>,
        pub quit_in_progress: Arc<AtomicBool>,
        pub pending_ns_reply: Arc<AtomicBool>,
    }

    static QUIT_CTX: OnceLock<MacQuitContext> = OnceLock::new();

    unsafe extern "C" fn handle_application_should_terminate(
        _this: *mut AnyObject,
        _cmd: Sel,
        _sender: *mut AnyObject,
    ) -> usize {
        let Some(ctx) = QUIT_CTX.get() else {
            return NS_TERMINATE_NOW;
        };
        if ctx.allow_exit.load(Ordering::SeqCst) {
            return NS_TERMINATE_NOW;
        }
        ctx.pending_ns_reply.store(true, Ordering::SeqCst);
        spawn_recoverable_quit(
            ctx.app.clone(),
            Arc::clone(&ctx.mgr),
            Arc::clone(&ctx.allow_exit),
            Arc::clone(&ctx.coord),
            Arc::clone(&ctx.quit_in_progress),
            Arc::clone(&ctx.pending_ns_reply),
        );
        NS_TERMINATE_LATER
    }

    pub fn install(ctx: MacQuitContext) {
        let _ = QUIT_CTX.set(ctx);
        unsafe {
            let app_cls = class!(NSApplication);
            let ns_app: *mut AnyObject = msg_send![app_cls, sharedApplication];
            if ns_app.is_null() {
                return;
            }
            let delegate: *mut AnyObject = msg_send![ns_app, delegate];
            if delegate.is_null() {
                return;
            }
            let delegate_cls = object_getClass(delegate as *mut c_void);
            if delegate_cls.is_null() {
                return;
            }
            let _ = class_addMethod(
                delegate_cls,
                sel!(applicationShouldTerminate:),
                handle_application_should_terminate as *const c_void,
                c"Q@:@".as_ptr(),
            );
        }
    }

    pub fn reply_should_terminate(should_terminate: bool) {
        unsafe {
            let app_cls = class!(NSApplication);
            let ns_app: *mut AnyObject = msg_send![app_cls, sharedApplication];
            if !ns_app.is_null() {
                let _: () = msg_send![
                    ns_app,
                    replyToApplicationShouldTerminate: Bool::new(should_terminate)
                ];
            }
        }
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let manager = Arc::new(GatewayManager::new());
    let tray_mgr = Arc::clone(&manager);
    let startup_mgr = Arc::clone(&manager);
    let exit_mgr = Arc::clone(&manager);
    let exit_req_mgr = Arc::clone(&manager);
    let win_event_mgr = Arc::clone(&manager);
    let allow_exit = Arc::new(AtomicBool::new(false));
    let tray_allow_exit = Arc::clone(&allow_exit);
    let run_allow_exit = Arc::clone(&allow_exit);
    let quit_in_progress = Arc::new(AtomicBool::new(false));
    let tray_quit_in_progress = Arc::clone(&quit_in_progress);
    let run_quit_in_progress = Arc::clone(&quit_in_progress);
    let shutdown_coord = Arc::new(ShutdownCoordinator::new());
    let tray_shutdown_coord = Arc::clone(&shutdown_coord);
    let exit_shutdown_coord = Arc::clone(&shutdown_coord);
    #[cfg(target_os = "macos")]
    let pending_ns_reply = Arc::new(AtomicBool::new(false));
    #[cfg(target_os = "macos")]
    let tray_pending_ns_reply = Arc::clone(&pending_ns_reply);
    #[cfg(target_os = "macos")]
    let run_pending_ns_reply = Arc::clone(&pending_ns_reply);
    #[cfg(target_os = "macos")]
    let mac_quit_mgr = Arc::clone(&manager);
    #[cfg(target_os = "macos")]
    let mac_quit_allow_exit = Arc::clone(&allow_exit);
    #[cfg(target_os = "macos")]
    let mac_quit_coord = Arc::clone(&shutdown_coord);
    #[cfg(target_os = "macos")]
    let mac_quit_in_progress = Arc::clone(&quit_in_progress);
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
            // 原生窗口销毁会绕过 React unmount：主线程同步作废窗口会话并分离旧配对子进程，后台仅回收已分离句柄、绝不误伤新窗口
            if window.label() == "main" && matches!(event, tauri::WindowEvent::Destroyed) {
                if let Some(detached) = win_event_mgr.on_main_window_destroyed() {
                    std::thread::spawn(move || detached.terminate_and_reap());
                }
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
                            spawn_recoverable_quit(
                                app.clone(),
                                Arc::clone(&mgr),
                                Arc::clone(&tray_allow_exit),
                                Arc::clone(&tray_shutdown_coord),
                                Arc::clone(&tray_quit_in_progress),
                                #[cfg(target_os = "macos")]
                                Arc::clone(&tray_pending_ns_reply),
                            );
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

            #[cfg(target_os = "macos")]
            macos_quit::install(macos_quit::MacQuitContext {
                app: app.handle().clone(),
                mgr: mac_quit_mgr,
                allow_exit: mac_quit_allow_exit,
                coord: mac_quit_coord,
                quit_in_progress: mac_quit_in_progress,
                pending_ns_reply: Arc::clone(&pending_ns_reply),
            });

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
            init_document_session,
            ack_quit_prepare,
            wait_pairing_session,
            cancel_pair_wait,
            list_devices,
            revoke_device,
            revoke_devices,
            get_logs,
            clear_logs,
            export_logs,
            get_env_settings,
            get_staged_settings,
            discard_staged_settings,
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
            // 最后一个窗口关闭时拦截退出以常驻托盘；若原生退出（如 macOS ⌘Q）时仍有未落盘设置，走可恢复落盘流程避免静默丢草稿
            RunEvent::ExitRequested { api, code, .. } => {
                if code.is_none() && !run_allow_exit.load(Ordering::SeqCst) {
                    if app_handle.webview_windows().is_empty() {
                        api.prevent_exit();
                    } else if run_quit_in_progress.load(Ordering::SeqCst)
                        || exit_req_mgr.has_staged_settings()
                    {
                        api.prevent_exit();
                        spawn_recoverable_quit(
                            app_handle.clone(),
                            Arc::clone(&exit_req_mgr),
                            Arc::clone(&run_allow_exit),
                            Arc::clone(&exit_shutdown_coord),
                            Arc::clone(&run_quit_in_progress),
                            #[cfg(target_os = "macos")]
                            Arc::clone(&run_pending_ns_reply),
                        );
                    }
                }
            }
            // macOS 点击 Dock / Finder 重新激活已关闭窗口的常驻应用时重建主窗口
            #[cfg(target_os = "macos")]
            RunEvent::Reopen { .. } => {
                ensure_main_window(app_handle);
            }
            // 兜底覆盖 macOS ⌘Q / Dock Quit / 系统关机等原生退出路径，受单一绝对截止时间约束确保受管子进程必定回收
            RunEvent::Exit => {
                let deadline = Instant::now() + Duration::from_secs(6);
                let done = exit_shutdown_coord.run_once(&exit_mgr, None, deadline);
                if !done {
                    exit_mgr.force_kill_managed_child(None);
                }
            }
            _ => {}
        }
    });
}
