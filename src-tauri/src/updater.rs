use crate::mgy::{self, AppPreferences, GatewayManager};
use flate2::read::GzDecoder;
use semver::Version;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tar::Archive;
use tauri::{AppHandle, Emitter};
use zip::ZipArchive;

const DESKTOP_REPO_OWNER: &str = "HelloWorldGitHub114";
const DESKTOP_REPO_NAME: &str = "multigravity-desktop";
const MGY_REPO_OWNER: &str = "GHSaiMo";
const MGY_REPO_NAME: &str = "antigravity-mobile";

const ALLOWED_GITHUB_HOSTS: &[&str] = &[
    "api.github.com",
    "github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
    "github-releases.githubusercontent.com",
];

const MAX_REDIRECTS: usize = 5;
const MAX_JSON_BYTES: u64 = 512 * 1024;
const MAX_CHECKSUM_BYTES: u64 = 256 * 1024;
const MAX_ARCHIVE_BYTES: u64 = 96 * 1024 * 1024;
const MAX_EXTRACTED_BINARY_BYTES: u64 = 128 * 1024 * 1024;
const AUTO_CHECK_COOLDOWN: Duration = Duration::from_secs(6 * 60 * 60);

static TEMP_FILE_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NetworkConfig {
    /// "system"（默认）| "direct"（直连）| "custom"（自定义 HTTP/HTTPS 代理）
    pub proxy_mode: String,
    pub custom_proxy_url: Option<String>,
    pub github_mirror_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ParsedMirrorOrigin {
    scheme: String,
    host_lower: String,
    port: u16,
    origin: String,
    prefix_url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DownloadProgressPayload {
    /// "mgy" | "desktop"
    pub kind: String,
    /// "fetching_meta" | "downloading" | "verifying" | "extracting"
    pub phase: String,
    pub downloaded_bytes: u64,
    pub total_bytes: Option<u64>,
}

fn emit_download_progress(
    app: &AppHandle,
    kind: &str,
    phase: &str,
    downloaded_bytes: u64,
    total_bytes: Option<u64>,
) {
    let _ = app.emit(
        "mgy-download-progress",
        DownloadProgressPayload {
            kind: kind.to_string(),
            phase: phase.to_string(),
            downloaded_bytes,
            total_bytes,
        },
    );
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MgyInstallView {
    pub installed_version: String,
    pub target_path: String,
    pub release_tag: String,
    pub checksum_verified: bool,
    pub adopted_prefs: AppPreferences,
    pub adopted_window_session: u64,
    pub adopted_prefs_write_gen: u64,
    pub adopted_prefs_stage_gen: u64,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DesktopUpdateCheckView {
    pub check_id: u64,
    pub current_version: String,
    pub latest_version: String,
    pub release_tag: String,
    pub up_to_date: bool,
    pub update_available: bool,
    /// "windows_installer" | "windows_portable" | "macos_bundle" | "linux_source" | "dev"
    pub install_mode: String,
    pub can_self_update: bool,
    pub release_url: String,
    pub release_notes: String,
    pub checked_at_ms: u64,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DesktopUpdateApplyView {
    pub started: bool,
    pub install_mode: String,
    pub target_version: String,
    pub checksum_verified: bool,
    pub error_code: Option<String>,
    pub message: String,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DesktopInstallMode {
    WindowsInstaller,
    WindowsPortable,
    MacosBundle,
    LinuxSource,
    Dev,
}

impl DesktopInstallMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::WindowsInstaller => "windows_installer",
            Self::WindowsPortable => "windows_portable",
            Self::MacosBundle => "macos_bundle",
            Self::LinuxSource => "linux_source",
            Self::Dev => "dev",
        }
    }
}

#[derive(Debug, Clone)]
struct GithubAsset {
    name: String,
    download_url: String,
}

#[derive(Debug, Clone)]
struct GithubReleaseInfo {
    tag_name: String,
    html_url: String,
    body: String,
    assets: Vec<GithubAsset>,
}

#[derive(Debug, Clone)]
struct CachedDesktopCheck {
    view: DesktopUpdateCheckView,
    checked_at: Instant,
    asset_name: Option<String>,
    asset_url: Option<String>,
    checksums_url: Option<String>,
}

pub struct DesktopUpdater {
    check_seq: AtomicU64,
    check_io_lock: Mutex<()>,
    applying: AtomicBool,
    cached: Mutex<Option<CachedDesktopCheck>>,
}

impl DesktopUpdater {
    pub fn new() -> Self {
        Self {
            check_seq: AtomicU64::new(0),
            check_io_lock: Mutex::new(()),
            applying: AtomicBool::new(false),
            cached: Mutex::new(None),
        }
    }

    pub fn get_cached_check(&self) -> Option<DesktopUpdateCheckView> {
        self.cached.lock().unwrap().as_ref().map(|c| c.view.clone())
    }

    pub fn is_applying(&self) -> bool {
        self.applying.load(Ordering::SeqCst)
    }

    /// 检查桌面端自身新版本；串行化网络检查并在请求前分配单调代际，避免开关窗口重叠请求导致旧结果覆盖新结果
    pub fn check_desktop_update(
        &self,
        force: bool,
        net_cfg: &NetworkConfig,
    ) -> Result<DesktopUpdateCheckView, String> {
        if !force {
            if let Some(cached) = self.cached.lock().unwrap().as_ref() {
                if cached.checked_at.elapsed() < AUTO_CHECK_COOLDOWN {
                    return Ok(cached.view.clone());
                }
            }
        }

        let _io_guard = self.check_io_lock.lock().unwrap();
        if !force {
            if let Some(cached) = self.cached.lock().unwrap().as_ref() {
                if cached.checked_at.elapsed() < AUTO_CHECK_COOLDOWN {
                    return Ok(cached.view.clone());
                }
            }
        }

        let req_gen = self.check_seq.fetch_add(1, Ordering::SeqCst) + 1;
        let current_version = env!("CARGO_PKG_VERSION").to_string();
        let mode = detect_desktop_install_mode();
        validate_network_config_for_request(net_cfg)?;
        let release = fetch_latest_github_release(DESKTOP_REPO_OWNER, DESKTOP_REPO_NAME, net_cfg)?;
        let latest_version = release
            .tag_name
            .trim()
            .trim_start_matches(['v', 'V'])
            .to_string();
        let update_available = compare_semver_newer(&release.tag_name, &current_version)?;
        let up_to_date = !update_available;

        let (asset_name, asset_url, checksums_url) = if update_available {
            resolve_desktop_release_assets(&release, mode)
        } else {
            (None, None, None)
        };

        let can_self_update = update_available
            && matches!(
                mode,
                DesktopInstallMode::WindowsInstaller | DesktopInstallMode::WindowsPortable
            )
            && asset_name.is_some()
            && asset_url.is_some()
            && checksums_url.is_some();

        let checked_at_ms = chrono::Utc::now().timestamp_millis().max(0) as u64;
        let release_notes = summarize_release_notes(&release.body, 480);
        let message = if update_available {
            format!("发现桌面端新版本 v{latest_version}（当前 v{current_version}）")
        } else {
            format!("当前已是桌面端最新版本 v{current_version}")
        };

        let view = DesktopUpdateCheckView {
            check_id: req_gen,
            current_version,
            latest_version,
            release_tag: release.tag_name,
            up_to_date,
            update_available,
            install_mode: mode.as_str().to_string(),
            can_self_update,
            release_url: release.html_url,
            release_notes,
            checked_at_ms,
            message,
        };

        let mut cache_guard = self.cached.lock().unwrap();
        if self.check_seq.load(Ordering::SeqCst) == req_gen {
            *cache_guard = Some(CachedDesktopCheck {
                view: view.clone(),
                checked_at: Instant::now(),
                asset_name,
                asset_url,
                checksums_url,
            });
            Ok(view)
        } else if let Some(newer) = cache_guard.as_ref() {
            Ok(newer.view.clone())
        } else {
            Ok(view)
        }
    }

    /// 执行桌面端自更新：严格校验 check_id、target_tag、安装形态与 SHA-256，落盘暂存设置并停止受管网关后再切换新版本
    pub fn apply_desktop_update(
        &self,
        app: &AppHandle,
        expected_check_id: u64,
        target_tag: &str,
        net_cfg: &NetworkConfig,
        flush_and_stop: impl FnOnce() -> Result<(), String>,
    ) -> Result<DesktopUpdateApplyView, String> {
        if self
            .applying
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return Err("当前已有桌面端更新任务在进行，请稍候。".to_string());
        }
        let _ = app.emit("mgy-ops-changed", ());
        struct ResetApplying<'a> {
            flag: &'a AtomicBool,
            app: AppHandle,
            keep_locked: bool,
        }
        impl Drop for ResetApplying<'_> {
            fn drop(&mut self) {
                if !self.keep_locked {
                    self.flag.store(false, Ordering::SeqCst);
                    let _ = self.app.emit("mgy-ops-changed", ());
                }
            }
        }
        let mut reset = ResetApplying {
            flag: &self.applying,
            app: app.clone(),
            keep_locked: false,
        };
        let _ = &reset;

        let snapshot = self.cached.lock().unwrap().clone();
        let Some(cached) = snapshot else {
            return Ok(DesktopUpdateApplyView {
                started: false,
                install_mode: detect_desktop_install_mode().as_str().to_string(),
                target_version: String::new(),
                checksum_verified: false,
                error_code: Some("check_invalidated".to_string()),
                message: "更新检查记录已失效，请重新检查更新。".to_string(),
            });
        };

        let mode = detect_desktop_install_mode();
        let normalized_tag = target_tag.trim();
        if expected_check_id == 0
            || cached.view.check_id != expected_check_id
            || cached.view.release_tag != normalized_tag
            || cached.view.install_mode != mode.as_str()
            || !cached.view.update_available
        {
            return Ok(DesktopUpdateApplyView {
                started: false,
                install_mode: mode.as_str().to_string(),
                target_version: cached.view.latest_version,
                checksum_verified: false,
                error_code: Some("check_invalidated".to_string()),
                message: "界面展示的版本或安装形态信息已过期，请重新检查更新后再试。".to_string(),
            });
        }

        if !matches!(
            mode,
            DesktopInstallMode::WindowsInstaller | DesktopInstallMode::WindowsPortable
        ) {
            return Ok(DesktopUpdateApplyView {
                started: false,
                install_mode: mode.as_str().to_string(),
                target_version: cached.view.latest_version,
                checksum_verified: false,
                error_code: Some("manual_download_required".to_string()),
                message: "当前平台或构建形态不支持应用内自更新，请前往 GitHub Releases 手动下载安装。".to_string(),
            });
        }

        let (Some(asset_name), Some(asset_url), Some(checksums_url)) = (
            cached.asset_name.as_deref(),
            cached.asset_url.as_deref(),
            cached.checksums_url.as_deref(),
        ) else {
            return Ok(DesktopUpdateApplyView {
                started: false,
                install_mode: mode.as_str().to_string(),
                target_version: cached.view.latest_version,
                checksum_verified: false,
                error_code: Some("asset_missing".to_string()),
                message: "新版本 Release 缺少对应平台安装包或 SHA256SUMS.txt 校验文件，请前往 Releases 页面确认。".to_string(),
            });
        };

        validate_network_config_for_request(net_cfg)?;
        emit_download_progress(app, "desktop", "fetching_meta", 0, None);
        let checksums_text = http_get_text_checked(checksums_url, MAX_CHECKSUM_BYTES, net_cfg)?;
        let expected_sha256 = lookup_sha256_for_asset(&checksums_text, asset_name)?;

        #[cfg(windows)]
        let res = match mode {
            DesktopInstallMode::WindowsInstaller => apply_windows_installer_update(
                app,
                asset_url,
                asset_name,
                &expected_sha256,
                &cached.view.latest_version,
                net_cfg,
                flush_and_stop,
            ),
            DesktopInstallMode::WindowsPortable => apply_windows_portable_update(
                app,
                asset_url,
                &expected_sha256,
                &cached.view.latest_version,
                net_cfg,
                flush_and_stop,
            ),
            _ => unreachable!(),
        };

        #[cfg(not(windows))]
        let res = {
            let _ = (asset_url, expected_sha256, net_cfg, flush_and_stop);
            Ok(DesktopUpdateApplyView {
                started: false,
                install_mode: mode.as_str().to_string(),
                target_version: cached.view.latest_version,
                checksum_verified: false,
                error_code: Some("manual_download_required".to_string()),
                message: "当前平台请前往 GitHub Releases 页面下载新版本。".to_string(),
            })
        };

        if matches!(&res, Ok(v) if v.started) {
            reset.keep_locked = true;
        } else {
            // 推迟到 lib.rs 完成受管网关回滚与生命周期锁释放后再统一发布空闲态，防止重开窗口抢占恢复窗口
            reset.keep_locked = true;
        }
        res
    }

    /// 供 lib.rs 在桌面端自更新失败回滚（含受管网关恢复与锁释放）全部收尾后统一释放 applying 并广播空闲事件
    pub fn finish_apply_after_rollback(&self, app: &AppHandle) {
        self.applying.store(false, Ordering::SeqCst);
        let _ = app.emit("mgy-ops-changed", ());
    }
}

