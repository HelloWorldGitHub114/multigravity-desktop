mod env_config;
mod ui_error;
mod mgy;
mod updater;

use env_config::{load_env_settings_strict, EnvSettings, EnvSettingsPatch};
use mgy::{
    AdoptedPrefsSnapshot, AppPreferences, DevicesListView, GatewayManager, GatewayOverview,
    LogEntry, PairWaitResult, PairingSessionInfo, RevokeDevicesResult, ServiceUninstallView,
    StagedSettingsView, UpdateApplyView, UpdateCheckView,
};
use updater::{DesktopUpdateApplyView, DesktopUpdateCheckView, DesktopUpdater, MgyInstallView};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, RunEvent, State, WebviewUrl, WebviewWindowBuilder};
use tauri_plugin_opener::OpenerExt;

struct AppState {
    manager: Arc<GatewayManager>,
    updater: Arc<DesktopUpdater>,
    allow_exit: Arc<AtomicBool>,
    quit_in_progress: Arc<AtomicBool>,
    last_cancelled_desktop_quit: Arc<std::sync::Mutex<Option<QuitBlockedPayload>>>,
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
async fn set_theme_preference(
    state: State<'_, AppState>,
    theme_mode: String,
) -> Result<String, String> {
    let mgr = Arc::clone(&state.manager);
    let seq = mgr.next_theme_save_seq();
    tauri::async_runtime::spawn_blocking(move || mgr.set_theme_mode_sequenced(&theme_mode, seq))
        .await
        .map_err(|e| format!("task join error: {e}"))?
}

// Linux 托盘创建后需要在原菜单上更新文字，保留各菜单项的句柄。
struct TrayItems([MenuItem<tauri::Wry>; 6]);

fn tray_labels(locale: &str) -> [&'static str; 6] {
    match locale {
        "zh-CN" => [
            "打开主界面",
            "打开桌面工作台",
            "启动网关",
            "停止网关",
            "重启网关",
            "退出 Multigravity Desktop",
        ],
        "zh-Hant" => [
            "開啟主視窗",
            "開啟桌面工作台",
            "啟動閘道",
            "停止閘道",
            "重新啟動閘道",
            "結束 Multigravity Desktop",
        ],
        "ja" => [
            "ウィンドウを開く",
            "ウェブワークベンチを開く",
            "ゲートウェイを起動",
            "ゲートウェイを停止",
            "ゲートウェイを再起動",
            "終了",
        ],
        "tr" => [
            "Pencereyi aç",
            "Web çalışma alanını aç",
            "Ağ geçidini başlat",
            "Ağ geçidini durdur",
            "Ağ geçidini yeniden başlat",
            "Çıkış",
        ],
        "vi" => [
            "Mở cửa sổ",
            "Mở không gian làm việc web",
            "Khởi động cổng",
            "Dừng cổng",
            "Khởi động lại cổng",
            "Thoát",
        ],
        "ko" => [
            "창 열기",
            "웹 작업 공간 열기",
            "게이트웨이 시작",
            "게이트웨이 중지",
            "게이트웨이 다시 시작",
            "종료",
        ],
        "pt-BR" => [
            "Abrir janela",
            "Abrir área de trabalho web",
            "Iniciar gateway",
            "Parar gateway",
            "Reiniciar gateway",
            "Sair",
        ],
        "ru" => [
            "Открыть окно",
            "Открыть веб-интерфейс",
            "Запустить шлюз",
            "Остановить шлюз",
            "Перезапустить шлюз",
            "Выйти",
        ],
        "es" => [
            "Abrir ventana",
            "Abrir espacio de trabajo web",
            "Iniciar puerta de enlace",
            "Detener puerta de enlace",
            "Reiniciar puerta de enlace",
            "Salir",
        ],
        "de" => [
            "Fenster öffnen",
            "Weboberfläche öffnen",
            "Gateway starten",
            "Gateway stoppen",
            "Gateway neu starten",
            "Beenden",
        ],
        "fr" => [
            "Ouvrir la fenêtre",
            "Ouvrir l’espace de travail web",
            "Démarrer la passerelle",
            "Arrêter la passerelle",
            "Redémarrer la passerelle",
            "Quitter",
        ],
        "id" => [
            "Buka jendela",
            "Buka ruang kerja web",
            "Mulai gateway",
            "Hentikan gateway",
            "Mulai ulang gateway",
            "Keluar",
        ],
        "th" => [
            "เปิดหน้าต่าง",
            "เปิดพื้นที่ทำงานบนเว็บ",
            "เริ่มเกตเวย์",
            "หยุดเกตเวย์",
            "เริ่มเกตเวย์ใหม่",
            "ออก",
        ],
        "it" => [
            "Apri finestra",
            "Apri area di lavoro web",
            "Avvia gateway",
            "Arresta gateway",
            "Riavvia gateway",
            "Esci",
        ],
        "pl" => [
            "Otwórz okno",
            "Otwórz panel WWW",
            "Uruchom bramę",
            "Zatrzymaj bramę",
            "Uruchom ponownie bramę",
            "Zakończ",
        ],
        "ar" => [
            "فتح النافذة",
            "فتح مساحة العمل على الويب",
            "تشغيل البوابة",
            "إيقاف البوابة",
            "إعادة تشغيل البوابة",
            "خروج",
        ],
        "uk" => [
            "Відкрити вікно",
            "Відкрити вебінтерфейс",
            "Запустити шлюз",
            "Зупинити шлюз",
            "Перезапустити шлюз",
            "Вийти",
        ],
        "he" => [
            "פתיחת חלון",
            "פתיחת סביבת העבודה בדפדפן",
            "הפעלת השער",
            "עצירת השער",
            "הפעלה מחדש של השער",
            "יציאה",
        ],
        "ms" => [
            "Buka tetingkap",
            "Buka ruang kerja web",
            "Mulakan get laluan",
            "Hentikan get laluan",
            "Mulakan semula get laluan",
            "Keluar",
        ],
        _ => [
            "Open Window",
            "Open Web Workbench",
            "Start Gateway",
            "Stop Gateway",
            "Restart Gateway",
            "Quit Multigravity Desktop",
        ],
    }
}

fn build_tray_menu(app: &AppHandle, locale: &str) -> tauri::Result<Menu<tauri::Wry>> {
    let [open_lbl, web_lbl, start_lbl, stop_lbl, restart_lbl, quit_lbl] = tray_labels(locale);
    let item_open = MenuItem::with_id(app, "open", open_lbl, true, None::<&str>)?;
    let item_web = MenuItem::with_id(app, "workbench", web_lbl, true, None::<&str>)?;
    let sep1 = PredefinedMenuItem::separator(app)?;
    let item_start = MenuItem::with_id(app, "start", start_lbl, true, None::<&str>)?;
    let item_stop = MenuItem::with_id(app, "stop", stop_lbl, true, None::<&str>)?;
    let item_restart = MenuItem::with_id(app, "restart", restart_lbl, true, None::<&str>)?;
    let sep2 = PredefinedMenuItem::separator(app)?;
    let item_quit = MenuItem::with_id(app, "quit", quit_lbl, true, None::<&str>)?;

    let menu = Menu::with_items(
        app,
        &[
            &item_open, &item_web, &sep1, &item_start, &item_stop, &item_restart, &sep2, &item_quit,
        ],
    )?;
    app.manage(TrayItems([item_open, item_web, item_start, item_stop, item_restart, item_quit]));
    Ok(menu)
}

#[derive(serde::Serialize)]
struct LanguageSaveResult {
    language: String,
    tray_error: Option<String>,
}

#[tauri::command]
async fn set_language_preference(
    app: AppHandle,
    state: State<'_, AppState>,
    language_mode: String,
    resolved_lang: String,
    interactive: bool,
) -> Result<LanguageSaveResult, String> {
    let mgr = Arc::clone(&state.manager);
    let seq = mgr.next_language_save_seq();
    tauri::async_runtime::spawn_blocking(move || {
        let language = mgr.set_language_mode_sequenced(&language_mode, seq, interactive)?;
        let locale = if language == "system" { &resolved_lang } else { &language };
        let items = app.state::<TrayItems>();
        let mut tray_error = None;
        // Tauri 的 set_text 在主线程执行并等待结果，写盘锁已释放。
        for (item, label) in items.0.iter().zip(tray_labels(locale)) {
            if seq != mgr.current_language_save_seq() {
                break;
            }
            if let Err(err) = item.set_text(label).or_else(|_| item.set_text(label)) {
                tray_error = Some(err.to_string());
            }
        }
        Ok(LanguageSaveResult { language, tray_error })
    })
    .await
    .map_err(|e| format!("task join error: {e}"))?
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

#[derive(Debug, Clone, serde::Serialize)]
struct ActiveOpsView {
    installing_mgy: bool,
    updating_mgy: bool,
    updating_desktop: bool,
    last_adopted_prefs: Option<AdoptedPrefsSnapshot>,
    last_cancelled_desktop_quit: Option<QuitBlockedPayload>,
}

#[tauri::command]
fn get_active_ops(state: State<'_, AppState>) -> ActiveOpsView {
    ActiveOpsView {
        installing_mgy: state.manager.is_installing_mgy(),
        updating_mgy: state.manager.is_updating_mgy(),
        updating_desktop: state.updater.is_applying(),
        last_adopted_prefs: state.manager.last_adopted_prefs(),
        last_cancelled_desktop_quit: state.last_cancelled_desktop_quit.lock().unwrap().clone(),
    }
}

#[tauri::command]
async fn install_official_mgy(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<MgyInstallView, String> {
    let mgr = Arc::clone(&state.manager);
    tauri::async_runtime::spawn_blocking(move || updater::install_official_mgy(&app, &mgr))
        .await
        .map_err(|e| format!("task join error: {e}"))?
}

#[tauri::command]
fn get_cached_desktop_update(state: State<'_, AppState>) -> Option<DesktopUpdateCheckView> {
    state.updater.get_cached_check()
}

#[tauri::command]
async fn check_desktop_update(
    state: State<'_, AppState>,
    force: bool,
) -> Result<DesktopUpdateCheckView, String> {
    let up = Arc::clone(&state.updater);
    let net_cfg = state.manager.network_config();
    tauri::async_runtime::spawn_blocking(move || up.check_desktop_update(force, &net_cfg))
        .await
        .map_err(|e| format!("task join error: {e}"))?
}

#[tauri::command]
async fn apply_desktop_update(
    app: AppHandle,
    state: State<'_, AppState>,
    expected_check_id: u64,
    target_tag: String,
) -> Result<DesktopUpdateApplyView, String> {
    if state
        .quit_in_progress
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return Err("应用正在退出或更新，请稍候。".to_string());
    }

    let up = Arc::clone(&state.updater);
    let mgr = Arc::clone(&state.manager);
    let allow_exit = Arc::clone(&state.allow_exit);
    let quit_in_progress = Arc::clone(&state.quit_in_progress);
    let last_cancelled_quit = Arc::clone(&state.last_cancelled_desktop_quit);
    let last_cancelled_quit_inner = Arc::clone(&last_cancelled_quit);
    let app_for_up = app.clone();
    let app_for_stop = app.clone();

    let res = tauri::async_runtime::spawn_blocking(move || {
        let mgr_ref = Arc::clone(&mgr);
        let app_for_restart = app_for_stop.clone();
        let stopped_target: Arc<std::sync::Mutex<Option<(std::path::PathBuf, std::path::PathBuf)>>> =
            Arc::new(std::sync::Mutex::new(None));
        let stopped_target_clone = Arc::clone(&stopped_target);
        let handshake_req_id = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let handshake_req_id_clone = Arc::clone(&handshake_req_id);
        let lifecycle_reserved = Arc::new(AtomicBool::new(false));
        let lifecycle_reserved_clone = Arc::clone(&lifecycle_reserved);

        let net_cfg = mgr.network_config();
        let mut result = up.apply_desktop_update(
            &app_for_up,
            expected_check_id,
            &target_tag,
            &net_cfg,
            move || {
                // 若主窗口当前存活（含更新下载期间被重开的新窗口），先与当前文档完成退出交接并记住非零 req_id
                if app_for_stop.get_webview_window("main").is_some() {
                    let req_id = mgr_ref.next_quit_req_id();
                    handshake_req_id_clone.store(req_id, Ordering::SeqCst);
                    let done = mgr_ref.begin_quit_prepare_with_id(req_id);
                    let _ = app_for_stop.emit("mgy-prepare-quit", req_id);
                    let acked = {
                        let (lock, cvar) = &*done;
                        let g = lock.lock().unwrap();
                        let (res_g, _) = cvar
                            .wait_timeout_while(g, Duration::from_millis(1800), |ready| !*ready)
                            .unwrap();
                        *res_g
                    };
                    mgr_ref.clear_quit_prepare(req_id);
                    if !acked && app_for_stop.get_webview_window("main").is_some() {
                        let payload = QuitBlockedPayload {
                            req_id,
                            phase: "prepare_timeout",
                            reason: "前台设置草稿尚未完成交接，已取消本次更新，请确认保存后再试。"
                                .to_string(),
                        };
                        *last_cancelled_quit_inner.lock().unwrap() = Some(payload.clone());
                        let _ = app_for_stop.emit("mgy-quit-blocked", payload);
                        handshake_req_id_clone.store(0, Ordering::SeqCst);
                        return Err(
                            "前台设置草稿尚未完成交接，已取消本次更新，请确认保存后再试。"
                                .to_string(),
                        );
                    }
                }
                mgr_ref.freeze_and_flush_staged_settings(Some(&app_for_stop))?;
                mgr_ref.reserve_desktop_upgrade_lifecycle()?;
                lifecycle_reserved_clone.store(true, Ordering::SeqCst);
                match mgr_ref.stop_managed_for_desktop_upgrade(&app_for_stop) {
                    Ok(running_target) => {
                        *stopped_target_clone.lock().unwrap() = running_target;
                        Ok(())
                    }
                    Err(err) => Err(format!("更新前停止受管网关失败：{err}")),
                }
            });

        let started = matches!(&result, Ok(v) if v.started);
        if !started {
            mgr.unfreeze_staged_settings_after_rollback();
            let target_to_restore = stopped_target.lock().unwrap().take();
            if let Some((orig_bin, orig_data_dir)) = target_to_restore {
                if let Err(restart_err) = mgr.restore_managed_after_desktop_upgrade_rollback(
                    &app_for_restart,
                    (&orig_bin, &orig_data_dir),
                ) {
                    match &mut result {
                        Ok(view) => {
                            view.message = format!(
                                "{}（尝试按原路径自动恢复受管网关失败：{restart_err}）",
                                view.message
                            );
                        }
                        Err(err) => {
                            *err = format!(
                                "{err}（尝试按原路径自动恢复受管网关失败：{restart_err}）"
                            );
                        }
                    }
                }
            }
            if lifecycle_reserved.swap(false, Ordering::SeqCst) {
                mgr.release_desktop_upgrade_lifecycle();
            }
            // 若已对当前活跃窗口发起过退出交接冻结，必须在任意回滚路径上记录并按原非零 req_id 发回解冻对账事件（兜底事件订阅失败）
            let req_id = handshake_req_id.swap(0, Ordering::SeqCst);
            if req_id > 0 {
                let reason = match &result {
                    Ok(v) => v.message.clone(),
                    Err(e) => e.clone(),
                };
                let payload = QuitBlockedPayload {
                    req_id,
                    phase: "native_flush_failed",
                    reason,
                };
                *last_cancelled_quit.lock().unwrap() = Some(payload.clone());
                let _ = app_for_restart.emit("mgy-quit-blocked", payload);
            }
            // 回滚、网关恢复与取消记录全部收尾后再释放 applying 状态并广播空闲事件
            up.finish_apply_after_rollback(&app_for_restart);
        }
        result
    })
    .await
    .map_err(|e| {
        quit_in_progress.store(false, Ordering::SeqCst);
        format!("task join error: {e}")
    })?;

    match &res {
        Ok(view) if view.started => {
            allow_exit.store(true, Ordering::SeqCst);
            let exit_app = app.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(180));
                exit_app.exit(0);
            });
        }
        _ => {
            quit_in_progress.store(false, Ordering::SeqCst);
        }
    }

    res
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
    let builder = {
        #[allow(unused_mut)]
        let mut b = WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
            .title("Multigravity Desktop")
            .inner_size(940.0, 620.0)
            .min_inner_size(780.0, 520.0)
            .decorations(false)
            .shadow(true)
            .resizable(true)
            .center();
        #[cfg(windows)]
        if let Some(wv_dir) = mgy::resolve_portable_webview_data_dir() {
            b = b.data_directory(wv_dir);
        }
        b
    };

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
        fn class_replaceMethod(
            cls: *mut c_void,
            name: Sel,
            imp: *const c_void,
            types: *const c_char,
        ) -> *const c_void;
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
            let sel = sel!(applicationShouldTerminate:);
            let imp = handle_application_should_terminate as *const c_void;
            let types = c"Q@:@".as_ptr();
            // 若 TaoAppDelegate 已自带同名 selector，class_addMethod 会返回 0（NO），此时通过 class_replaceMethod 强制替换
            if class_addMethod(delegate_cls, sel, imp, types) == 0 {
                let _prev_imp = class_replaceMethod(delegate_cls, sel, imp, types);
            }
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
    // 必须在注册单实例插件之前仅等待旧版便携进程彻底退出（避免与正在运行中的另一实例抢删下载文件）
    #[cfg(windows)]
    if !updater::wait_for_old_pid_before_single_instance() {
        return;
    }

    let manager = Arc::new(GatewayManager::new());
    let updater = Arc::new(DesktopUpdater::new());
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
        .manage(AppState {
            manager,
            updater,
            allow_exit: Arc::clone(&allow_exit),
            quit_in_progress: Arc::clone(&quit_in_progress),
            last_cancelled_desktop_quit: Arc::new(std::sync::Mutex::new(None)),
        })
        .setup(move |app| {
            // 静默启动时没有 WebView，直接读取操作系统首选语言。
            let prefs = tray_mgr.get_preferences();
            let locale = prefs.language.as_deref()
                .filter(|mode| *mode != "system")
                .or_else(|| sys_locale::get_locale().as_deref().and_then(mgy::normalize_language_mode))
                .unwrap_or("en");
            let menu = build_tray_menu(app.handle(), locale)?;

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

            // 赢得单实例仲裁后，在后台安全回收本更新器先前登记且归属进程已退出的清理产物
            std::thread::spawn(|| {
                std::thread::sleep(Duration::from_millis(400));
                updater::reclaim_recorded_updater_artifacts();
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
            set_theme_preference,
            set_language_preference,
            get_autostart_enabled,
            set_autostart_enabled,
            check_mgy_update,
            apply_mgy_update,
            stop_and_apply_mgy_update,
            get_active_ops,
            install_official_mgy,
            get_cached_desktop_update,
            check_desktop_update,
            apply_desktop_update,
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
