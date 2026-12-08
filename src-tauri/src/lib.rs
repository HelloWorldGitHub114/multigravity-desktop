mod env_config;
mod mgy;

use env_config::{load_env_settings, save_env_settings, EnvSettings, EnvSettingsPatch};
use mgy::{
    get_windows_autostart, set_windows_autostart, AppPreferences, GatewayManager, GatewayOverview,
    LogEntry, PairedDeviceView, PairingSessionInfo, UpdateCheckView,
};
use std::sync::Arc;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, State, WindowEvent};
use tauri_plugin_opener::OpenerExt;

struct AppState {
    manager: Arc<GatewayManager>,
}

#[tauri::command]
fn get_overview(state: State<'_, AppState>, check_service: bool) -> GatewayOverview {
    state.manager.get_overview(check_service)
}

#[tauri::command]
fn start_gateway(app: AppHandle, state: State<'_, AppState>) -> Result<GatewayOverview, String> {
    state.manager.start_managed(&app)
}

#[tauri::command]
fn stop_gateway(app: AppHandle, state: State<'_, AppState>) -> Result<GatewayOverview, String> {
    state.manager.stop_managed(Some(&app))?;
    Ok(state.manager.get_overview(false))
}

#[tauri::command]
fn restart_gateway(app: AppHandle, state: State<'_, AppState>) -> Result<GatewayOverview, String> {
    state.manager.restart_managed(&app)
}

#[tauri::command]
fn takeover_external_gateway(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<GatewayOverview, String> {
    state.manager.takeover_external_instance(&app)
}

#[tauri::command]
fn create_pairing_session(state: State<'_, AppState>) -> Result<PairingSessionInfo, String> {
    state.manager.create_pairing_session()
}

#[tauri::command]
fn list_devices(state: State<'_, AppState>) -> Result<Vec<PairedDeviceView>, String> {
    state.manager.list_devices()
}

#[tauri::command]
fn revoke_device(state: State<'_, AppState>, device_id: String) -> Result<(), String> {
    state.manager.revoke_device(&device_id)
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
fn check_mgy_update(state: State<'_, AppState>) -> Result<UpdateCheckView, String> {
    state.manager.check_mgy_update()
}

fn show_main_window(app: &AppHandle) {
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.unminimize();
        let _ = win.show();
        let _ = win.set_focus();
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let manager = Arc::new(GatewayManager::new());
    let tray_mgr = Arc::clone(&manager);
    let startup_mgr = Arc::clone(&manager);
    let minimized_launch = std::env::args().any(|a| a == "--minimized");

    tauri::Builder::default()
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
            let item_quit = MenuItem::with_id(app, "quit", "退出 Multigravity Desktop", true, None::<&str>)?;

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
                        show_main_window(tray.app_handle());
                    }
                })
                .on_menu_event(move |app, event| {
                    let mgr = Arc::clone(&tray_mgr);
                    match event.id.as_ref() {
                        "open" => show_main_window(app),
                        "workbench" => {
                            let url = mgr.get_overview(false).workbench_url;
                            let _ = app.opener().open_url(url, None::<&str>);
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
                            let _ = mgr.stop_managed(Some(app));
                            app.exit(0);
                        }
                        _ => {}
                    }
                });

            if let Some(icon) = app.default_window_icon() {
                tray_builder = tray_builder.icon(icon.clone());
            }
            tray_builder.build(app)?;

            // 开机静默启动模式直接隐藏进托盘
            if minimized_launch {
                if let Some(win) = app.get_webview_window("main") {
                    let _ = win.hide();
                }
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
        .on_window_event(|window, event| {
            // 点右上角关闭默认最小化进系统托盘，避免误关断网
            if let WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let _ = window.hide();
            }
        })
        .invoke_handler(tauri::generate_handler![
            get_overview,
            start_gateway,
            stop_gateway,
            restart_gateway,
            takeover_external_gateway,
            create_pairing_session,
            list_devices,
            revoke_device,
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
        ])
        .run(tauri::generate_context!())
        .expect("error while running Multigravity Desktop");
}