/// 从官方 GHSaiMo/antigravity-mobile 最新 Release 一键下载、校验 SHA-256 并事务化落盘官方 mgy 可执行文件
pub fn install_official_mgy(
    app: &AppHandle,
    mgr: &GatewayManager,
) -> Result<MgyInstallView, String> {
    if let Ok(env_bin) = std::env::var("MULTIGRAVITY_MGY_PATH") {
        if !env_bin.trim().is_empty() {
            return Err(format!(
                "当前已通过环境变量 MULTIGRAVITY_MGY_PATH 指定 mgy 路径（{}），请先取消该环境变量或直接更新对应文件。",
                env_bin.trim()
            ));
        }
    }

    mgr.with_mgy_install_guard(app, || {
        let asset_name = mgy_platform_archive_name()?;
        let target_path = mgy::managed_mgy_bin_path();
        if fs::symlink_metadata(&target_path).is_ok() {
            return Err(format!(
                "目标安装位置已存在文件（{}），为避免覆盖已有 mgy 程序，请清空「设置 → mgy 程序路径」直接复用它，或先移除原文件后再重试下载。",
                target_path.display()
            ));
        }
        let target_dir = target_path
            .parent()
            .ok_or_else(|| "无法确定官方 mgy 安装目录。".to_string())?;
        fs::create_dir_all(target_dir)
            .map_err(|e| crate::ui_error::file_error(
                    format_args!("无法创建 mgy 安装目录 {}", target_dir.display()),
                    &e,
                ))?;

        let net_cfg = mgr.network_config();
        validate_network_config_for_request(&net_cfg)?;
        // 下载前预检暂存的非路径偏好字段，避免耗尽下载后再在接管配置阶段失败回滚
        mgr.preflight_adopt_downloaded_mgy_path(&target_path)?;
        emit_download_progress(app, "mgy", "fetching_meta", 0, None);
        let release = fetch_latest_github_release(MGY_REPO_OWNER, MGY_REPO_NAME, &net_cfg)?;
        let archive_url = find_or_build_asset_url(&release, MGY_REPO_OWNER, MGY_REPO_NAME, asset_name)?;
        let checksums_url =
            find_or_build_asset_url(&release, MGY_REPO_OWNER, MGY_REPO_NAME, "checksums.txt")?;

        let checksums_text = http_get_text_checked(&checksums_url, MAX_CHECKSUM_BYTES, &net_cfg)?;
        let expected_sha256 = lookup_sha256_for_asset(&checksums_text, asset_name)?;

        let (archive_file, archive_tmp) =
            create_exclusive_temp_file(target_dir, ".mgy-archive", "tmp")?;
        let _archive_cleanup = OwnedTempFileGuard::arm(archive_tmp.clone());
        download_and_verify_sha256_into_file(
            &archive_url,
            &expected_sha256,
            archive_file,
            &archive_tmp,
            MAX_ARCHIVE_BYTES,
            &net_cfg,
            Some(mgr.shutting_down_flag()),
            Some((app, "mgy")),
        )?;

        emit_download_progress(app, "mgy", "extracting", 0, None);

        let expected_bin = if cfg!(windows) { "mgy.exe" } else { "mgy" };
        let (staged_file, staged_bin) = create_exclusive_temp_file(target_dir, ".mgy-bin", "tmp")?;
        let _staged_cleanup = OwnedTempFileGuard::arm(staged_bin.clone());

        if asset_name.ends_with(".zip") {
            extract_single_binary_from_zip(&archive_tmp, expected_bin, staged_file, &staged_bin)?;
        } else if asset_name.ends_with(".tar.gz") {
            extract_single_binary_from_targz(&archive_tmp, expected_bin, staged_file, &staged_bin)?;
        } else {
            return Err(format!("不支持的归档格式: {asset_name}"));
        }

        verify_executable_magic(&staged_bin)?;
        set_executable_permissions(&staged_bin)?;

        // 先对暂存二进制做一次真实执行探针，确认可执行且版本有效后再进入事务替换
        let verified_version = mgr.verify_downloaded_mgy(&staged_bin)?;
        if mgr.is_shutting_down() {
            return Err("应用正在退出，已取消安装官方 mgy。".to_string());
        }

        let tx = ExclusiveBinaryPublish::publish_no_replace(&staged_bin, &target_path)?;
        let adopted = match mgr.adopt_downloaded_mgy_path(app, &target_path) {
            Ok(adopted) => {
                tx.commit();
                adopted
            }
            Err(adopt_err) => {
                return match tx.rollback() {
                    Ok(()) => Err(format!(
                        "已下载的 mgy 写入偏好配置失败，已自动清理目标文件：{adopt_err}"
                    )),
                    Err(rb_err) => Err(format!(
                        "写入偏好配置失败（{adopt_err}），且清理目标文件失败：{rb_err}"
                    )),
                };
            }
        };

        Ok(MgyInstallView {
            installed_version: verified_version.clone(),
            target_path: target_path.to_string_lossy().to_string(),
            release_tag: release.tag_name,
            checksum_verified: true,
            adopted_prefs: adopted.prefs,
            adopted_window_session: adopted.window_session,
            adopted_prefs_write_gen: adopted.write_gen,
            adopted_prefs_stage_gen: adopted.stage_gen,
            message: format!(
                "已下载并校验官方 mgy v{}，安装至 {}",
                verified_version,
                target_path.display()
            ),
        })
    })
}

/// 更新器自建产物的待清理清单条目：仅追踪本更新器亲手创建的便携旧备份、安装器目录与中断的临时下载文件，绝不误删用户文件
#[derive(Debug, Clone, Serialize, Deserialize)]
struct PendingCleanupItem {
    owner_pid: u32,
    kind: String, // "portable_backup" | "installer_dir" | "mgy_temp"
    path: String,
}

static CLEANUP_MANIFEST_LOCK: Mutex<()> = Mutex::new(());

fn cleanup_manifest_path() -> PathBuf {
    std::env::temp_dir().join("multigravity-desktop-updater-cleanup.json")
}

fn record_updater_cleanup_artifact(kind: &str, path: &Path) {
    let _lock = CLEANUP_MANIFEST_LOCK.lock().unwrap();
    let manifest_path = cleanup_manifest_path();
    let mut items: Vec<PendingCleanupItem> = fs::read_to_string(&manifest_path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    let path_str = path.to_string_lossy().to_string();
    if !items.iter().any(|i| i.path == path_str && i.kind == kind) {
        items.push(PendingCleanupItem {
            owner_pid: std::process::id(),
            kind: kind.to_string(),
            path: path_str,
        });
    }
    if let Ok(body) = serde_json::to_string_pretty(&items) {
        let _ = crate::env_config::atomic_write_file(&manifest_path, body.as_bytes());
    }
}

fn remove_updater_cleanup_record(kind: &str, path: &Path) {
    let _lock = CLEANUP_MANIFEST_LOCK.lock().unwrap();
    let manifest_path = cleanup_manifest_path();
    let Ok(raw) = fs::read_to_string(&manifest_path) else {
        return;
    };
    let Ok(mut items) = serde_json::from_str::<Vec<PendingCleanupItem>>(&raw) else {
        return;
    };
    let path_str = path.to_string_lossy().to_string();
    let before = items.len();
    items.retain(|i| !(i.path == path_str && i.kind == kind));
    if items.len() == before {
        return;
    }
    if items.is_empty() {
        let _ = fs::remove_file(&manifest_path);
    } else if let Ok(body) = serde_json::to_string_pretty(&items) {
        let _ = crate::env_config::atomic_write_file(&manifest_path, body.as_bytes());
    }
}

enum CleanupClassification {
    /// 合法且归属当前实例，可安全回收
    ReclaimHere,
    /// 合法但归属另一安装目录（例如另一套便携版），写回清单时必须原样保留
    KeepForOtherInstall,
    /// 格式非法，安全丢弃记录
    Invalid,
}

fn classify_cleanup_item(item: &PendingCleanupItem) -> CleanupClassification {
    let p = Path::new(&item.path);
    let Some(fname) = p.file_name().and_then(|s| s.to_str()) else {
        return CleanupClassification::Invalid;
    };
    match item.kind.as_str() {
        "portable_backup" => {
            if !(fname.starts_with(".multigravity-desktop-prev-") && fname.ends_with(".old")) {
                return CleanupClassification::Invalid;
            }
            let Ok(exe) = std::env::current_exe() else {
                return CleanupClassification::KeepForOtherInstall;
            };
            if p.parent() == exe.parent() {
                CleanupClassification::ReclaimHere
            } else {
                CleanupClassification::KeepForOtherInstall
            }
        }
        "installer_dir" => {
            let tmp_dir = std::env::temp_dir();
            if p.parent() == Some(tmp_dir.as_path())
                && fname.starts_with("multigravity-desktop-update-")
            {
                CleanupClassification::ReclaimHere
            } else {
                CleanupClassification::Invalid
            }
        }
        "mgy_temp" => {
            let valid_name = (fname.starts_with(".mgy-archive-")
                || fname.starts_with(".mgy-bin-")
                || fname.starts_with(".desktop-portable-"))
                && (fname.ends_with(".tmp") || fname.ends_with(".zip") || fname.ends_with(".new"));
            if valid_name {
                CleanupClassification::ReclaimHere
            } else {
                CleanupClassification::Invalid
            }
        }
        _ => CleanupClassification::Invalid,
    }
}

fn is_process_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    if pid == std::process::id() {
        return true;
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::{
            CloseHandle, GetLastError, ERROR_ACCESS_DENIED, STILL_ACTIVE,
        };
        use windows_sys::Win32::System::Threading::{
            GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
        };
        unsafe {
            let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if handle.is_null() {
                return GetLastError() == ERROR_ACCESS_DENIED;
            }
            let mut code: u32 = 0;
            let ok = GetExitCodeProcess(handle, &mut code);
            CloseHandle(handle);
            ok != 0 && code == STILL_ACTIVE as u32
        }
    }
    #[cfg(unix)]
    {
        if pid > i32::MAX as u32 {
            return false;
        }
        let rc = unsafe { libc::kill(pid as i32, 0) };
        if rc == 0 {
            return true;
        }
        matches!(io::Error::last_os_error().raw_os_error(), Some(libc::EPERM))
    }
}

pub fn reclaim_recorded_updater_artifacts() {
    let _lock = CLEANUP_MANIFEST_LOCK.lock().unwrap();
    let manifest_path = cleanup_manifest_path();
    let Ok(raw) = fs::read_to_string(&manifest_path) else {
        return;
    };
    let Ok(items) = serde_json::from_str::<Vec<PendingCleanupItem>>(&raw) else {
        return;
    };
    let my_pid = std::process::id();
    let mut remaining: Vec<PendingCleanupItem> = Vec::new();

    for item in items {
        if item.owner_pid == my_pid || is_process_alive(item.owner_pid) {
            remaining.push(item);
            continue;
        }
        match classify_cleanup_item(&item) {
            CleanupClassification::Invalid => continue,
            CleanupClassification::KeepForOtherInstall => {
                // 其他安装目录的合法备份记录无条件保留（即便对应移动盘当前未挂载）
                remaining.push(item);
                continue;
            }
            CleanupClassification::ReclaimHere => {}
        }
        let path = Path::new(&item.path);
        // 不预先调用 Path::exists()，避免临时元数据权限错误被当成不存在而过早丢弃清理记录；仅在明确删除成功或 NotFound 时退役
        let removed = match item.kind.as_str() {
            "portable_backup" | "mgy_temp" => {
                let mut ok = false;
                for _ in 0..5 {
                    match fs::remove_file(path) {
                        Ok(()) => {
                            ok = true;
                            break;
                        }
                        Err(e) if e.kind() == io::ErrorKind::NotFound => {
                            ok = true;
                            break;
                        }
                        Err(_) => std::thread::sleep(Duration::from_millis(120)),
                    }
                }
                ok
            }
            "installer_dir" => match fs::remove_dir_all(path) {
                Ok(()) => true,
                Err(e) if e.kind() == io::ErrorKind::NotFound => true,
                Err(_) => false,
            },
            _ => true,
        };
        if !removed {
            remaining.push(item);
        }
    }

    if remaining.is_empty() {
        let _ = fs::remove_file(&manifest_path);
    } else if let Ok(body) = serde_json::to_string_pretty(&remaining) {
        let _ = crate::env_config::atomic_write_file(&manifest_path, body.as_bytes());
    }
}

/// Windows 便携版自更新启动同步：在新进程注册单实例插件前，仅负责确认旧进程彻底退出（清理工作延后至赢得单实例锁后执行）
#[cfg(windows)]
pub fn wait_for_old_pid_before_single_instance() -> bool {
    use windows_sys::Win32::Foundation::{
        CloseHandle, GetLastError, ERROR_INVALID_PARAMETER, WAIT_OBJECT_0, WAIT_TIMEOUT,
    };
    use windows_sys::Win32::System::Threading::{
        OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE,
    };

    let mut args = std::env::args().skip(1);
    let mut wait_pid: Option<u32> = None;
    while let Some(arg) = args.next() {
        if arg == "--wait-pid" {
            if let Some(raw) = args.next() {
                if let Ok(pid) = raw.parse::<u32>() {
                    if pid > 0 && pid != std::process::id() {
                        wait_pid = Some(pid);
                    }
                }
            }
            break;
        }
    }

    if let Some(pid) = wait_pid {
        let mut exited = false;
        unsafe {
            let handle = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
            if handle.is_null() {
                if GetLastError() == ERROR_INVALID_PARAMETER {
                    exited = true;
                }
            } else {
                for _ in 0..3 {
                    let wait_res = WaitForSingleObject(handle, 15_000);
                    if wait_res == WAIT_OBJECT_0 {
                        exited = true;
                        break;
                    }
                    if wait_res != WAIT_TIMEOUT {
                        break;
                    }
                }
                CloseHandle(handle);
            }
        }
        if !exited {
            let log_path = std::env::temp_dir().join("multigravity-desktop-update-wait.log");
            let _ = fs::write(
                log_path,
                format!("timed out or failed waiting for previous process pid={pid} to exit before single-instance init"),
            );
            return false;
        }
    }
    true
}

#[cfg(windows)]
fn apply_windows_installer_update(
    app: &AppHandle,
    asset_url: &str,
    asset_name: &str,
    expected_sha256: &str,
    target_version: &str,
    net_cfg: &NetworkConfig,
    flush_and_stop: impl FnOnce() -> Result<(), String>,
) -> Result<DesktopUpdateApplyView, String> {
    let work_dir = create_exclusive_temp_dir(&std::env::temp_dir(), "multigravity-desktop-update")?;
    // 目录一经独占创建立即登记到清理清单，确保下载中途强退也能在下次启动时自动回收
    record_updater_cleanup_artifact("installer_dir", &work_dir);

    let cleanup_work_dir = |dir: &Path| {
        let removed = match fs::remove_dir_all(dir) {
            Ok(()) => true,
            Err(e) if e.kind() == io::ErrorKind::NotFound => true,
            Err(_) => false,
        };
        if removed {
            remove_updater_cleanup_record("installer_dir", dir);
        }
    };

    let safe_name = Path::new(asset_name)
        .file_name()
        .and_then(|s| s.to_str())
        .filter(|s| s.ends_with(".exe") && !s.contains(".."))
        .unwrap_or("multigravity-desktop-setup.exe");
    let installer_path = work_dir.join(safe_name);
    let installer_file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&installer_path)
        .map_err(|e| {
            cleanup_work_dir(&work_dir);
            crate::ui_error::file_error(
                    format_args!("无法创建安装程序文件 {}", installer_path.display()),
                    &e,
                )
        })?;

    if let Err(err) = download_and_verify_sha256_into_file(
        asset_url,
        expected_sha256,
        installer_file,
        &installer_path,
        MAX_ARCHIVE_BYTES,
        net_cfg,
        None,
        Some((app, "desktop")),
    ) {
        cleanup_work_dir(&work_dir);
        return Err(err);
    }
    if let Err(err) = verify_executable_magic(&installer_path) {
        cleanup_work_dir(&work_dir);
        return Err(err);
    }

    if let Err(err) = flush_and_stop() {
        cleanup_work_dir(&work_dir);
        return Err(err);
    }

    std::process::Command::new(&installer_path)
        .spawn()
        .map_err(|e| {
            cleanup_work_dir(&work_dir);
            crate::ui_error::file_error(format_args!("无法启动新版安装程序 {}", installer_path.display()), &e)
        })?;

    Ok(DesktopUpdateApplyView {
        started: true,
        install_mode: DesktopInstallMode::WindowsInstaller.as_str().to_string(),
        target_version: target_version.to_string(),
        checksum_verified: true,
        error_code: None,
        message: format!("已校验并启动 v{target_version} 安装程序，当前窗口即将退出以完成覆盖安装。"),
    })
}

#[cfg(windows)]
fn apply_windows_portable_update(
    app: &AppHandle,
    asset_url: &str,
    expected_sha256: &str,
    target_version: &str,
    net_cfg: &NetworkConfig,
    flush_and_stop: impl FnOnce() -> Result<(), String>,
) -> Result<DesktopUpdateApplyView, String> {
    let current_exe =
        std::env::current_exe().map_err(|e| format!("无法获取当前程序路径: {e}"))?;
    let exe_dir = current_exe
        .parent()
        .ok_or_else(|| "无法定位当前程序所在目录。".to_string())?;
    if !mgy::dir_is_writable(exe_dir) {
        return Err(format!(
            "当前程序目录不可写（{}），无法执行便携版原地更新。",
            exe_dir.display()
        ));
    }
    let old_exe = allocate_nonexistent_path(exe_dir, ".multigravity-desktop-prev", "old")?;

    let (zip_file, zip_tmp) = create_exclusive_temp_file(exe_dir, ".desktop-portable", "zip")?;
    let _zip_cleanup = OwnedTempFileGuard::arm(zip_tmp.clone());
    download_and_verify_sha256_into_file(
        asset_url,
        expected_sha256,
        zip_file,
        &zip_tmp,
        MAX_ARCHIVE_BYTES,
        net_cfg,
        None,
        Some((app, "desktop")),
    )?;

    emit_download_progress(app, "desktop", "extracting", 0, None);

    let (staged_file, staged_exe) =
        create_exclusive_temp_file(exe_dir, ".desktop-portable", "new")?;
    let _staged_cleanup = OwnedTempFileGuard::arm(staged_exe.clone());
    extract_single_binary_from_zip(&zip_tmp, "multigravity-desktop.exe", staged_file, &staged_exe)?;
    verify_executable_magic(&staged_exe)?;

    // 所有下载、校验与解压全部成功后再落盘设置并停机，降低中途失败的影响面
    flush_and_stop()?;

    fs::rename(&current_exe, &old_exe)
        .map_err(|e| crate::ui_error::file_error("备份旧版便携程序失败", &e))?;
    if let Err(err) = fs::rename(&staged_exe, &current_exe) {
        return match fs::rename(&old_exe, &current_exe) {
            Ok(()) => Err(format!("替换新版便携程序失败（已自动回滚旧版）: {err}")),
            Err(rb_err) => Err(format!(
                "替换新版便携程序失败（{err}），且自动回滚旧版失败（{rb_err}）。原程序备份保留在 {}，请手动改回 {}。",
                old_exe.display(),
                current_exe.display()
            )),
        };
    }

    if let Err(err) = std::process::Command::new(&current_exe)
        .arg("--wait-pid")
        .arg(std::process::id().to_string())
        .spawn()
    {
        let move_new_res = fs::rename(&current_exe, &staged_exe);
        let restore_old_res = if move_new_res.is_ok() {
            fs::rename(&old_exe, &current_exe)
        } else {
            Err(io::Error::new(
                io::ErrorKind::Other,
                "无法移开已替换的新版文件以恢复旧版",
            ))
        };
        return match (move_new_res, restore_old_res) {
            (Ok(()), Ok(())) => Err(format!("启动新版便携程序失败（已自动回滚旧版）: {err}")),
            (mv_res, rb_res) => Err(format!(
                "启动新版便携程序失败（{err}），且自动回滚未完全成功（移开新版：{:?}；恢复旧版：{:?}）。原程序备份位于 {}，目标路径为 {}。",
                mv_res.err().map(|e| e.to_string()),
                rb_res.err().map(|e| e.to_string()),
                old_exe.display(),
                current_exe.display()
            )),
        };
    }

    record_updater_cleanup_artifact("portable_backup", &old_exe);

    Ok(DesktopUpdateApplyView {
        started: true,
        install_mode: DesktopInstallMode::WindowsPortable.as_str().to_string(),
        target_version: target_version.to_string(),
        checksum_verified: true,
        error_code: None,
        message: format!("已校验并替换至 v{target_version}，正在自动重启新版便携程序。"),
    })
}

pub fn detect_desktop_install_mode() -> DesktopInstallMode {
    if cfg!(debug_assertions) {
        return DesktopInstallMode::Dev;
    }
    #[cfg(windows)]
    {
        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent() {
                if mgy::is_cargo_target_dir(dir) {
                    return DesktopInstallMode::Dev;
                }
                if dir.join("uninstall.exe").is_file() {
                    return DesktopInstallMode::WindowsInstaller;
                }
                return DesktopInstallMode::WindowsPortable;
            }
        }
        DesktopInstallMode::WindowsPortable
    }
    #[cfg(target_os = "macos")]
    {
        DesktopInstallMode::MacosBundle
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        DesktopInstallMode::LinuxSource
    }
}

fn resolve_desktop_release_assets(
    release: &GithubReleaseInfo,
    mode: DesktopInstallMode,
) -> (Option<String>, Option<String>, Option<String>) {
    let expected_asset = match mode {
        DesktopInstallMode::WindowsInstaller => Some(format!(
            "multigravity-desktop-{}-windows-x64-setup.exe",
            release.tag_name
        )),
        DesktopInstallMode::WindowsPortable => Some(format!(
            "multigravity-desktop-{}-windows-x64-portable.zip",
            release.tag_name
        )),
        DesktopInstallMode::MacosBundle => Some(format!(
            "multigravity-desktop-{}-macos-arm64.dmg",
            release.tag_name
        )),
        DesktopInstallMode::LinuxSource | DesktopInstallMode::Dev => None,
    };

    let Some(asset_name) = expected_asset else {
        return (None, None, None);
    };

    let asset_url =
        find_or_build_asset_url(release, DESKTOP_REPO_OWNER, DESKTOP_REPO_NAME, &asset_name).ok();
    let checksums_url =
        find_or_build_asset_url(release, DESKTOP_REPO_OWNER, DESKTOP_REPO_NAME, "SHA256SUMS.txt")
            .ok();

    (Some(asset_name), asset_url, checksums_url)
}

fn find_or_build_asset_url(
    release: &GithubReleaseInfo,
    owner: &str,
    repo: &str,
    asset_name: &str,
) -> Result<String, String> {
    if !release.assets.is_empty() {
        if let Some(found) = release.assets.iter().find(|a| a.name == asset_name) {
            validate_allowed_download_url(&found.download_url)?;
            return Ok(found.download_url.clone());
        }
        return Err(format!(
            "Release {} 中未找到预期文件 {}",
            release.tag_name, asset_name
        ));
    }
    // 限流回退模式仅拿到了 redirect 后的稳定 tag，按官方 Releases 标准路径拼接下载 URL
    if parse_stable_semver(&release.tag_name).is_none() {
        return Err(format!("无效的 Release 标签格式: {}", release.tag_name));
    }
    let url = format!(
        "https://github.com/{owner}/{repo}/releases/download/{}/{}",
        release.tag_name, asset_name
    );
    validate_allowed_download_url(&url)?;
    Ok(url)
}

fn mgy_platform_archive_name() -> Result<&'static str, String> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("windows", "x86_64") => Ok("multigravity-windows-amd64.zip"),
        ("macos", "aarch64") => Ok("multigravity-darwin-arm64.tar.gz"),
        ("macos", "x86_64") => Ok("multigravity-darwin-amd64.tar.gz"),
        ("linux", "x86_64") => Ok("multigravity-linux-amd64.tar.gz"),
        ("linux", "aarch64") => Ok("multigravity-linux-arm64.tar.gz"),
        (os, arch) => Err(format!(
            "当前平台（{os}/{arch}）暂无预编译官方 mgy 归档，请前往官方 Releases 手动安装。"
        )),
    }
}

fn is_loopback_host(host: &str) -> bool {
    let clean = host.trim().trim_start_matches('[').trim_end_matches(']');
    clean.eq_ignore_ascii_case("localhost") || clean == "127.0.0.1" || clean == "::1"
}

fn parse_authority_host_port(
    authority: &str,
    default_port: u16,
    require_explicit_port: bool,
) -> Result<(String, u16), String> {
    if authority.is_empty() || authority.contains('@') {
        return Err("主机地址格式无效。".to_string());
    }
    if let Some(rest) = authority.strip_prefix('[') {
        let Some(end_bracket) = rest.find(']') else {
            return Err("IPv6 地址缺少闭合方括号。".to_string());
        };
        let ipv6 = &rest[..end_bracket];
        if ipv6.is_empty()
            || !ipv6
                .bytes()
                .all(|b| b.is_ascii_hexdigit() || b == b':' || b == b'.')
            || !ipv6.contains(':')
        {
            return Err("IPv6 地址格式无效。".to_string());
        }
        let after = &rest[end_bracket + 1..];
        let port = if after.is_empty() {
            if require_explicit_port {
                return Err("请填写端口号（例如 http://[::1]:7890）。".to_string());
            }
            default_port
        } else if let Some(port_str) = after.strip_prefix(':') {
            let p = port_str
                .parse::<u16>()
                .ok()
                .filter(|&n| n >= 1)
                .ok_or_else(|| "端口号必须为 1–65535 之间的整数。".to_string())?;
            p
        } else {
            return Err("主机与端口格式无效。".to_string());
        };
        return Ok((format!("[{}]", ipv6.to_ascii_lowercase()), port));
    }

    if authority.contains('[') || authority.contains(']') {
        return Err("主机地址包含非法方括号。".to_string());
    }
    let (host, port) = match authority.split_once(':') {
        Some((h, port_str)) => {
            if port_str.contains(':') {
                return Err("IPv6 地址请使用方括号包裹，例如 [::1]:7890。".to_string());
            }
            let p = port_str
                .parse::<u16>()
                .ok()
                .filter(|&n| n >= 1)
                .ok_or_else(|| "端口号必须为 1–65535 之间的整数。".to_string())?;
            (h, p)
        }
        None => {
            if require_explicit_port {
                return Err("请填写端口号（例如 http://127.0.0.1:7890）。".to_string());
            }
            (authority, default_port)
        }
    };

    if host.is_empty()
        || host.starts_with('.')
        || host.ends_with('.')
        || host.contains("..")
        || !host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.')
    {
        return Err("主机名格式无效。".to_string());
    }
    Ok((host.to_ascii_lowercase(), port))
}

fn parse_http_url_origin(raw_url: &str) -> Result<(String, String, u16, String), String> {
    if raw_url.is_empty()
        || raw_url.bytes().any(|b| b.is_ascii_control() || b == b' ')
        || raw_url.contains('\\')
    {
        return Err("地址包含非法字符。".to_string());
    }
    let Some((scheme_raw, rest)) = raw_url.split_once("://") else {
        return Err("地址缺少协议头（需要 https:// 或 http://）。".to_string());
    };
    let scheme = scheme_raw.to_ascii_lowercase();
    let default_port = match scheme.as_str() {
        "https" => 443,
        "http" => 80,
        _ => return Err("仅支持 HTTP / HTTPS 协议地址。".to_string()),
    };
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    let (host_lower, port) = parse_authority_host_port(authority, default_port, false)?;
    let origin = if port == default_port {
        format!("{scheme}://{host_lower}")
    } else {
        format!("{scheme}://{host_lower}:{port}")
    };
    Ok((scheme, host_lower, port, origin))
}

fn extract_url_host_port(raw_url: &str) -> Option<(String, u16)> {
    let (_, host_lower, port, _) = parse_http_url_origin(raw_url).ok()?;
    let host = host_lower
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_string();
    Some((host, port))
}

/// 校验并规范化自定义代理地址：仅支持 HTTP 代理（支持 IPv4 / 主机名 + 端口，自动通过 CONNECT 隧道转发 HTTPS）
pub(crate) fn validate_custom_proxy_url(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("自定义代理地址不能为空。".to_string());
    }
    if trimmed.bytes().any(|b| b.is_ascii_control() || b == b' ')
        || trimmed.contains('\\')
        || trimmed.contains('?')
        || trimmed.contains('#')
    {
        return Err("自定义代理地址包含非法字符。".to_string());
    }

    let (scheme, rest) = if let Some((s, r)) = trimmed.split_once("://") {
        let lower = s.to_ascii_lowercase();
        if lower.starts_with("socks") {
            return Err(
                "自定义代理当前仅支持 HTTP 代理（如 http://127.0.0.1:7890），暂不支持 SOCKS 协议。"
                    .to_string(),
            );
        }
        if lower == "https" {
            return Err(
                "代理服务器地址请使用 http:// 协议（HTTP 代理可自动通过 CONNECT 隧道转发 HTTPS 流量，例如 http://127.0.0.1:7890）。"
                    .to_string(),
            );
        }
        if lower != "http" {
            return Err("自定义代理仅支持 http:// 协议。".to_string());
        }
        (lower, r)
    } else {
        ("http".to_string(), trimmed)
    };

    let (authority_full, path_part) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, ""),
    };
    if !path_part.is_empty() && path_part != "/" {
        return Err("自定义代理地址不应包含路径，请填写如 http://127.0.0.1:7890。".to_string());
    }

    let (userinfo_prefix, hostport) = match authority_full.rsplit_once('@') {
        Some((user_info, hp)) => {
            if user_info.is_empty() {
                return Err("代理认证信息格式无效。".to_string());
            }
            if user_info.contains('%') {
                return Err(
                    "代理认证用户名/密码暂不支持百分号（%）转义字符，请使用常规字符以避免解析差异。"
                        .to_string(),
                );
            }
            (Some(user_info), hp)
        }
        None => (None, authority_full),
    };

    if hostport.starts_with('[') {
        return Err(
            "内置 HTTP 客户端暂不支持 IPv6 字面量代理地址，请改用 IPv4（如 http://127.0.0.1:7890）或主机名（如 http://localhost:7890）。"
                .to_string(),
        );
    }

    let default_port = 80;
    let (host_lower, port) = parse_authority_host_port(hostport, default_port, true)?;
    let normalized = match userinfo_prefix {
        Some(u) => format!("{scheme}://{u}@{host_lower}:{port}"),
        None => format!("{scheme}://{host_lower}:{port}"),
    };

    ureq::Proxy::new(&normalized)
        .map_err(|_| "自定义代理地址格式无效，请填写如 http://127.0.0.1:7890。".to_string())?;
    Ok(normalized)
}

/// 在执行任何联网请求或网关停机前提前校验网络配置，避免在配置未完成时触发无意义停机或下载
pub(crate) fn validate_network_config_for_request(net_cfg: &NetworkConfig) -> Result<(), String> {
    let mode = net_cfg.proxy_mode.trim().to_ascii_lowercase();
    match mode.as_str() {
        "" | "system" | "direct" => {}
        "custom" => {
            let raw = net_cfg
                .custom_proxy_url
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    "[desktop:invalid_proxy] 已选择自定义代理，请先在「设置 → 网络代理」填写有效的代理地址（例如 http://127.0.0.1:7890）。"
                        .to_string()
                })?;
            validate_custom_proxy_url(raw).map_err(|err| format!("[desktop:invalid_proxy] {err}"))?;
        }
        other => return Err(format!("不支持的代理模式：{other}")),
    }
    let _ = parse_mirror_origin(net_cfg)?;
    Ok(())
}

/// 校验并解析 GitHub 镜像加速源前缀：默认要求 HTTPS，本地测试允许 http://127.0.0.1 / localhost / [::1]，统一补齐末尾 `/`
fn parse_github_mirror_url(raw: &str) -> Result<ParsedMirrorOrigin, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("GitHub 镜像地址不能为空。".to_string());
    }
    if trimmed.bytes().any(|b| b.is_ascii_control() || b == b' ')
        || trimmed.contains('\\')
        || trimmed.contains('?')
        || trimmed.contains('#')
    {
        return Err("GitHub 镜像地址包含非法字符，请仅填写镜像前缀地址。".to_string());
    }
    let (scheme, host_lower, port, origin) = parse_http_url_origin(trimmed)?;
    if scheme == "http" && !is_loopback_host(&host_lower) {
        return Err(
            "GitHub 镜像加速源仅支持 HTTPS 地址（本机调试可使用 http://127.0.0.1 或 http://localhost）。"
                .to_string(),
        );
    }
    let bare_host = host_lower.trim_start_matches('[').trim_end_matches(']');
    if ALLOWED_GITHUB_HOSTS.iter().any(|h| *h == bare_host) {
        return Err("无需将 GitHub 官方域名设为镜像，留空即可直接访问。".to_string());
    }

    let (_, after_scheme) = trimmed
        .split_once("://")
        .ok_or_else(|| "GitHub 镜像地址格式无效。".to_string())?;
    let path_raw = match after_scheme.find('/') {
        Some(idx) => &after_scheme[idx..],
        None => "",
    };
    for seg in path_raw.split('/') {
        if seg == ".." {
            return Err("GitHub 镜像路径不允许包含 `..`。".to_string());
        }
    }
    let clean_path = path_raw.trim_end_matches('/');
    let prefix_url = if clean_path.is_empty() {
        format!("{origin}/")
    } else {
        format!("{origin}{clean_path}/")
    };

    Ok(ParsedMirrorOrigin {
        scheme,
        host_lower,
        port,
        origin,
        prefix_url,
    })
}

pub(crate) fn validate_github_mirror_url(raw: &str) -> Result<String, String> {
    Ok(parse_github_mirror_url(raw)?.prefix_url)
}

fn parse_mirror_origin(net_cfg: &NetworkConfig) -> Result<Option<ParsedMirrorOrigin>, String> {
    match net_cfg.github_mirror_url.as_deref().map(str::trim) {
        Some(raw) if !raw.is_empty() => Ok(Some(parse_github_mirror_url(raw)?)),
        _ => Ok(None),
    }
}

fn apply_github_mirror(
    original_github_url: &str,
    mirror: Option<&ParsedMirrorOrigin>,
) -> Result<String, String> {
    validate_allowed_download_url(original_github_url)?;
    match mirror {
        Some(m) => Ok(format!("{}{}", m.prefix_url, original_github_url)),
        None => Ok(original_github_url.to_string()),
    }
}

fn match_wildcard_rule(text: &str, pattern: &str) -> bool {
    let t = text.as_bytes();
    let p = pattern.as_bytes();
    let (mut ti, mut pi) = (0usize, 0usize);
    let (mut star_pi, mut star_ti) = (None, 0usize);
    while ti < t.len() {
        if pi < p.len() && (p[pi] == b'?' || p[pi] == t[ti]) {
            ti += 1;
            pi += 1;
        } else if pi < p.len() && p[pi] == b'*' {
            star_pi = Some(pi);
            pi += 1;
            star_ti = ti;
        } else if let Some(sp) = star_pi {
            pi = sp + 1;
            star_ti += 1;
            ti = star_ti;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == b'*' {
        pi += 1;
    }
    pi == p.len()
}

fn match_cidr_rule(host: &str, rule: &str) -> bool {
    let Some((net_str, prefix_str)) = rule.split_once('/') else {
        return false;
    };
    let Ok(host_ip) = host.parse::<std::net::IpAddr>() else {
        return false;
    };
    let Ok(net_ip) = net_str.trim().parse::<std::net::IpAddr>() else {
        return false;
    };
    let Ok(prefix) = prefix_str.trim().parse::<u32>() else {
        return false;
    };
    match (host_ip, net_ip) {
        (std::net::IpAddr::V4(h), std::net::IpAddr::V4(n)) if prefix <= 32 => {
            if prefix == 0 {
                true
            } else {
                let mask = !0u32 << (32 - prefix);
                (u32::from(h) & mask) == (u32::from(n) & mask)
            }
        }
        (std::net::IpAddr::V6(h), std::net::IpAddr::V6(n)) if prefix <= 128 => {
            if prefix == 0 {
                true
            } else {
                let mask = !0u128 << (128 - prefix);
                (u128::from(h) & mask) == (u128::from(n) & mask)
            }
        }
        _ => false,
    }
}

/// 匹配代理例外规则（兼容 NO_PROXY 与 Windows ProxyOverride：支持 `*`、`<local>`、通配前缀如 `10.*`/`192.168.*`、
/// 域名与子域名、带端口规则以及 IPv4/IPv6 CIDR 网段）
pub(crate) fn should_bypass_proxy(host: &str, port: u16, bypass_list: &str) -> bool {
    let h = host
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_ascii_lowercase();
    if h.is_empty() {
        return false;
    }
    let host_is_ip = h.parse::<std::net::IpAddr>().is_ok();

    for raw_rule in bypass_list.split([',', ';']) {
        let rule = raw_rule.trim().to_ascii_lowercase();
        if rule.is_empty() {
            continue;
        }
        if rule == "*" {
            return true;
        }
        if rule == "<local>" {
            if (!h.contains('.') && !h.contains(':')) || is_loopback_host(&h) {
                return true;
            }
            continue;
        }
        if rule.contains('/') {
            if match_cidr_rule(&h, &rule) {
                return true;
            }
            continue;
        }

        // 支持带端口的规则（如 `mirror.local:8080`、`[::1]:8080`、`*.corp.local:8443`）
        let (rule_host, rule_port): (&str, Option<u16>) = if let Some(rest) = rule.strip_prefix('[')
        {
            if let Some(end) = rest.find(']') {
                let ip = &rest[..end];
                let after = &rest[end + 1..];
                let rp = after.strip_prefix(':').and_then(|p| p.parse::<u16>().ok());
                (ip, rp)
            } else {
                (rule.as_str(), None)
            }
        } else if let Some((rh, rp_str)) = rule.rsplit_once(':') {
            if !rh.contains(':') {
                if let Ok(rp) = rp_str.parse::<u16>() {
                    (rh, Some(rp))
                } else {
                    (rule.as_str(), None)
                }
            } else {
                (rule.as_str(), None)
            }
        } else {
            (rule.as_str(), None)
        };

        if let Some(rp) = rule_port {
            if rp != port {
                continue;
            }
        }

        if rule_host.contains('*') || rule_host.contains('?') {
            if let Some(suffix) = rule_host.strip_prefix("*.") {
                if !suffix.contains('*') && !suffix.contains('?') {
                    if h == suffix || h.ends_with(&format!(".{suffix}")) {
                        return true;
                    }
                    continue;
                }
            }
            if match_wildcard_rule(&h, rule_host) {
                return true;
            }
            continue;
        }

        if let Some(suffix) = rule_host.strip_prefix('.') {
            if h == suffix || h.ends_with(&format!(".{suffix}")) {
                return true;
            }
            continue;
        }

        if h == rule_host {
            return true;
        }
        // 标准 NO_PROXY 语义：非 IP 域名规则覆盖其子域名（如 `example.com` 覆盖 `sub.example.com`）
        if !host_is_ip && rule_host.parse::<std::net::IpAddr>().is_err() && h.ends_with(&format!(".{rule_host}")) {
            return true;
        }
    }
    false
}

pub(crate) fn normalize_proxy_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    validate_custom_proxy_url(trimmed).ok()
}

/// 解析 Windows 注册表 `ProxyServer` 字符串：同时支持 `127.0.0.1:10808` 混合端口与 `http=...;https=...` 分协议格式
#[cfg(any(windows, test))]
pub(crate) fn parse_windows_proxy_server(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if !trimmed.contains('=') {
        return normalize_proxy_url(trimmed);
    }
    let mut https_val: Option<&str> = None;
    let mut http_val: Option<&str> = None;
    for part in trimmed.split(';') {
        let Some((scheme, addr)) = part.trim().split_once('=') else {
            continue;
        };
        let s = scheme.trim().to_ascii_lowercase();
        let a = addr.trim();
        if a.is_empty() {
            continue;
        }
        if s == "https" {
            https_val = Some(a);
        } else if s == "http" {
            http_val = Some(a);
        }
    }
    https_val
        .or(http_val)
        .and_then(normalize_proxy_url)
}

#[cfg(windows)]
fn read_windows_system_proxy(host: &str, port: u16) -> Option<String> {
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY_CURRENT_USER, KEY_READ, REG_DWORD,
        REG_SZ,
    };

    let subkey: Vec<u16> = "Software\\Microsoft\\Windows\\CurrentVersion\\Internet Settings\0"
        .encode_utf16()
        .collect();
    unsafe {
        let mut hkey = std::ptr::null_mut();
        if RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_READ, &mut hkey) != 0 {
            return None;
        }

        let query_dword = |name: &str| -> Option<u32> {
            let wname: Vec<u16> = format!("{name}\0").encode_utf16().collect();
            let mut vtype: u32 = 0;
            let mut val: u32 = 0;
            let mut len: u32 = 4;
            let rc = RegQueryValueExW(
                hkey,
                wname.as_ptr(),
                std::ptr::null_mut(),
                &mut vtype,
                &mut val as *mut u32 as *mut u8,
                &mut len,
            );
            if rc == 0 && vtype == REG_DWORD && len == 4 {
                Some(val)
            } else {
                None
            }
        };

        let query_sz = |name: &str| -> Option<String> {
            let wname: Vec<u16> = format!("{name}\0").encode_utf16().collect();
            let mut vtype: u32 = 0;
            let mut len: u32 = 0;
            let rc = RegQueryValueExW(
                hkey,
                wname.as_ptr(),
                std::ptr::null_mut(),
                &mut vtype,
                std::ptr::null_mut(),
                &mut len,
            );
            if rc != 0 || vtype != REG_SZ || len < 2 || len > 16384 {
                return None;
            }
            let mut buf: Vec<u16> = vec![0u16; (len as usize + 1) / 2];
            let rc2 = RegQueryValueExW(
                hkey,
                wname.as_ptr(),
                std::ptr::null_mut(),
                &mut vtype,
                buf.as_mut_ptr() as *mut u8,
                &mut len,
            );
            if rc2 != 0 {
                return None;
            }
            let nul = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
            Some(String::from_utf16_lossy(&buf[..nul]))
        };

        let enabled = query_dword("ProxyEnable").unwrap_or(0);
        let result = if enabled == 1 {
            let bypassed = query_sz("ProxyOverride")
                .map(|ov| should_bypass_proxy(host, port, &ov))
                .unwrap_or(false);
            if bypassed {
                None
            } else {
                query_sz("ProxyServer").and_then(|s| parse_windows_proxy_server(&s))
            }
        } else {
            None
        };

        RegCloseKey(hkey);
        result
    }
}

/// 将桌面端网络代理模式透传到官方 `mgy` 子进程环境变量（供 `mgy update --json` 等联网命令复用）
pub(crate) fn apply_proxy_env_to_command(
    cmd: &mut std::process::Command,
    cfg: &NetworkConfig,
) -> Result<(), String> {
    const PROXY_KEYS: &[&str] = &[
        "HTTPS_PROXY",
        "https_proxy",
        "HTTP_PROXY",
        "http_proxy",
        "ALL_PROXY",
        "all_proxy",
    ];
    let mode = cfg.proxy_mode.trim().to_ascii_lowercase();
    match mode.as_str() {
        "direct" => {
            for k in PROXY_KEYS {
                cmd.env_remove(k);
            }
            Ok(())
        }
        "custom" => {
            let raw = cfg
                .custom_proxy_url
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    "[desktop:invalid_proxy] 已选择自定义代理，请先在「设置 → 网络代理」填写有效的代理地址（例如 http://127.0.0.1:7890）。"
                        .to_string()
                })?;
            let valid = validate_custom_proxy_url(raw).map_err(|err| format!("[desktop:invalid_proxy] {err}"))?;
            cmd.env("HTTPS_PROXY", &valid);
            cmd.env("https_proxy", &valid);
            cmd.env("HTTP_PROXY", &valid);
            cmd.env("http_proxy", &valid);
            cmd.env_remove("ALL_PROXY");
            cmd.env_remove("all_proxy");
            Ok(())
        }
        "" | "system" => {
            let has_env_proxy = PROXY_KEYS.iter().any(|k| {
                std::env::var(k)
                    .ok()
                    .map(|v| !v.trim().is_empty())
                    .unwrap_or(false)
            });
            #[cfg(windows)]
            if !has_env_proxy {
                if let Some(sys_proxy) = read_windows_system_proxy("github.com", 443) {
                    cmd.env("HTTPS_PROXY", &sys_proxy);
                    cmd.env("https_proxy", &sys_proxy);
                    cmd.env("HTTP_PROXY", &sys_proxy);
                    cmd.env("http_proxy", &sys_proxy);
                }
            }
            #[cfg(not(windows))]
            let _ = (cmd, has_env_proxy);
            Ok(())
        }
        other => Err(format!("不支持的代理模式：{other}")),
    }
}

/// 根据用户选择的代理模式决定本次请求使用的代理地址：
/// - `direct`：强制直连，忽略环境变量与系统代理；
/// - `custom`：强制走用户配置的 HTTP/HTTPS 代理（本地回环镜像自动直连）；
/// - `system`（默认）：优先环境变量，Windows 下未配置环境变量时自动读取系统代理（Internet Settings）
fn resolve_proxy_for_url(
    target_url: &str,
    net_cfg: &NetworkConfig,
) -> Result<Option<String>, String> {
    let (host, port) = extract_url_host_port(target_url).unwrap_or_else(|| (String::new(), 443));
    let mode = net_cfg.proxy_mode.trim().to_ascii_lowercase();
    match mode.as_str() {
        "direct" => Ok(None),
        "custom" => {
            let raw = net_cfg
                .custom_proxy_url
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    "[desktop:invalid_proxy] 已选择自定义代理，请先在「设置 → 网络代理」填写有效的代理地址（例如 http://127.0.0.1:7890）。"
                        .to_string()
                })?;
            let valid = validate_custom_proxy_url(raw).map_err(|err| format!("[desktop:invalid_proxy] {err}"))?;
            if !host.is_empty() && is_loopback_host(&host) {
                return Ok(None);
            }
            Ok(Some(valid))
        }
        "" | "system" => {
            if host.is_empty() || is_loopback_host(&host) {
                return Ok(None);
            }
            if let Ok(no_proxy) = std::env::var("NO_PROXY").or_else(|_| std::env::var("no_proxy")) {
                if should_bypass_proxy(&host, port, &no_proxy) {
                    return Ok(None);
                }
            }
            for key in [
                "HTTPS_PROXY",
                "https_proxy",
                "HTTP_PROXY",
                "http_proxy",
                "ALL_PROXY",
                "all_proxy",
            ] {
                if let Ok(val) = std::env::var(key) {
                    if let Some(norm) = normalize_proxy_url(&val) {
                        return Ok(Some(norm));
                    }
                }
            }
            #[cfg(windows)]
            {
                Ok(read_windows_system_proxy(&host, port))
            }
            #[cfg(not(windows))]
            {
                Ok(None)
            }
        }
        other => Err(format!("不支持的代理模式：{other}")),
    }
}

fn build_http_agent_for_url(
    target_url: &str,
    connect_timeout: Duration,
    read_timeout: Duration,
    net_cfg: &NetworkConfig,
) -> Result<ureq::Agent, String> {
    let mut builder = ureq::AgentBuilder::new()
        .timeout_connect(connect_timeout)
        .timeout_read(read_timeout)
        .redirects(0);
    if let Some(proxy_spec) = resolve_proxy_for_url(target_url, net_cfg)? {
        let proxy = ureq::Proxy::new(&proxy_spec)
            .map_err(|_| "网络代理配置无效，请检查代理地址后重试。".to_string())?;
        builder = builder.proxy(proxy);
    }
    Ok(builder.build())
}

fn user_agent_header() -> String {
    format!("multigravity-desktop/{}", env!("CARGO_PKG_VERSION"))
}

/// 严格校验原始 GitHub URL：只允许 HTTPS 与 GitHub 官方托管域名，阻断明文 HTTP、凭证注入、非法端口与跳转劫持
pub(crate) fn validate_allowed_download_url(raw_url: &str) -> Result<(), String> {
    if raw_url.is_empty()
        || raw_url.bytes().any(|b| b.is_ascii_control() || b == b' ')
        || raw_url.contains('\\')
    {
        return Err("下载地址包含非法字符。".to_string());
    }
    let rest = raw_url
        .strip_prefix("https://")
        .ok_or_else(|| format!("仅允许 HTTPS 下载地址：{raw_url}"))?;
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    if authority.is_empty() || authority.contains('@') {
        return Err(format!("下载地址主机段非法：{raw_url}"));
    }
    let host = match authority.split_once(':') {
        Some((h, "443")) => h,
        Some(_) => return Err(format!("不允许非标准 HTTPS 端口：{raw_url}")),
        None => authority,
    };
    let host_lower = host.to_ascii_lowercase();
    if !ALLOWED_GITHUB_HOSTS.iter().any(|allowed| *allowed == host_lower) {
        return Err(format!("不允许访问非 GitHub 官方域名：{host}"));
    }
    Ok(())
}

/// 校验请求或重定向目标：允许官方 GitHub HTTPS 域名，或用户显式配置镜像源的同一精确 Origin（禁止跳向未知第三方或明文降级）
fn validate_allowed_request_url(
    raw_url: &str,
    mirror: Option<&ParsedMirrorOrigin>,
) -> Result<(), String> {
    if validate_allowed_download_url(raw_url).is_ok() {
        return Ok(());
    }
    if let Some(m) = mirror {
        let (scheme, host_lower, port, _) = parse_http_url_origin(raw_url)?;
        if scheme == m.scheme && host_lower == m.host_lower && port == m.port {
            return Ok(());
        }
        return Err(format!(
            "拒绝访问非 GitHub 官方或当前镜像域名的地址：{host_lower}"
        ));
    }
    validate_allowed_download_url(raw_url)
}

fn resolve_redirect_url(
    current_url: &str,
    location: &str,
    mirror: Option<&ParsedMirrorOrigin>,
) -> Result<String, String> {
    let loc = location.trim();
    if loc.is_empty()
        || loc.bytes().any(|b| b.is_ascii_control() || b == b' ')
        || loc.contains('\\')
        || loc.starts_with("//")
    {
        return Err(format!("拒绝不安全的重定向目标：{loc}"));
    }
    if loc.starts_with("https://") || loc.starts_with("http://") {
        validate_allowed_request_url(loc, mirror)?;
        return Ok(loc.to_string());
    }
    if loc.contains("://") {
        return Err(format!("拒绝不安全的重定向目标：{loc}"));
    }
    let (_, _, _, origin) = parse_http_url_origin(current_url)?;
    let resolved = if loc.starts_with('/') {
        format!("{origin}{loc}")
    } else if loc.starts_with('?') {
        let base_no_query = current_url.split(['?', '#']).next().unwrap_or(current_url);
        format!("{base_no_query}{loc}")
    } else {
        // 相对路径引用（相对于当前路径目录）
        let base_no_query = current_url.split(['?', '#']).next().unwrap_or(current_url);
        let after_origin = base_no_query.strip_prefix(&origin).unwrap_or("");
        let dir = match after_origin.rfind('/') {
            Some(idx) => &after_origin[..=idx],
            None => "/",
        };
        format!("{origin}{dir}{loc}")
    };
    validate_allowed_request_url(&resolved, mirror)?;
    Ok(resolved)
}

fn http_get_github_checked(
    original_github_url: &str,
    read_timeout: Duration,
    accept: Option<&str>,
    net_cfg: &NetworkConfig,
) -> Result<ureq::Response, String> {
    let mirror = parse_mirror_origin(net_cfg)?;
    let initial_url = apply_github_mirror(original_github_url, mirror.as_ref())?;
    let ua = user_agent_header();
    let mut url = initial_url;

    for _ in 0..=MAX_REDIRECTS {
        validate_allowed_request_url(&url, mirror.as_ref())?;
        let agent =
            build_http_agent_for_url(&url, Duration::from_secs(15), read_timeout, net_cfg)?;
        let mut req = agent.get(&url).set("User-Agent", &ua);
        if let Some(acc) = accept {
            req = req.set("Accept", acc);
        }
        match req.call() {
            Ok(resp) => {
                let status = resp.status();
                if matches!(status, 301 | 302 | 303 | 307 | 308) {
                    let loc = resp
                        .header("location")
                        .ok_or_else(|| format!("重定向响应缺少 Location 头（HTTP {status}）"))?;
                    url = resolve_redirect_url(&url, loc, mirror.as_ref())?;
                    continue;
                }
                return Ok(resp);
            }
            Err(ureq::Error::Status(code, _)) => {
                return Err(format!("GitHub 请求失败（HTTP {code}）"));
            }
            Err(ureq::Error::Transport(t)) => {
                return Err(format!("网络连接失败：{t}"));
            }
        }
    }
    Err("下载重定向次数超过上限。".to_string())
}

fn http_get_text_checked(
    url: &str,
    max_bytes: u64,
    net_cfg: &NetworkConfig,
) -> Result<String, String> {
    let resp = http_get_github_checked(url, Duration::from_secs(20), None, net_cfg)?;
    let mut buf = Vec::new();
    let read_n = resp
        .into_reader()
        .take(max_bytes + 1)
        .read_to_end(&mut buf)
        .map_err(|e| format!("读取响应内容失败：{e}"))?;
    if read_n as u64 > max_bytes {
        return Err(format!("响应体积超过安全上限（{} 字节）。", max_bytes));
    }
    String::from_utf8(buf).map_err(|_| "响应内容不是有效的 UTF-8 文本。".to_string())
}

#[derive(Debug, Deserialize)]
struct ApiReleasePayload {
    tag_name: Option<String>,
    html_url: Option<String>,
    body: Option<String>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<ApiAssetPayload>,
}

#[derive(Debug, Deserialize)]
struct ApiAssetPayload {
    name: Option<String>,
    browser_download_url: Option<String>,
}

fn fetch_latest_github_release(
    owner: &str,
    repo: &str,
    net_cfg: &NetworkConfig,
) -> Result<GithubReleaseInfo, String> {
    let mirror = parse_mirror_origin(net_cfg)?;
    let mut api_url = format!("https://api.github.com/repos/{owner}/{repo}/releases/latest");
    // 若用户配置了 GitHub 镜像源，缩短 api.github.com 连接超时，连不上时快速切到镜像重定向回退
    let connect_timeout = if mirror.is_some() {
        Duration::from_secs(8)
    } else {
        Duration::from_secs(15)
    };
    let ua = user_agent_header();

    let mut api_resp: Option<ureq::Response> = None;
    for _ in 0..=3 {
        validate_allowed_download_url(&api_url)?;
        let agent =
            build_http_agent_for_url(&api_url, connect_timeout, Duration::from_secs(20), net_cfg)?;
        match agent
            .get(&api_url)
            .set("User-Agent", &ua)
            .set("Accept", "application/vnd.github+json")
            .call()
        {
            Ok(resp) => {
                let status = resp.status();
                if matches!(status, 301 | 302 | 303 | 307 | 308) {
                    let loc = resp
                        .header("location")
                        .ok_or_else(|| format!("GitHub API 重定向缺少 Location 头（HTTP {status}）"))?;
                    api_url = resolve_redirect_url(&api_url, loc, None)?;
                    continue;
                }
                api_resp = Some(resp);
                break;
            }
            Err(ureq::Error::Status(403 | 429, _)) => {
                // 校园网或共享出口撞到未认证 API 60 次/小时限流时，改用网页 /releases/latest 302 跳转解析最新版本标签
                return fetch_latest_release_via_redirect(owner, repo, net_cfg, mirror.as_ref());
            }
            Err(ureq::Error::Status(code, _)) if mirror.is_some() && code >= 500 => {
                return fetch_latest_release_via_redirect(owner, repo, net_cfg, mirror.as_ref());
            }
            Err(ureq::Error::Status(code, _)) => {
                return Err(format!("查询 GitHub 最新版本失败（HTTP {code}）"));
            }
            Err(ureq::Error::Transport(t)) => {
                if mirror.is_some() {
                    return fetch_latest_release_via_redirect(
                        owner,
                        repo,
                        net_cfg,
                        mirror.as_ref(),
                    );
                }
                return Err(format!("无法连接 GitHub 查询最新版本：{t}"));
            }
        }
    }

    let Some(resp) = api_resp else {
        if mirror.is_some() {
            return fetch_latest_release_via_redirect(owner, repo, net_cfg, mirror.as_ref());
        }
        return Err("GitHub API 重定向次数超过上限。".to_string());
    };

    let mut buf = Vec::new();
    let n = match resp
        .into_reader()
        .take(MAX_JSON_BYTES + 1)
        .read_to_end(&mut buf)
    {
        Ok(n) => n,
        Err(e) => {
            if mirror.is_some() {
                return fetch_latest_release_via_redirect(owner, repo, net_cfg, mirror.as_ref());
            }
            return Err(format!("读取 GitHub Release 元数据失败：{e}"));
        }
    };
    if n as u64 > MAX_JSON_BYTES {
        return Err("GitHub Release 元数据超出体积上限。".to_string());
    }
    let payload: ApiReleasePayload = serde_json::from_slice(&buf)
        .map_err(|e| format!("解析 GitHub Release 元数据失败：{e}"))?;
    if payload.draft || payload.prerelease {
        return Err("最新 Release 为草稿或预发布版本，已跳过。".to_string());
    }
    let tag_name = payload
        .tag_name
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "GitHub Release 缺少 tag_name。".to_string())?;
    let html_url = payload
        .html_url
        .filter(|u| validate_allowed_download_url(u).is_ok())
        .unwrap_or_else(|| format!("https://github.com/{owner}/{repo}/releases/tag/{tag_name}"));
    let assets = payload
        .assets
        .into_iter()
        .filter_map(|a| {
            let name = a.name?.trim().to_string();
            let download_url = a.browser_download_url?.trim().to_string();
            if name.is_empty() || validate_allowed_download_url(&download_url).is_err() {
                return None;
            }
            Some(GithubAsset { name, download_url })
        })
        .collect();
    Ok(GithubReleaseInfo {
        tag_name,
        html_url,
        body: payload.body.unwrap_or_default(),
        assets,
    })
}

fn extract_release_tag_from_html_page(html: &str, owner: &str, repo: &str) -> Option<String> {
    let official_prefix = format!("https://github.com/{owner}/{repo}/releases/tag/");
    let rel_prefix = format!("/{owner}/{repo}/releases/tag/");
    for needle in [official_prefix.as_str(), rel_prefix.as_str()] {
        let mut search = html;
        while let Some(pos) = search.find(needle) {
            let after = &search[pos + needle.len()..];
            let end = after
                .find(|c: char| matches!(c, '"' | '\'' | '<' | '>' | '?' | '#' | '/' | ' ' | '\n' | '\r' | '\t'))
                .unwrap_or(after.len());
            let candidate = after[..end].trim();
            if parse_stable_semver(candidate).is_some() {
                return Some(candidate.to_string());
            }
            search = after;
        }
    }
    None
}

fn extract_release_tag_from_redirect(
    resolved_url: &str,
    owner: &str,
    repo: &str,
    mirror: Option<&ParsedMirrorOrigin>,
) -> Option<String> {
    let official_prefix = format!("https://github.com/{owner}/{repo}/releases/tag/");
    let rel_prefix = format!("/{owner}/{repo}/releases/tag/");

    let mut tail_candidate: Option<&str> = resolved_url.strip_prefix(&official_prefix);
    if tail_candidate.is_none() {
        if let Some(m) = mirror {
            if let Some(after_mirror) = resolved_url.strip_prefix(&m.prefix_url) {
                let normalized_after = after_mirror.trim_start_matches('/');
                if let Some(t) = after_mirror.strip_prefix(&official_prefix) {
                    tail_candidate = Some(t);
                } else if let Some(t) = normalized_after.strip_prefix(&official_prefix) {
                    tail_candidate = Some(t);
                } else if let Some(t) = after_mirror.strip_prefix(&rel_prefix) {
                    tail_candidate = Some(t);
                } else if let Some(t) =
                    normalized_after.strip_prefix(rel_prefix.trim_start_matches('/'))
                {
                    tail_candidate = Some(t);
                }
            }
            if tail_candidate.is_none() {
                let same_origin_prefix = format!("{}{}", m.origin, rel_prefix);
                tail_candidate = resolved_url.strip_prefix(&same_origin_prefix);
            }
        }
    }

    let tag_raw = tail_candidate?
        .split(['?', '#', '/'])
        .next()
        .map(str::trim)?;
    parse_stable_semver(tag_raw)?;
    Some(tag_raw.to_string())
}

fn fetch_latest_release_via_redirect(
    owner: &str,
    repo: &str,
    net_cfg: &NetworkConfig,
    mirror: Option<&ParsedMirrorOrigin>,
) -> Result<GithubReleaseInfo, String> {
    let canonical_url = format!("https://github.com/{owner}/{repo}/releases/latest");
    let mut url = apply_github_mirror(&canonical_url, mirror)?;
    let ua = user_agent_header();

    for _ in 0..3 {
        validate_allowed_request_url(&url, mirror)?;
        let agent = build_http_agent_for_url(
            &url,
            Duration::from_secs(15),
            Duration::from_secs(20),
            net_cfg,
        )?;
        let resp = agent
            .get(&url)
            .set("User-Agent", &ua)
            .call()
            .map_err(|e| format!("回退查询 GitHub 最新版本失败：{e}"))?;

        let status = resp.status();
        if status == 200 && mirror.is_some() {
            // 部分 Cloudflare Worker / 反向代理镜像会自行跟随上游 302 并直接返回 Release HTML，保守读取前 64KB 提取标准 tag
            let mut buf = Vec::new();
            let _ = resp.into_reader().take(64 * 1024).read_to_end(&mut buf);
            let html = String::from_utf8_lossy(&buf);
            if let Some(tag_name) = extract_release_tag_from_html_page(&html, owner, repo) {
                return Ok(GithubReleaseInfo {
                    html_url: format!("https://github.com/{owner}/{repo}/releases/tag/{tag_name}"),
                    tag_name,
                    body: String::new(),
                    assets: Vec::new(),
                });
            }
            return Err(
                "当前 GitHub 镜像未返回版本跳转头且页面中未找到稳定版本号，请更换兼容镜像或改用网络代理。"
                    .to_string(),
            );
        }

        if !matches!(status, 301 | 302 | 303 | 307 | 308) {
            return Err(format!(
                "GitHub Releases 最新版本重定向异常（HTTP {status}）"
            ));
        }
        let loc = resp
            .header("location")
            .ok_or_else(|| "GitHub Releases 重定向缺少 Location 头。".to_string())?;
        let resolved = resolve_redirect_url(&url, loc, mirror)?;
        if let Some(tag_name) = extract_release_tag_from_redirect(&resolved, owner, repo, mirror) {
            return Ok(GithubReleaseInfo {
                html_url: format!("https://github.com/{owner}/{repo}/releases/tag/{tag_name}"),
                tag_name,
                body: String::new(),
                assets: Vec::new(),
            });
        }
        url = resolved;
    }

    Err(format!("无法从重定向地址解析有效版本标签：{url}"))
}

/// 使用标准 `semver` crate 严格解析 SemVer 2.0.0（拒绝前导零数字段与非法构建元数据，并正确比较超大预发布编号）
pub(crate) fn parse_semver(raw: &str) -> Option<Version> {
    let trimmed = raw.trim();
    let without_v = trimmed.strip_prefix(['v', 'V']).unwrap_or(trimmed);
    Version::parse(without_v).ok()
}

pub(crate) fn parse_stable_semver(raw: &str) -> Option<(u64, u64, u64)> {
    let parsed = parse_semver(raw)?;
    if !parsed.pre.is_empty() || !parsed.build.is_empty() {
        return None;
    }
    Some((parsed.major, parsed.minor, parsed.patch))
}

pub(crate) fn compare_semver_newer(latest: &str, current: &str) -> Result<bool, String> {
    let l = parse_semver(latest)
        .ok_or_else(|| format!("远端最新版本号格式无效：{latest}"))?;
    let c = parse_semver(current)
        .ok_or_else(|| format!("当前应用版本号格式无效：{current}"))?;
    Ok(l.cmp_precedence(&c) == std::cmp::Ordering::Greater)
}

/// 解析 sha256sum / checksums.txt / SHA256SUMS.txt，精确匹配文件名并拒绝同名冲突摘要
pub(crate) fn lookup_sha256_for_asset(
    checksums_text: &str,
    asset_name: &str,
) -> Result<String, String> {
    let mut matched: Option<String> = None;
    for raw_line in checksums_text.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut split = line.split_whitespace();
        let Some(hash_raw) = split.next() else {
            continue;
        };
        let Some(name_raw) = split.next() else {
            continue;
        };
        if split.next().is_some() {
            continue;
        }
        if hash_raw.len() != 64 || !hash_raw.bytes().all(|b| b.is_ascii_hexdigit()) {
            continue;
        }
        let clean_name = name_raw
            .strip_prefix('*')
            .unwrap_or(name_raw)
            .strip_prefix("./")
            .unwrap_or(name_raw.strip_prefix('*').unwrap_or(name_raw));
        if clean_name == asset_name {
            let lower = hash_raw.to_ascii_lowercase();
            if let Some(prev) = &matched {
                if prev != &lower {
                    return Err(format!("[desktop:integrity] 校验文件中存在互相冲突的 {} 摘要。", asset_name));
                }
            } else {
                matched = Some(lower);
            }
        }
    }
    matched.ok_or_else(|| format!("[desktop:integrity] 校验文件中未找到 {asset_name} 对应的 SHA-256 摘要。"))
}

fn download_and_verify_sha256_into_file(
    url: &str,
    expected_sha256: &str,
    mut file: File,
    dest_path: &Path,
    max_bytes: u64,
    net_cfg: &NetworkConfig,
    cancel_flag: Option<&AtomicBool>,
    progress: Option<(&AppHandle, &str)>,
) -> Result<(), String> {
    let resp = http_get_github_checked(url, Duration::from_secs(180), None, net_cfg)?;
    let total_bytes = resp
        .header("content-length")
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|&n| n > 0 && n <= max_bytes);
    if let Some((app, kind)) = progress {
        emit_download_progress(app, kind, "downloading", 0, total_bytes);
    }

    let mut reader = resp.into_reader().take(max_bytes + 1);
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut total: u64 = 0;
    let mut last_emit = Instant::now();

    let download_res: Result<(), String> = (|| {
        loop {
            if cancel_flag.is_some_and(|f| f.load(Ordering::SeqCst)) {
                return Err("应用正在退出，已取消当前下载。".to_string());
            }
            let n = reader
                .read(&mut buf)
                .map_err(|e| format!("下载文件读取失败：{e}"))?;
            if n == 0 {
                break;
            }
            total = total.saturating_add(n as u64);
            if total > max_bytes {
                return Err(format!(
                    "下载文件体积超过安全上限（{} MB）。",
                    max_bytes / (1024 * 1024)
                ));
            }
            hasher.update(&buf[..n]);
            file.write_all(&buf[..n])
                .map_err(|e| crate::ui_error::file_error("写入下载文件失败", &e))?;
            if let Some((app, kind)) = progress {
                if last_emit.elapsed() >= Duration::from_millis(120) {
                    emit_download_progress(app, kind, "downloading", total, total_bytes);
                    last_emit = Instant::now();
                }
            }
        }
        if let Some((app, kind)) = progress {
            emit_download_progress(app, kind, "verifying", total, total_bytes.or(Some(total)));
        }
        file.sync_all()
            .map_err(|e| crate::ui_error::file_error("同步下载文件到磁盘失败", &e))?;
        Ok(())
    })();

    drop(file);
    if let Err(err) = download_res {
        let _ = fs::remove_file(dest_path);
        return Err(err);
    }

    let actual_hex = encode_hex_lower(&hasher.finalize());
    if actual_hex != expected_sha256.to_ascii_lowercase() {
        let _ = fs::remove_file(dest_path);
        return Err(format!(
            "[desktop:integrity] SHA-256 校验失败（期望 {}，实际 {}），已丢弃下载文件。",
            &expected_sha256[..12.min(expected_sha256.len())],
            &actual_hex[..12.min(actual_hex.len())]
        ));
    }
    Ok(())
}

fn encode_hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

/// 严格校验归档内成员路径：禁止绝对路径、`..` 穿越与深层嵌套，只允许根目录或单层子目录下的目标可执行文件
pub(crate) fn matches_safe_archive_binary(raw_name: &str, expected_bin: &str) -> bool {
    if raw_name.is_empty() || raw_name.contains('\0') || raw_name.contains('\\') {
        return false;
    }
    let p = Path::new(raw_name);
    let mut parts: Vec<&str> = Vec::new();
    for comp in p.components() {
        match comp {
            Component::Normal(os) => {
                let Some(s) = os.to_str() else {
                    return false;
                };
                if s.is_empty() || s.contains(':') {
                    return false;
                }
                parts.push(s);
            }
            Component::CurDir => continue,
            Component::RootDir | Component::ParentDir | Component::Prefix(_) => return false,
        }
    }
    if parts.is_empty() || parts.len() > 2 {
        return false;
    }
    let last = *parts.last().unwrap();
    if cfg!(windows) {
        last.eq_ignore_ascii_case(expected_bin)
    } else {
        last == expected_bin
    }
}

pub(crate) fn extract_single_binary_from_zip(
    zip_path: &Path,
    expected_bin: &str,
    out_file: File,
    dest_path: &Path,
) -> Result<(), String> {
    let file = File::open(zip_path).map_err(|e| crate::ui_error::file_error("无法打开 ZIP 归档", &e))?;
    let mut archive = ZipArchive::new(file).map_err(|e| format!("解析 ZIP 归档失败：{e}"))?;

    let mut matched_idx: Option<usize> = None;
    for i in 0..archive.len() {
        let entry = archive
            .by_index(i)
            .map_err(|e| format!("读取 ZIP 条目失败：{e}"))?;
        if entry.is_dir() {
            continue;
        }
        // 拒绝 ZIP 符号链接（POSIX mode S_IFLNK = 0o120000）
        if let Some(mode) = entry.unix_mode() {
            if (mode & 0o170000) == 0o120000 {
                continue;
            }
        }
        if matches_safe_archive_binary(entry.name(), expected_bin) {
            if matched_idx.is_some() {
                return Err(format!("ZIP 归档中包含多个同名 {expected_bin}，已拒绝解压。"));
            }
            matched_idx = Some(i);
        }
    }

    let idx = matched_idx.ok_or_else(|| format!("ZIP 归档中未找到 {expected_bin}。"))?;
    let entry = archive
        .by_index(idx)
        .map_err(|e| format!("读取 ZIP 目标文件失败：{e}"))?;
    write_bounded_stream_into_file(entry, out_file, dest_path, MAX_EXTRACTED_BINARY_BYTES)
}

pub(crate) fn extract_single_binary_from_targz(
    targz_path: &Path,
    expected_bin: &str,
    out_file: File,
    dest_path: &Path,
) -> Result<(), String> {
    let file = File::open(targz_path).map_err(|e| crate::ui_error::file_error("无法打开 tar.gz 归档", &e))?;
    let gz = GzDecoder::new(file);
    let mut archive = Archive::new(gz);
    let entries = archive
        .entries()
        .map_err(|e| format!("读取 tar.gz 目录失败：{e}"))?;

    let mut out_opt = Some(out_file);
    let mut extracted = false;
    for entry_res in entries {
        let entry = entry_res.map_err(|e| format!("解析 tar.gz 条目失败：{e}"))?;
        if !entry.header().entry_type().is_file() {
            continue;
        }
        let path = entry
            .path()
            .map_err(|e| format!("读取 tar.gz 条目路径失败：{e}"))?;
        let Some(name_str) = path.to_str() else {
            continue;
        };
        if matches_safe_archive_binary(name_str, expected_bin) {
            if extracted {
                let _ = fs::remove_file(dest_path);
                return Err(format!("tar.gz 归档中包含多个同名 {expected_bin}，已拒绝解压。"));
            }
            let target_file = out_opt
                .take()
                .ok_or_else(|| "解压目标文件句柄已被消耗。".to_string())?;
            write_bounded_stream_into_file(
                entry,
                target_file,
                dest_path,
                MAX_EXTRACTED_BINARY_BYTES,
            )?;
            extracted = true;
        }
    }

    if !extracted {
        return Err(format!("tar.gz 归档中未找到 {expected_bin}。"));
    }
    Ok(())
}

fn write_bounded_stream_into_file<R: Read>(
    reader: R,
    mut out: File,
    dest_path: &Path,
    max_bytes: u64,
) -> Result<(), String> {
    let mut limited = reader.take(max_bytes + 1);
    let res: Result<u64, String> = (|| {
        let copied = io::copy(&mut limited, &mut out)
            .map_err(|e| crate::ui_error::file_error("解压写入失败", &e))?;
        if copied == 0 {
            return Err("解压出的可执行文件为空。".to_string());
        }
        if copied > max_bytes {
            return Err(format!(
                "解压文件体积超过安全上限（{} MB）。",
                max_bytes / (1024 * 1024)
            ));
        }
        out.sync_all()
            .map_err(|e| crate::ui_error::file_error("同步解压文件到磁盘失败", &e))?;
        Ok(copied)
    })();
    drop(out);
    if let Err(err) = res {
        let _ = fs::remove_file(dest_path);
        return Err(err);
    }
    Ok(())
}

pub(crate) fn verify_executable_magic(path: &Path) -> Result<(), String> {
    let mut file = File::open(path).map_err(|e| format!("无法读取可执行文件头：{e}"))?;
    let mut magic = [0u8; 4];
    file.read_exact(&mut magic)
        .map_err(|_| "下载的文件内容过短，不是有效的可执行程序。".to_string())?;

    #[cfg(windows)]
    let valid = magic[0] == b'M' && magic[1] == b'Z';

    #[cfg(target_os = "macos")]
    let valid = matches!(
        magic,
        [0xFE, 0xED, 0xFA, 0xCE]
            | [0xCE, 0xFA, 0xED, 0xFE]
            | [0xFE, 0xED, 0xFA, 0xCF]
            | [0xCF, 0xFA, 0xED, 0xFE]
            | [0xCA, 0xFE, 0xBA, 0xBE]
            | [0xBE, 0xBA, 0xFE, 0xCA]
    );

    #[cfg(not(any(windows, target_os = "macos")))]
    let valid = magic == [0x7F, b'E', b'L', b'F'];

    if !valid {
        return Err("[desktop:integrity] 校验失败：下载产物不是当前平台有效的可执行文件。".to_string());
    }
    Ok(())
}

fn set_executable_permissions(path: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let perms = fs::Permissions::from_mode(0o755);
        fs::set_permissions(path, perms)
            .map_err(|e| format!("设置可执行权限失败 {}: {e}", path.display()))?;
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

/// 原子不覆盖发布器：使用 `hard_link`（或不支持硬链接卷上的 `create_new(true)` 复制）独占落盘目标文件，
/// 杜绝下载期间目标路径被外部创建后遭到静默覆盖；偏好提交失败时可直接删除新建目标完成干净回滚。
struct ExclusiveBinaryPublish {
    target: PathBuf,
}

impl ExclusiveBinaryPublish {
    fn publish_no_replace(staged: &Path, target: &Path) -> Result<Self, String> {
        let occupied_msg = || {
            format!(
                "目标安装位置已存在文件或目录（{}），为避免覆盖已有 mgy 程序，请清空「设置 → mgy 程序路径」直接复用它，或先移除原文件后再重试下载。",
                target.display()
            )
        };
        match fs::hard_link(staged, target) {
            Ok(()) => Ok(Self {
                target: target.to_path_buf(),
            }),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => Err(occupied_msg()),
            Err(_) => {
                // FAT32/exFAT 等不支持硬链接的文件系统回退到 create_new(true) 独占创建 + 完整复制
                let mut dst = match OpenOptions::new().write(true).create_new(true).open(target) {
                    Ok(f) => f,
                    Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                        return Err(occupied_msg());
                    }
                    Err(e) => {
                        return Err(crate::ui_error::file_error(
                    format_args!("独占创建目标文件 {}", target.display()),
                    &e,
                ));
                    }
                };
                let copy_res: Result<(), String> = (|| {
                    let mut src = File::open(staged)
                        .map_err(|e| crate::ui_error::file_error("读取暂存二进制失败", &e))?;
                    io::copy(&mut src, &mut dst)
                        .map_err(|e| crate::ui_error::file_error("写入目标二进制失败", &e))?;
                    dst.sync_all()
                        .map_err(|e| crate::ui_error::file_error("同步目标二进制到磁盘失败", &e))?;
                    Ok(())
                })();
                drop(dst);
                if let Err(err) = copy_res {
                    let _ = fs::remove_file(target);
                    return Err(err);
                }
                if let Err(err) = set_executable_permissions(target) {
                    let _ = fs::remove_file(target);
                    return Err(err);
                }
                Ok(Self {
                    target: target.to_path_buf(),
                })
            }
        }
    }

    fn commit(self) {}

    fn rollback(self) -> Result<(), String> {
        match fs::remove_file(&self.target) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(format!(
                "无法清理新建的目标文件 {}（{e}）",
                self.target.display()
            )),
        }
    }
}

fn unique_temp_path(dir: &Path, prefix: &str, ext: &str) -> PathBuf {
    let seq = TEMP_FILE_SEQ.fetch_add(1, Ordering::Relaxed);
    let ts = chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0);
    dir.join(format!("{prefix}-{}-{seq}-{ts:x}.{ext}", std::process::id()))
}

#[cfg(windows)]
fn allocate_nonexistent_path(dir: &Path, prefix: &str, ext: &str) -> Result<PathBuf, String> {
    for _ in 0..32 {
        let candidate = unique_temp_path(dir, prefix, ext);
        if !candidate.exists() {
            return Ok(candidate);
        }
    }
    Err(format!("在 {} 中无法分配唯一临时文件名。", dir.display()))
}

/// 独占创建临时文件（遇重名自动重试），只有在真正确立所有权后才返回句柄和路径
fn create_exclusive_temp_file(
    dir: &Path,
    prefix: &str,
    ext: &str,
) -> Result<(File, PathBuf), String> {
    for _ in 0..32 {
        let candidate = unique_temp_path(dir, prefix, ext);
        match OpenOptions::new().write(true).create_new(true).open(&candidate) {
            Ok(file) => return Ok((file, candidate)),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(err) => {
                return Err(crate::ui_error::file_error(
                    format_args!("无法创建临时文件 {}", candidate.display()),
                    &err,
                ));
            }
        }
    }
    Err(format!("在 {} 中创建唯一临时文件多次碰撞失败。", dir.display()))
}

#[cfg(windows)]
fn create_exclusive_temp_dir(parent: &Path, prefix: &str) -> Result<PathBuf, String> {
    for _ in 0..32 {
        let seq = TEMP_FILE_SEQ.fetch_add(1, Ordering::Relaxed);
        let ts = chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0);
        let candidate = parent.join(format!("{prefix}-{}-{seq}-{ts:x}", std::process::id()));
        match fs::create_dir(&candidate) {
            Ok(()) => return Ok(candidate),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(err) => {
                return Err(crate::ui_error::file_error(
                    format_args!("无法创建临时更新目录 {}", candidate.display()),
                    &err,
                ));
            }
        }
    }
    Err(format!("在 {} 中创建唯一临时目录多次碰撞失败。", parent.display()))
}

/// 仅对已独占创建的临时文件生效的清理守卫：同步登记到清理清单，防止进程强退时遗留临时文件；正常析构时同时删除文件与清单记录
struct OwnedTempFileGuard(PathBuf);
impl OwnedTempFileGuard {
    fn arm(path: PathBuf) -> Self {
        record_updater_cleanup_artifact("mgy_temp", &path);
        Self(path)
    }
}
impl Drop for OwnedTempFileGuard {
    fn drop(&mut self) {
        let removed = match fs::remove_file(&self.0) {
            Ok(()) => true,
            Err(e) if e.kind() == io::ErrorKind::NotFound => true,
            Err(_) => false,
        };
        // 仅在文件确认删除或已不存在时才注销清单记录，遇到临时锁失败则保留记录交由下次启动回收
        if removed {
            remove_updater_cleanup_record("mgy_temp", &self.0);
        }
    }
}

fn summarize_release_notes(body: &str, max_chars: usize) -> String {
    let cleaned: Vec<&str> = body
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    let joined = cleaned.join("\n");
    if joined.chars().count() <= max_chars {
        return joined;
    }
    let truncated: String = joined.chars().take(max_chars).collect();
    format!("{truncated}…")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_allowed_github_urls_and_rejects_spoofing() {
        assert!(validate_allowed_download_url(
            "https://api.github.com/repos/GHSaiMo/antigravity-mobile/releases/latest"
        )
        .is_ok());
        assert!(validate_allowed_download_url(
            "https://objects.githubusercontent.com/github-production-release-asset/foo.zip"
        )
        .is_ok());
        assert!(validate_allowed_download_url(
            "http://github.com/HelloWorldGitHub114/multigravity-desktop/releases/latest"
        )
        .is_err());
        assert!(validate_allowed_download_url(
            "https://github.com@evil.example/payload.exe"
        )
        .is_err());
        assert!(validate_allowed_download_url("https://evil.example/payload.exe").is_err());
        assert!(validate_allowed_download_url("https://github.com:8443/foo").is_err());
    }

    #[test]
    fn parses_windows_system_proxy_and_bypass_rules() {
        assert_eq!(
            parse_windows_proxy_server("127.0.0.1:10808").as_deref(),
            Some("http://127.0.0.1:10808")
        );
        assert_eq!(
            parse_windows_proxy_server("http=127.0.0.1:7890;https=127.0.0.1:7891;socks=127.0.0.1:7892")
                .as_deref(),
            Some("http://127.0.0.1:7891")
        );
        assert_eq!(
            parse_windows_proxy_server("http=127.0.0.1:7890").as_deref(),
            Some("http://127.0.0.1:7890")
        );
        assert!(should_bypass_proxy("localhost", 443, "<local>;*.corp.local"));
        assert!(should_bypass_proxy("api.github.com", 443, "*.github.com"));
        assert!(should_bypass_proxy("127.0.0.1", 8080, "<local>;localhost;127.*"));
        assert!(should_bypass_proxy("10.12.34.56", 443, "10.*;192.168.*"));
        assert!(should_bypass_proxy("192.168.1.9", 443, "192.168.0.0/16"));
        assert!(should_bypass_proxy("mirror.corp.local", 8080, "mirror.corp.local:8080"));
        assert!(!should_bypass_proxy("mirror.corp.local", 443, "mirror.corp.local:8080"));
        assert!(should_bypass_proxy("sub.example.com", 443, "example.com"));
        assert!(!should_bypass_proxy("objects.githubusercontent.com", 443, "<local>;localhost;127.*"));
    }

    #[test]
    fn validates_custom_proxy_and_resolves_proxy_modes() {
        assert_eq!(
            validate_custom_proxy_url("127.0.0.1:7890").unwrap(),
            "http://127.0.0.1:7890"
        );
        assert_eq!(
            validate_custom_proxy_url("HTTP://Proxy.Local:8080/").unwrap(),
            "http://proxy.local:8080"
        );
        assert_eq!(
            validate_custom_proxy_url("http://user:pass@127.0.0.1:7890").unwrap(),
            "http://user:pass@127.0.0.1:7890"
        );
        // ureq 2.12.1 内部 Proxy::parse_address 不支持 IPv6 字面量代理或百分号转义认证
        assert!(validate_custom_proxy_url("http://[::1]:10808").is_err());
        assert!(validate_custom_proxy_url("http://user:p%40ss@127.0.0.1:7890").is_err());
        assert!(validate_custom_proxy_url("https://proxy.local:8443").is_err());
        assert!(validate_custom_proxy_url("socks5://127.0.0.1:10808").is_err());
        assert!(validate_custom_proxy_url("http://127.0.0.1").is_err());
        assert!(validate_custom_proxy_url("http://127.0.0.1:7890/path").is_err());
        assert!(validate_custom_proxy_url("").is_err());

        let direct_cfg = NetworkConfig {
            proxy_mode: "direct".to_string(),
            custom_proxy_url: Some("http://127.0.0.1:7890".to_string()),
            github_mirror_url: None,
        };
        assert_eq!(
            resolve_proxy_for_url("https://github.com/a/b", &direct_cfg).unwrap(),
            None
        );

        let custom_cfg = NetworkConfig {
            proxy_mode: "custom".to_string(),
            custom_proxy_url: Some("127.0.0.1:7890".to_string()),
            github_mirror_url: None,
        };
        assert_eq!(
            resolve_proxy_for_url("https://github.com/a/b", &custom_cfg)
                .unwrap()
                .as_deref(),
            Some("http://127.0.0.1:7890")
        );
        // 本地回环镜像自动绕过代理，避免代理环路
        assert_eq!(
            resolve_proxy_for_url("http://127.0.0.1:8080/https://github.com/a/b", &custom_cfg)
                .unwrap(),
            None
        );

        let empty_custom_cfg = NetworkConfig {
            proxy_mode: "custom".to_string(),
            custom_proxy_url: None,
            github_mirror_url: None,
        };
        assert!(resolve_proxy_for_url("https://github.com/a/b", &empty_custom_cfg).is_err());
    }

    #[test]
    fn validates_github_mirror_and_enforces_redirect_allowlist() {
        assert_eq!(
            validate_github_mirror_url("https://GH-Proxy.com").unwrap(),
            "https://gh-proxy.com/"
        );
        assert_eq!(
            validate_github_mirror_url("https://mirror.example.com/gh///").unwrap(),
            "https://mirror.example.com/gh/"
        );
        assert_eq!(
            validate_github_mirror_url("http://127.0.0.1:8080/proxy").unwrap(),
            "http://127.0.0.1:8080/proxy/"
        );
        assert!(validate_github_mirror_url("http://mirror.example.com/").is_err());
        assert!(validate_github_mirror_url("https://github.com@evil.example/").is_err());
        assert!(validate_github_mirror_url("https://github.com/").is_err());
        assert!(validate_github_mirror_url("https://mirror.example.com/a?x=1").is_err());

        let m = parse_github_mirror_url("https://gh-proxy.com/").unwrap();
        let rewritten = apply_github_mirror(
            "https://github.com/GHSaiMo/antigravity-mobile/releases/download/v1.0.0/checksums.txt",
            Some(&m),
        )
        .unwrap();
        assert_eq!(
            rewritten,
            "https://gh-proxy.com/https://github.com/GHSaiMo/antigravity-mobile/releases/download/v1.0.0/checksums.txt"
        );
        assert!(resolve_redirect_url(
            &rewritten,
            "https://gh-proxy.com/https://objects.githubusercontent.com/foo",
            Some(&m)
        )
        .is_ok());
        assert!(resolve_redirect_url(
            &rewritten,
            "https://objects.githubusercontent.com/foo",
            Some(&m)
        )
        .is_ok());
        assert!(resolve_redirect_url(
            &rewritten,
            "https://evil.example/payload.exe",
            Some(&m)
        )
        .is_err());
        assert!(resolve_redirect_url(
            &rewritten,
            "http://gh-proxy.com/downgrade",
            Some(&m)
        )
        .is_err());

        assert_eq!(
            extract_release_tag_from_redirect(
                "https://gh-proxy.com/https://github.com/GHSaiMo/antigravity-mobile/releases/tag/v1.2.3",
                "GHSaiMo",
                "antigravity-mobile",
                Some(&m)
            )
            .as_deref(),
            Some("v1.2.3")
        );
        assert_eq!(
            extract_release_tag_from_redirect(
                "https://gh-proxy.com/GHSaiMo/antigravity-mobile/releases/tag/v1.2.3",
                "GHSaiMo",
                "antigravity-mobile",
                Some(&m)
            )
            .as_deref(),
            Some("v1.2.3")
        );
        assert_eq!(
            extract_release_tag_from_redirect(
                "https://github.com/GHSaiMo/antigravity-mobile/releases/tag/v1.2.3-beta.1",
                "GHSaiMo",
                "antigravity-mobile",
                Some(&m)
            ),
            None
        );
        // 支持相对路径重定向与 Cloudflare Worker 返回 200 HTML 的标准 tag 提取
        assert_eq!(
            resolve_redirect_url(
                "https://gh-proxy.com/a/b",
                "tag/v1.2.3",
                Some(&m)
            )
            .unwrap(),
            "https://gh-proxy.com/a/tag/v1.2.3"
        );
        assert_eq!(
            resolve_redirect_url(
                "https://gh-proxy.com/a/b?foo=1",
                "?bar=2",
                Some(&m)
            )
            .unwrap(),
            "https://gh-proxy.com/a/b?bar=2"
        );
        assert_eq!(
            extract_release_tag_from_html_page(
                r#"<link rel="canonical" href="https://github.com/GHSaiMo/antigravity-mobile/releases/tag/v1.4.2">"#,
                "GHSaiMo",
                "antigravity-mobile"
            )
            .as_deref(),
            Some("v1.4.2")
        );
    }

    #[test]
    fn parses_and_compares_semver_including_prereleases() {
        assert_eq!(parse_stable_semver("v0.10.2"), Some((0, 10, 2)));
        assert_eq!(parse_stable_semver("1.3.5"), Some((1, 3, 5)));
        assert_eq!(parse_stable_semver("v0.3.0-beta.1"), None);
        assert!(compare_semver_newer("v0.10.0", "0.2.0").unwrap());
        assert!(compare_semver_newer("v0.3.0", "v0.2.9").unwrap());
        assert!(compare_semver_newer("v0.3.0", "0.3.0-rc.1").unwrap());
        assert!(compare_semver_newer("v0.4.0", "0.3.0-rc.1").unwrap());
        assert!(compare_semver_newer("v0.3.0-rc.10", "0.3.0-rc.2").unwrap());
        assert!(compare_semver_newer(
            "1.0.0-rc.100000000000000000000",
            "1.0.0-rc.99999999999999999999"
        )
        .unwrap());
        assert!(!compare_semver_newer("v0.2.0", "0.2.0").unwrap());
        assert!(!compare_semver_newer("v0.1.9", "0.2.0").unwrap());
        assert!(compare_semver_newer("1.0.0-01", "0.2.0").is_err());
        assert!(compare_semver_newer("invalid-tag", "0.2.0").is_err());
    }

    #[test]
    fn refuses_overwriting_existing_target_and_rolls_back_fresh_publish() {
        let dir = std::env::temp_dir().join(format!(
            "mgy-updater-dir-target-{}",
            TEMP_FILE_SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let staged = dir.join("staged.bin");
        let target_dir = dir.join("mgy.exe");
        fs::create_dir_all(&target_dir).unwrap();
        fs::write(&staged, b"MZfake").unwrap();
        let err = ExclusiveBinaryPublish::publish_no_replace(&staged, &target_dir)
            .err()
            .expect("directory target must be rejected");
        assert!(err.contains("已存在"));
        assert!(target_dir.is_dir());

        // 即使目标在下载期间被创建为普通文件，原子不覆盖发布也必须拒绝并保留原文件
        let target_file = dir.join("real-mgy.exe");
        fs::write(&target_file, b"USER_EXISTING").unwrap();
        let staged2 = dir.join("staged2.bin");
        fs::write(&staged2, b"DOWNLOADED").unwrap();
        let err2 = ExclusiveBinaryPublish::publish_no_replace(&staged2, &target_file)
            .err()
            .expect("existing file must never be overwritten");
        assert!(err2.contains("已存在"));
        assert_eq!(fs::read(&target_file).unwrap(), b"USER_EXISTING");

        // 新建目标在偏好提交失败时可干净回滚删除
        let fresh_file = dir.join("fresh-mgy.exe");
        let staged3 = dir.join("staged3.bin");
        fs::write(&staged3, b"FRESH").unwrap();
        let tx = ExclusiveBinaryPublish::publish_no_replace(&staged3, &fresh_file).unwrap();
        assert_eq!(fs::read(&fresh_file).unwrap(), b"FRESH");
        tx.rollback().unwrap();
        assert!(!fresh_file.exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn parses_sha256_checksums_and_rejects_conflicts() {
        let digest_a = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        let digest_b = "fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210";
        let text = format!(
            "# comment\n{digest_a}  *multigravity-windows-amd64.zip\n{digest_b}  ./SHA256SUMS.txt\n"
        );
        assert_eq!(
            lookup_sha256_for_asset(&text, "multigravity-windows-amd64.zip").unwrap(),
            digest_a
        );
        assert!(lookup_sha256_for_asset(&text, "missing.zip").is_err());

        let conflict = format!("{digest_a}  foo.zip\n{digest_b}  foo.zip\n");
        assert!(lookup_sha256_for_asset(&conflict, "foo.zip").is_err());
    }

    #[test]
    fn rejects_unsafe_archive_member_paths() {
        assert!(matches_safe_archive_binary("mgy.exe", "mgy.exe"));
        assert!(matches_safe_archive_binary("multigravity-windows-amd64/mgy.exe", "mgy.exe"));
        assert!(!matches_safe_archive_binary("../mgy.exe", "mgy.exe"));
        assert!(!matches_safe_archive_binary("/mgy.exe", "mgy.exe"));
        assert!(!matches_safe_archive_binary("a/b/mgy.exe", "mgy.exe"));
        assert!(!matches_safe_archive_binary("C:/mgy.exe", "mgy.exe"));
    }

    #[test]
    fn extracts_single_binary_from_zip_and_rejects_traversal() {
        let dir = std::env::temp_dir().join(format!(
            "mgy-updater-test-{}",
            TEMP_FILE_SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&dir).unwrap();
        let zip_path = dir.join("sample.zip");
        {
            let file = File::create(&zip_path).unwrap();
            let mut zw = zip::ZipWriter::new(file);
            let opts = zip::write::SimpleFileOptions::default();
            zw.start_file("../evil.exe", opts).unwrap();
            zw.write_all(b"MZevil").unwrap();
            zw.start_file("pkg/mgy.exe", opts).unwrap();
            zw.write_all(b"MZreal-mgy-binary").unwrap();
            zw.finish().unwrap();
        }
        let (out_file, out) = create_exclusive_temp_file(&dir, "mgy-extract", "exe").unwrap();
        extract_single_binary_from_zip(&zip_path, "mgy.exe", out_file, &out).unwrap();
        assert_eq!(fs::read(&out).unwrap(), b"MZreal-mgy-binary");
        let _ = fs::remove_dir_all(&dir);
    }
}
