use crate::env_config::{
    absolutize_path, absolutize_path_strict, atomic_write_file, load_effective_launch_config,
    resolve_data_dir, resolve_data_dir_strict, resolve_default_unprofiled_data_dir,
    resolve_env_path, resolve_explicit_env_override, save_env_settings, EnvSettings,
    EnvSettingsPatch,
};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::VecDeque;
use std::fs;
use std::io::{BufRead, BufReader, Read};
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime};
use tauri::{AppHandle, Emitter};

#[cfg(unix)]
use std::os::unix::process::CommandExt as UnixCommandExt;
#[cfg(windows)]
use std::os::windows::process::CommandExt;

static PREFS_FILE_LOCK: Mutex<()> = Mutex::new(());

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const MAX_LOG_LINES: usize = 2000;
const MAX_CLI_STREAM_BYTES: u64 = 1024 * 1024; // 1 MiB 单路输出上限，防止异常子进程耗尽内存
const TIMEOUT_FAST_CLI: Duration = Duration::from_secs(6);
const TIMEOUT_CONTROL_CLI: Duration = Duration::from_secs(15);
const TIMEOUT_UPDATE_CHECK: Duration = Duration::from_secs(20);
const TIMEOUT_UPDATE_APPLY: Duration = Duration::from_secs(180);

const REQUIRED_V1_CAPS: &[&str] = &[
    "envelope.v1",
    "version.v1",
    "status.v1",
    "stop.v1",
    "pair.v1",
    "devices.v1",
    "update.v1",
];

fn default_proxy_mode() -> String {
    "system".to_string()
}

/// 应用持久化配置（统一存放在当前用户 `~/.multigravity/multigravity-desktop.json`，与官方 mgy 保持一致的用户隔离体系）
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AppPreferences {
    pub mgy_path: Option<String>,
    pub custom_data_dir: Option<String>,
    pub auto_start_gateway_on_launch: bool,
    #[serde(default)]
    pub theme_mode: Option<String>,
    /// 界面语言按 BCP 47 存储，system 表示跟随系统。
    #[serde(default)]
    pub language: Option<String>,
    /// 网络代理模式："system"（系统代理，默认）| "direct"（直连）| "custom"（自定义代理）
    #[serde(default = "default_proxy_mode")]
    pub proxy_mode: String,
    #[serde(default)]
    pub custom_proxy_url: Option<String>,
    #[serde(default)]
    pub github_mirror_url: Option<String>,
}

impl Default for AppPreferences {
    fn default() -> Self {
        Self {
            mgy_path: None,
            custom_data_dir: None,
            auto_start_gateway_on_launch: false,
            theme_mode: None,
            language: None,
            proxy_mode: default_proxy_mode(),
            custom_proxy_url: None,
            github_mirror_url: None,
        }
    }
}

/// Rust 侧持有的未落盘草稿与失败原因（跨窗口重开与页签切换恢复）
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct StagedSettingsView {
    pub env_patch: Option<EnvSettingsPatch>,
    pub prefs: Option<AppPreferences>,
    pub env_error: Option<String>,
    pub prefs_error: Option<String>,
    pub quit_blocked: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LogEntry {
    pub seq: u64,
    pub timestamp: String,
    pub stream: String, // "stdout" | "stderr" | "desktop"
    pub level: String,  // "info" | "warn" | "error"
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EndpointInfo {
    #[serde(rename = "type")]
    pub endpoint_type: String,
    pub url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LanAddressInfo {
    pub interface_name: String,
    pub ip: String,
    pub url: String,
    pub is_virtual: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GatewayOverview {
    pub mgy_path: String,
    pub mgy_found: bool,
    pub mgy_version: String,
    pub install_source: String,
    pub capabilities: Vec<String>,
    pub v1_ready: bool,
    /// "running_managed" | "running_external" | "stopped"
    pub ownership: String,
    pub managed_pid: Option<u32>,
    pub gateway_online: bool,
    pub control_endpoint_unavailable: bool,
    pub running_version: String,
    pub gateway_id: String,
    pub gateway_name: String,
    pub e2ee_enabled: bool,
    pub listen_host: String,
    pub effective_bind_host: String,
    pub listen_port: u16,
    pub workbench_url: String,
    pub upstream_state: String,
    pub upstream_version: String,
    pub upstream_port: u16,
    pub upstream_reason: String,
    pub endpoints: Vec<EndpointInfo>,
    pub lan_addresses: Vec<LanAddressInfo>,
    pub paired_device_count: Option<usize>,
    pub trust_lan: bool,
    pub saved_trust_lan: bool,
    pub lan_trust_source: String,
    pub trust_lan_pending_restart: bool,
    pub config_pending_restart: bool,
    pub data_dir: String,
    pub env_path: String,
    pub service_installed: bool,
    pub service_running: bool,
    pub service_backend: String,
    pub service_name: String,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PairingSessionInfo {
    pub code: String,
    pub uri: String,
    pub expires_at: String,
    pub expires_in_seconds: u64,
    pub session_id: Option<String>,
    pub endpoints: Vec<EndpointInfo>,
    pub supports_wait: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PairedDeviceSummary {
    pub device_id: String,
    pub device_name: String,
    pub platform: String,
    pub paired_at: String,
    pub e2ee_ready: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PairWaitResult {
    /// "paired" | "expired" | "timeout" | "failed" | "gateway_offline" | "cancelled"
    pub status: String,
    pub device: Option<PairedDeviceSummary>,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PairedDeviceView {
    pub id: String,
    pub name: String,
    pub platform: String,
    pub created_at: String,
    pub last_seen_at: String,
    pub last_seen_ip: String,
    pub e2ee_ready: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DevicesListView {
    /// "online" | "offline"
    pub source: String,
    pub devices: Vec<PairedDeviceView>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServiceUninstallView {
    pub backend: String,
    pub name: String,
    pub removed: bool,
    pub was_installed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateCheckView {
    pub check_id: u64,
    pub current_version: String,
    pub latest_version: String,
    pub tag: String,
    pub release_tag: String,
    pub channel: String,
    pub up_to_date: bool,
    pub update_available: bool,
    pub install_source: String,
    pub upgrade_command: String,
    pub release_url: String,
    pub target_path: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RevokeDeviceFailure {
    pub device_id: String,
    pub error: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RevokeDevicesResult {
    pub revoked_count: usize,
    pub failed: Vec<RevokeDeviceFailure>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateApplyView {
    pub updated: bool,
    pub up_to_date: bool,
    pub current_version: String,
    pub latest_version: String,
    pub checksum_verified: bool,
    pub install_source: String,
    pub upgrade_command: String,
    pub gateway_running: bool,
    pub running_version: String,
    pub service_installed: bool,
    pub restart_required: bool,
    pub target_path: String,
    pub error_code: Option<String>,
    pub message: String,
}

#[derive(Debug, Clone)]
struct CliJsonError {
    code: String,
    message: String,
    retry_after_seconds: Option<u64>,
    details: Option<Value>,
}

#[derive(Debug, Clone)]
enum BinaryProbeOutcome {
    V1 {
        version: String,
        install_source: String,
        capabilities: Vec<String>,
    },
    Legacy {
        version: String,
        install_source: String,
    },
    Failed(String),
}

#[derive(Debug, Clone)]
struct CachedBinaryMeta {
    path: PathBuf,
    canonical_path: PathBuf,
    data_dir: PathBuf,
    file_len: u64,
    modified: Option<SystemTime>,
    outcome: BinaryProbeOutcome,
}

#[derive(Debug, Clone)]
struct CachedServiceState {
    data_dir: PathBuf,
    installed: bool,
    running: bool,
    backend: String,
    name: String,
}

/// 不可变的文件系统身份快照（记录规范路径、大小、修改时间，以及 Unix 的 dev/ino 或 Windows 的卷序列号与文件 ID）
#[derive(Debug, Clone, PartialEq, Eq)]
struct FileIdentity {
    canonical_path: PathBuf,
    file_len: u64,
    modified: Option<SystemTime>,
    #[cfg(unix)]
    dev: u64,
    #[cfg(unix)]
    ino: u64,
    #[cfg(windows)]
    volume_serial: u32,
    #[cfg(windows)]
    file_index: u64,
}

#[derive(Debug, Clone)]
struct CheckedUpdateSnapshot {
    check_id: u64,
    identity: FileIdentity,
}

impl FileIdentity {
    fn of_concrete(concrete_path: &Path) -> Option<Self> {
        let meta = fs::metadata(concrete_path).ok()?;
        if !meta.is_file() {
            return None;
        }
        #[cfg(unix)]
        let (dev, ino) = {
            use std::os::unix::fs::MetadataExt;
            (meta.dev(), meta.ino())
        };
        #[cfg(windows)]
        let (volume_serial, file_index) = windows_file_volume_and_index(concrete_path)?;
        Some(Self {
            canonical_path: concrete_path.to_path_buf(),
            file_len: meta.len(),
            modified: meta.modified().ok(),
            #[cfg(unix)]
            dev,
            #[cfg(unix)]
            ino,
            #[cfg(windows)]
            volume_serial,
            #[cfg(windows)]
            file_index,
        })
    }

    /// 跨路径比对底层物理文件身份与元数据（用于校验 Windows `.old` 备份与更新前原程序是否为同一文件）
    fn matches_same_file_contents(&self, other: &Self) -> bool {
        #[cfg(unix)]
        if self.dev != other.dev || self.ino != other.ino {
            return false;
        }
        #[cfg(windows)]
        if self.volume_serial != other.volume_serial || self.file_index != other.file_index {
            return false;
        }
        self.file_len == other.file_len && self.modified == other.modified
    }

    fn matches(&self, other: &Self) -> bool {
        same_canonical_path(&self.canonical_path, &other.canonical_path)
            && self.matches_same_file_contents(other)
    }
}

#[cfg(windows)]
fn windows_file_volume_and_index(path: &Path) -> Option<(u32, u64)> {
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION, FILE_SHARE_DELETE, FILE_SHARE_READ,
        FILE_SHARE_WRITE,
    };

    let file = fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        .open(path)
        .ok()?;
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    let ok = unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) };
    if ok == 0 {
        return None;
    }
    let idx = ((info.nFileIndexHigh as u64) << 32) | (info.nFileIndexLow as u64);
    Some((info.dwVolumeSerialNumber, idx))
}

struct ManagedProcess {
    child: Child,
    pid: u32,
    /// 启动时解析固化的真实可执行文件路径（不随后续符号链接重定向漂移）
    mgy_bin: PathBuf,
    mgy_identity: Option<FileIdentity>,
    data_dir: PathBuf,
    bound_host: String,
    launched_trust_lan: bool,
    launched_config_rev: u64,
    supports_stop_v1: bool,
    #[cfg(windows)]
    _job: WinJobGuard,
    #[cfg(target_os = "macos")]
    _mac_guard: MacParentGuard,
}

enum ManagedSlot {
    Idle,
    Running(ManagedProcess),
    /// 停机中状态：分别提供取消慢速停机助手与硬杀升级通道，确保并发 Quit 可在 Unix 上先发 SIGTERM 优雅关闭再按预算升级
    Stopping {
        child: Arc<Mutex<Option<Child>>>,
        cancel_stop_helper: Arc<AtomicBool>,
        hard_kill: Arc<AtomicBool>,
        done: Arc<(Mutex<bool>, Condvar)>,
        #[cfg(windows)]
        _job: WinJobGuard,
        #[cfg(target_os = "macos")]
        _mac_guard: MacParentGuard,
    },
}

struct LogStore {
    next_seq: u64,
    ring: VecDeque<LogEntry>,
}

pub struct ActivePairWait {
    gen: u64,
    window_session: u64,
    attempt_id: u64,
    cancelled: Arc<AtomicBool>,
    child: Arc<Mutex<Option<Child>>>,
    #[cfg(windows)]
    _job: WinJobGuard,
    #[cfg(target_os = "macos")]
    _mac_guard: MacParentGuard,
}

impl ActivePairWait {
    pub fn terminate_and_reap(self) {
        self.cancelled.store(true, Ordering::SeqCst);
        if let Ok(mut guard) = self.child.lock() {
            if let Some(mut c) = guard.take() {
                terminate_and_reap_child(&mut c);
            }
        }
    }
}

struct ActivePairCreate {
    id: u64,
    window_session: u64,
    attempt_id: u64,
    cancelled: Arc<AtomicBool>,
}

struct ActivePairCreateGuard<'a> {
    state: &'a Mutex<PairWaitState>,
    id: u64,
}

impl Drop for ActivePairCreateGuard<'_> {
    fn drop(&mut self) {
        let mut pw = self.state.lock().unwrap();
        pw.active_creates.retain(|item| item.id != self.id);
    }
}

struct PairWaitState {
    active_window_session: u64,
    gen: u64,
    cancelled_up_to_attempt: u64,
    next_create_id: u64,
    active_creates: Vec<ActivePairCreate>,
    active: Option<ActivePairWait>,
}

struct ActiveUpdateOp {
    cancel: Arc<AtomicBool>,
    done: Arc<(Mutex<bool>, Condvar)>,
    target_bin: PathBuf,
    orig_identity: Option<FileIdentity>,
}

struct ActiveUpdateGuard<'a> {
    slot: &'a Mutex<Option<ActiveUpdateOp>>,
    done: Arc<(Mutex<bool>, Condvar)>,
}

impl Drop for ActiveUpdateGuard<'_> {
    fn drop(&mut self) {
        *self.slot.lock().unwrap() = None;
        let (lock, cvar) = &*self.done;
        let mut finished = lock.lock().unwrap();
        *finished = true;
        cvar.notify_all();
    }
}

struct QuitPrepareWaiter {
    req_id: u64,
    done: Arc<(Mutex<bool>, Condvar)>,
}

#[derive(Default)]
struct StagedSettingsState {
    env_patch: EnvSettingsPatch,
    prefs: Option<AppPreferences>,
    env_error: Option<String>,
    prefs_error: Option<String>,
    last_env_window_session: u64,
    last_env_stage_gen: u64,
    last_prefs_window_session: u64,
    last_prefs_stage_gen: u64,
    last_env_write_session: u64,
    last_env_write_gen: u64,
    last_prefs_write_session: u64,
    last_prefs_write_gen: u64,
    frozen_for_quit: bool,
}

struct FlagResetGuard<'a>(&'a AtomicBool);
impl Drop for FlagResetGuard<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

#[cfg(windows)]
struct WinJobGuard(windows_sys::Win32::Foundation::HANDLE);

#[cfg(windows)]
unsafe impl Send for WinJobGuard {}

#[cfg(windows)]
impl Drop for WinJobGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                windows_sys::Win32::Foundation::CloseHandle(self.0);
            }
        }
    }
}

/// 将受管子进程绑定到 Windows Job Object，保证桌面端异常崩溃时不会遗留孤儿 mgy.exe；任一步失败均返回错误码
#[cfg(windows)]
fn attach_kill_on_close_job(child: &Child) -> Result<WinJobGuard, String> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::{CloseHandle, GetLastError};
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
        SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };

    unsafe {
        let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if job.is_null() {
            return Err(format!("CreateJobObjectW 失败 (Win32 error {})", GetLastError()));
        }
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let ok = SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            &info as *const _ as *const _,
            std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        );
        if ok == 0 {
            let err = GetLastError();
            CloseHandle(job);
            return Err(format!("SetInformationJobObject 失败 (Win32 error {err})"));
        }
        let proc_handle = child.as_raw_handle() as windows_sys::Win32::Foundation::HANDLE;
        if AssignProcessToJobObject(job, proc_handle) == 0 {
            let err = GetLastError();
            CloseHandle(job);
            return Err(format!("AssignProcessToJobObject 失败 (Win32 error {err})"));
        }
        Ok(WinJobGuard(job))
    }
}

#[cfg(unix)]
fn send_unix_sigterm_to_child(child: &Child) {
    let cid = child.id();
    if cid > 0 && cid <= i32::MAX as u32 {
        unsafe {
            let _ = libc::kill(cid as i32, libc::SIGTERM);
        }
    }
}

#[cfg(unix)]
fn kill_unix_process_group(pid: u32) {
    if pid > 0 && pid <= i32::MAX as u32 {
        unsafe {
            let _ = libc::killpg(pid as i32, libc::SIGKILL);
        }
    }
}

fn terminate_and_reap_child(child: &mut Child) {
    #[cfg(unix)]
    kill_unix_process_group(child.id());
    let _ = child.kill();
    let _ = child.wait();
}

/// 优雅终止并回收子进程：Unix 下先发 SIGTERM 等待有限宽限时间，超时后再强杀进程组
fn graceful_terminate_and_reap_child(child: &mut Child, grace: Duration) {
    #[cfg(unix)]
    {
        send_unix_sigterm_to_child(child);
        let deadline = Instant::now() + grace;
        while Instant::now() < deadline {
            if matches!(child.try_wait(), Ok(Some(_)) | Err(_)) {
                return;
            }
            thread::sleep(Duration::from_millis(30));
        }
    }
    #[cfg(not(unix))]
    let _ = grace;
    terminate_and_reap_child(child);
}

/// macOS 强杀防孤儿监护句柄：父进程持有管道写端，一旦桌面端崩溃或被强杀，内核自动关闭写端触发监护进程终止并回收子网关
#[cfg(target_os = "macos")]
struct MacParentGuard {
    _write_fd: std::os::unix::io::OwnedFd,
}

#[cfg(target_os = "macos")]
fn spawn_with_macos_parent_guard(cmd: Command) -> std::io::Result<(Child, MacParentGuard)> {
    use std::os::unix::io::{AsRawFd, FromRawFd, OwnedFd};

    let mut fds = [0i32; 2];
    if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    let read_fd = unsafe { OwnedFd::from_raw_fd(fds[0]) };
    let write_fd = unsafe { OwnedFd::from_raw_fd(fds[1]) };
    unsafe {
        libc::fcntl(read_fd.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC);
        libc::fcntl(write_fd.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC);
    }

    let mut sup = Command::new("/bin/sh");
    sup.arg("-c").arg(
        r#"trap 'kill -TERM "$child" 2>/dev/null; wait "$child" 2>/dev/null; kill "$watcher" 2>/dev/null; exit 143' TERM INT
"$@" 3<&- &
child=$!
( IFS= read -r _ <&3; kill -TERM "$child" 2>/dev/null; sleep 1; kill -KILL "$child" 2>/dev/null ) >/dev/null 2>&1 &
watcher=$!
exec 3<&-
wait "$child"
rc=$?
kill "$watcher" 2>/dev/null
wait "$watcher" 2>/dev/null
exit "$rc""#,
    );
    sup.arg("mgy-supervisor");
    sup.arg(cmd.get_program());
    for a in cmd.get_args() {
        sup.arg(a);
    }
    for (k, v) in cmd.get_envs() {
        match v {
            Some(val) => {
                sup.env(k, val);
            }
            None => {
                sup.env_remove(k);
            }
        }
    }
    if let Some(dir) = cmd.get_current_dir() {
        sup.current_dir(dir);
    }
    sup.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let raw_read = read_fd.as_raw_fd();
    unsafe {
        sup.pre_exec(move || {
            if libc::setpgid(0, 0) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            if raw_read != 3 && libc::dup2(raw_read, 3) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            let flags = libc::fcntl(3, libc::F_GETFD);
            if flags < 0 || libc::fcntl(3, libc::F_SETFD, flags & !libc::FD_CLOEXEC) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }

    let child = sup.spawn()?;
    drop(read_fd);
    Ok((child, MacParentGuard { _write_fd: write_fd }))
}

/// Linux 内核级父进程死亡信号保护：必须由与应用同生命周期的常驻线程执行 spawn，避免短命线程退出时提前触发 PR_SET_PDEATHSIG
#[cfg(target_os = "linux")]
fn spawn_with_linux_pdeathsig(cmd: Command) -> std::io::Result<Child> {
    use std::sync::OnceLock;

    type SpawnReq = (Command, mpsc::Sender<std::io::Result<Child>>);
    static SPAWNER: OnceLock<mpsc::Sender<SpawnReq>> = OnceLock::new();

    let tx = SPAWNER.get_or_init(|| {
        let (req_tx, req_rx) = mpsc::channel::<SpawnReq>();
        let _ = thread::Builder::new()
            .name("mgy-linux-spawner".to_string())
            .spawn(move || {
                let parent_pid = unsafe { libc::getpid() };
                for (mut c, reply_tx) in req_rx {
                    unsafe {
                        c.pre_exec(move || {
                            let _ = libc::setpgid(0, 0);
                            if libc::prctl(
                                libc::PR_SET_PDEATHSIG,
                                libc::SIGTERM as libc::c_long,
                                0 as libc::c_long,
                                0 as libc::c_long,
                                0 as libc::c_long,
                            ) != 0
                            {
                                return Err(std::io::Error::last_os_error());
                            }
                            if libc::getppid() != parent_pid {
                                libc::raise(libc::SIGTERM);
                            }
                            Ok(())
                        });
                    }
                    let _ = reply_tx.send(c.spawn());
                }
            });
        req_tx
    });

    let (reply_tx, reply_rx) = mpsc::channel();
    tx.send((cmd, reply_tx)).map_err(|_| {
        std::io::Error::new(
            std::io::ErrorKind::BrokenPipe,
            "Linux 常驻进程拉起线程已停止",
        )
    })?;
    reply_rx.recv().map_err(|_| {
        std::io::Error::new(
            std::io::ErrorKind::BrokenPipe,
            "等待 Linux 子进程创建结果失败",
        )
    })?
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdoptedPrefsSnapshot {
    pub prefs: AppPreferences,
    pub window_session: u64,
    pub write_gen: u64,
    pub stage_gen: u64,
}

pub struct GatewayManager {
    prefs: Mutex<AppPreferences>,
    /// 串行化启停、重启、接管、服务卸载与应用更新，避免并发竞态拉起双实例或覆盖句柄
    lifecycle: Mutex<()>,
    /// 串行化设置保存与退出冻结落盘，确保退出期间不会有新写入被漏掉
    settings_io_lock: Mutex<()>,
    shutting_down: AtomicBool,
    updating_binary: AtomicBool,
    installing_mgy: AtomicBool,
    updating_mgy: AtomicBool,
    desktop_upgrade_reserved: AtomicBool,
    theme_save_seq: AtomicU64,
    language_save_seq: AtomicU64,
    env_config_rev: AtomicU64,
    managed: Mutex<ManagedSlot>,
    active_update: Mutex<Option<ActiveUpdateOp>>,
    update_check_seq: AtomicU64,
    checked_update: Mutex<Option<CheckedUpdateSnapshot>>,
    last_adopted_prefs: Mutex<Option<AdoptedPrefsSnapshot>>,
    window_session_counter: AtomicU64,
    quit_prepare_counter: AtomicU64,
    quit_prepare_waiter: Mutex<Option<QuitPrepareWaiter>>,
    pair_wait: Mutex<PairWaitState>,
    binary_meta_cache: Mutex<Option<CachedBinaryMeta>>,
    last_service_state: Mutex<Option<CachedServiceState>>,
    last_overview: Mutex<Option<GatewayOverview>>,
    staged: Mutex<StagedSettingsState>,
    quit_blocked_notice: AtomicBool,
    log_store: Arc<Mutex<LogStore>>,
}

impl GatewayManager {
    pub fn new() -> Self {
        let prefs = load_app_preferences();
        Self {
            prefs: Mutex::new(prefs),
            lifecycle: Mutex::new(()),
            settings_io_lock: Mutex::new(()),
            shutting_down: AtomicBool::new(false),
            updating_binary: AtomicBool::new(false),
            installing_mgy: AtomicBool::new(false),
            updating_mgy: AtomicBool::new(false),
            desktop_upgrade_reserved: AtomicBool::new(false),
            theme_save_seq: AtomicU64::new(0),
            language_save_seq: AtomicU64::new(0),
            env_config_rev: AtomicU64::new(0),
            managed: Mutex::new(ManagedSlot::Idle),
            active_update: Mutex::new(None),
            update_check_seq: AtomicU64::new(0),
            checked_update: Mutex::new(None),
            last_adopted_prefs: Mutex::new(None),
            window_session_counter: AtomicU64::new(0),
            quit_prepare_counter: AtomicU64::new(0),
            quit_prepare_waiter: Mutex::new(None),
            pair_wait: Mutex::new(PairWaitState {
                active_window_session: 0,
                gen: 1,
                cancelled_up_to_attempt: 0,
                next_create_id: 1,
                active_creates: Vec::new(),
                active: None,
            }),
            binary_meta_cache: Mutex::new(None),
            last_service_state: Mutex::new(None),
            last_overview: Mutex::new(None),
            staged: Mutex::new(StagedSettingsState::default()),
            quit_blocked_notice: AtomicBool::new(false),
            log_store: Arc::new(Mutex::new(LogStore {
                next_seq: 1,
                ring: VecDeque::with_capacity(MAX_LOG_LINES),
            })),
        }
    }

    pub fn open_window_session(&self) -> u64 {
        let (id, detached) = self.rotate_document_session();
        if let Some(old) = detached {
            thread::spawn(move || old.terminate_and_reap());
        }
        id
    }

    /// 每次文档初始化（含同窗口 WebView 重载）分配全新会话 ID，重置配对取消高水位与暂存/写入代际，并分离旧文档配对子进程
    pub fn rotate_document_session(&self) -> (u64, Option<ActivePairWait>) {
        let id = self.window_session_counter.fetch_add(1, Ordering::SeqCst) + 1;
        let detached = {
            let mut pw = self.pair_wait.lock().unwrap();
            pw.active_window_session = id;
            pw.cancelled_up_to_attempt = 0;
            pw.gen = pw.gen.saturating_add(1);
            for create in &pw.active_creates {
                create.cancelled.store(true, Ordering::SeqCst);
            }
            pw.active.take()
        };
        {
            let mut st = self.staged.lock().unwrap();
            st.last_env_window_session = id;
            st.last_env_stage_gen = 0;
            st.last_prefs_window_session = id;
            st.last_prefs_stage_gen = 0;
            st.last_env_write_session = id;
            st.last_env_write_gen = 0;
            st.last_prefs_write_session = id;
            st.last_prefs_write_gen = 0;
        }
        (id, detached)
    }

    pub fn current_window_session(&self) -> u64 {
        self.pair_wait.lock().unwrap().active_window_session
    }

    /// 为每一次退出尝试（包括仅托盘常驻退出）分配全局唯一非零请求 ID
    pub fn next_quit_req_id(&self) -> u64 {
        self.quit_prepare_counter.fetch_add(1, Ordering::SeqCst) + 1
    }

    /// 以指定请求 ID 注册退出前前端草稿准备握手等待器
    pub fn begin_quit_prepare_with_id(&self, req_id: u64) -> Arc<(Mutex<bool>, Condvar)> {
        let done = Arc::new((Mutex::new(false), Condvar::new()));
        *self.quit_prepare_waiter.lock().unwrap() = Some(QuitPrepareWaiter {
            req_id,
            done: Arc::clone(&done),
        });
        done
    }

    pub fn ack_quit_prepare(&self, req_id: u64) {
        let waiter = {
            let mut guard = self.quit_prepare_waiter.lock().unwrap();
            if guard.as_ref().is_some_and(|w| w.req_id == req_id) {
                guard.take()
            } else {
                None
            }
        };
        if let Some(w) = waiter {
            let (lock, cvar) = &*w.done;
            let mut ready = lock.lock().unwrap();
            *ready = true;
            cvar.notify_all();
        }
    }

    pub fn clear_quit_prepare(&self, req_id: u64) {
        let mut guard = self.quit_prepare_waiter.lock().unwrap();
        if guard.as_ref().is_some_and(|w| w.req_id == req_id) {
            *guard = None;
        }
    }

    /// 主窗口销毁时在主线程同步作废当前窗口会话并分离在途配对子进程，后台线程仅回收已分离句柄、绝不误伤新窗口
    pub fn on_main_window_destroyed(&self) -> Option<ActivePairWait> {
        let mut pw = self.pair_wait.lock().unwrap();
        pw.active_window_session = 0;
        pw.cancelled_up_to_attempt = 0;
        pw.gen = pw.gen.saturating_add(1);
        for create in &pw.active_creates {
            create.cancelled.store(true, Ordering::SeqCst);
        }
        pw.active.take()
    }

    pub fn mark_env_config_saved(&self) {
        self.env_config_rev.fetch_add(1, Ordering::SeqCst);
    }

    pub fn stage_pending_env(
        &self,
        window_session: u64,
        stage_gen: u64,
        patch: Option<EnvSettingsPatch>,
    ) -> Result<(), String> {
        let mut st = self.staged.lock().unwrap();
        if st.frozen_for_quit {
            return Err("应用正在退出，已暂停保存设置。".to_string());
        }
        let active_ws = self.current_window_session();
        if window_session == 0 || active_ws == 0 || window_session != active_ws {
            return Err("当前窗口会话已过期，暂存请求已拒绝。".to_string());
        }
        if window_session == st.last_env_window_session && stage_gen < st.last_env_stage_gen {
            return Err("暂存请求代际过期，已拒绝覆盖最新草稿。".to_string());
        }
        st.last_env_window_session = window_session;
        st.last_env_stage_gen = stage_gen;
        match patch {
            Some(p) if !p.is_empty() => st.env_patch = p,
            _ => {
                st.env_patch = EnvSettingsPatch::default();
                st.env_error = None;
            }
        }
        Ok(())
    }

    pub fn stage_pending_prefs(
        &self,
        window_session: u64,
        stage_gen: u64,
        prefs: Option<AppPreferences>,
    ) -> Result<(), String> {
        let mut st = self.staged.lock().unwrap();
        if st.frozen_for_quit {
            return Err("应用正在退出，已暂停保存设置。".to_string());
        }
        let active_ws = self.current_window_session();
        if window_session == 0 || active_ws == 0 || window_session != active_ws {
            return Err("当前窗口会话已过期，暂存请求已拒绝。".to_string());
        }
        if window_session == st.last_prefs_window_session && stage_gen < st.last_prefs_stage_gen {
            return Err("暂存请求代际过期，已拒绝覆盖最新草稿。".to_string());
        }
        st.last_prefs_window_session = window_session;
        st.last_prefs_stage_gen = stage_gen;
        if prefs.is_none() {
            st.prefs_error = None;
        }
        st.prefs = prefs;
        Ok(())
    }

    pub fn save_env_settings_checked(
        &self,
        window_session: u64,
        write_gen: u64,
        patch: &EnvSettingsPatch,
    ) -> Result<EnvSettings, String> {
        let _io = self.settings_io_lock.lock().unwrap();
        {
            let mut st = self.staged.lock().unwrap();
            if st.frozen_for_quit {
                return Err("应用正在退出，已暂停保存设置。".to_string());
            }
            let active_ws = self.current_window_session();
            if window_session == 0 || active_ws == 0 || window_session != active_ws {
                return Err("当前窗口会话已过期，保存请求已拒绝。".to_string());
            }
            if write_gen == 0
                || (window_session == st.last_env_write_session
                    && write_gen <= st.last_env_write_gen)
            {
                return Err("保存请求代际过期，已拒绝覆盖更新的配置。".to_string());
            }
            st.last_env_write_session = window_session;
            st.last_env_write_gen = write_gen;
        }
        let dir = match self.active_data_dir_strict() {
            Ok(d) => d,
            Err(err) => {
                self.record_failed_env(patch, &err);
                return Err(err);
            }
        };
        match save_env_settings(&dir, patch) {
            Ok(saved) => {
                self.mark_env_config_saved();
                self.acknowledge_saved_env(patch);
                Ok(saved)
            }
            Err(err) => {
                self.record_failed_env(patch, &err);
                Err(err)
            }
        }
    }

    pub fn save_app_preferences_checked(
        &self,
        window_session: u64,
        write_gen: u64,
        prefs: AppPreferences,
    ) -> Result<AppPreferences, String> {
        let _io = self.settings_io_lock.lock().unwrap();
        {
            let mut st = self.staged.lock().unwrap();
            if st.frozen_for_quit {
                return Err("应用正在退出，已暂停保存设置。".to_string());
            }
            let active_ws = self.current_window_session();
            if window_session == 0 || active_ws == 0 || window_session != active_ws {
                return Err("当前窗口会话已过期，保存请求已拒绝。".to_string());
            }
            if write_gen == 0
                || (window_session == st.last_prefs_write_session
                    && write_gen <= st.last_prefs_write_gen)
            {
                return Err("保存请求代际过期，已拒绝覆盖更新的偏好配置。".to_string());
            }
            st.last_prefs_write_session = window_session;
            st.last_prefs_write_gen = write_gen;
        }
        let raw_prefs = prefs.clone();
        match self.update_preferences(prefs) {
            Ok(saved) => {
                self.acknowledge_saved_prefs(&raw_prefs, &saved);
                Ok(saved)
            }
            Err(err) => {
                self.record_failed_prefs(&raw_prefs, &err);
                Err(err)
            }
        }
    }

    fn acknowledge_saved_env(&self, persisted: &EnvSettingsPatch) {
        let mut st = self.staged.lock().unwrap();
        st.env_patch.clear_persisted(persisted);
        if st.env_patch.is_empty() {
            st.env_error = None;
        }
    }

    fn record_failed_env(&self, failed_patch: &EnvSettingsPatch, err: &str) {
        let mut st = self.staged.lock().unwrap();
        // 仅补充尚未被更新草稿覆盖的字段，避免旧失败覆盖新输入
        let mut merged = failed_patch.clone();
        merged.merge_from(&st.env_patch);
        st.env_patch = merged;
        st.env_error = Some(err.to_string());
    }

    fn acknowledge_saved_prefs(&self, saved_raw: &AppPreferences, saved_norm: &AppPreferences) {
        let mut st = self.staged.lock().unwrap();
        if let Some(cur) = st.prefs.as_ref() {
            let cur_norm = normalize_preferences(cur.clone()).ok();
            if cur == saved_raw || cur == saved_norm || cur_norm.as_ref() == Some(saved_norm) {
                st.prefs = None;
                st.prefs_error = None;
            }
        }
    }

    fn record_failed_prefs(&self, failed_prefs: &AppPreferences, err: &str) {
        let mut st = self.staged.lock().unwrap();
        if st.prefs.is_none() {
            st.prefs = Some(failed_prefs.clone());
        }
        st.prefs_error = Some(err.to_string());
    }

    pub fn has_staged_settings(&self) -> bool {
        let st = self.staged.lock().unwrap();
        !st.env_patch.is_empty() || st.prefs.is_some()
    }

    pub fn discard_staged_settings(
        &self,
        window_session: u64,
        env_gen: u64,
        prefs_gen: u64,
    ) -> Result<(), String> {
        let _io = self.settings_io_lock.lock().unwrap();
        let mut st = self.staged.lock().unwrap();
        if st.frozen_for_quit {
            return Err("应用正在退出，暂时无法放弃草稿。".to_string());
        }
        let active_ws = self.current_window_session();
        if window_session == 0 || active_ws == 0 || window_session != active_ws {
            return Err("当前窗口会话已过期，无法放弃草稿。".to_string());
        }
        if window_session == st.last_env_window_session && env_gen < st.last_env_stage_gen {
            return Err("放弃草稿请求已过期（.env 草稿已有更新），已拒绝覆盖最新草稿。".to_string());
        }
        if window_session == st.last_prefs_window_session && prefs_gen < st.last_prefs_stage_gen {
            return Err("放弃草稿请求已过期（偏好草稿已有更新），已拒绝覆盖最新草稿。".to_string());
        }
        st.last_env_window_session = window_session;
        st.last_env_stage_gen = env_gen;
        st.last_prefs_window_session = window_session;
        st.last_prefs_stage_gen = prefs_gen;
        st.env_patch = EnvSettingsPatch::default();
        st.prefs = None;
        st.env_error = None;
        st.prefs_error = None;
        self.quit_blocked_notice.store(false, Ordering::SeqCst);
        Ok(())
    }

    pub fn mark_quit_blocked_notice(&self, blocked: bool) {
        self.quit_blocked_notice.store(blocked, Ordering::SeqCst);
    }

    pub fn get_staged_settings(&self) -> StagedSettingsView {
        let st = self.staged.lock().unwrap();
        let env_patch = if st.env_patch.is_empty() {
            None
        } else {
            Some(st.env_patch.clone())
        };
        let prefs = st.prefs.clone();
        let env_error = st.env_error.clone();
        let prefs_error = st.prefs_error.clone();
        drop(st);
        let quit_blocked = self.quit_blocked_notice.swap(false, Ordering::SeqCst);
        StagedSettingsView {
            env_patch,
            prefs,
            env_error,
            prefs_error,
            quit_blocked,
        }
    }

    /// 退出前先冻结后续设置变更再同步落盘全部暂存草稿：失败时自动解冻并保留草稿供用户修复，成功时保持冻结防止停机期间新编辑丢失
    pub fn freeze_and_flush_staged_settings(&self, app: Option<&AppHandle>) -> Result<(), String> {
        let _io = self.settings_io_lock.lock().unwrap();
        {
            self.staged.lock().unwrap().frozen_for_quit = true;
        }
        let res = self.flush_staged_settings_locked(app);
        if res.is_err() {
            self.staged.lock().unwrap().frozen_for_quit = false;
        }
        res
    }

    /// 桌面端自更新在落盘后若发生可回滚错误（例如拉起新版失败），解冻暂存设置区以便用户继续正常使用
    pub fn unfreeze_staged_settings_after_rollback(&self) {
        let _io = self.settings_io_lock.lock().unwrap();
        self.staged.lock().unwrap().frozen_for_quit = false;
    }

    /// 退出兜底落盘（不可撤销的 RunEvent::Exit 路径调用）
    pub fn flush_staged_settings(&self, app: Option<&AppHandle>) -> Result<(), String> {
        let _io = self.settings_io_lock.lock().unwrap();
        self.staged.lock().unwrap().frozen_for_quit = true;
        self.flush_staged_settings_locked(app)
    }

    fn flush_staged_settings_locked(&self, app: Option<&AppHandle>) -> Result<(), String> {
        let mut errors: Vec<String> = Vec::new();

        let prefs_snapshot = self.staged.lock().unwrap().prefs.clone();
        if let Some(prefs) = prefs_snapshot {
            match self.update_preferences(prefs.clone()) {
                Ok(saved) => {
                    self.acknowledge_saved_prefs(&prefs, &saved);
                }
                Err(err) => {
                    self.staged.lock().unwrap().prefs_error = Some(err.clone());
                    self.push_log(app, "desktop", &format!("退出落盘桌面端偏好失败：{err}"));
                    errors.push(format!("桌面端偏好保存失败：{err}"));
                }
            }
        }

        let env_snapshot = self.staged.lock().unwrap().env_patch.clone();
        if !env_snapshot.is_empty() {
            match self
                .active_data_dir_strict()
                .and_then(|dir| save_env_settings(&dir, &env_snapshot))
            {
                Ok(_) => {
                    self.mark_env_config_saved();
                    self.acknowledge_saved_env(&env_snapshot);
                }
                Err(err) => {
                    self.staged.lock().unwrap().env_error = Some(err.clone());
                    self.push_log(app, "desktop", &format!("退出落盘 .env 配置失败：{err}"));
                    errors.push(format!(".env 配置保存失败：{err}"));
                }
            }
        }

        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors.join("；"))
        }
    }

    pub fn begin_shutdown(&self) {
        self.shutting_down.store(true, Ordering::SeqCst);
        self.cancel_pair_wait();
    }

    pub(crate) fn is_shutting_down(&self) -> bool {
        self.shutting_down.load(Ordering::SeqCst)
    }

    pub(crate) fn shutting_down_flag(&self) -> &AtomicBool {
        &self.shutting_down
    }

    pub fn is_installing_mgy(&self) -> bool {
        self.installing_mgy.load(Ordering::SeqCst)
    }

    pub fn is_updating_mgy(&self) -> bool {
        self.updating_mgy.load(Ordering::SeqCst)
    }

    pub fn last_adopted_prefs(&self) -> Option<AdoptedPrefsSnapshot> {
        self.last_adopted_prefs.lock().unwrap().clone()
    }

    fn ensure_not_desktop_upgrading(&self) -> Result<(), String> {
        if self.desktop_upgrade_reserved.load(Ordering::SeqCst) {
            return Err("桌面端正在执行自更新，已暂停网关生命周期操作。".to_string());
        }
        Ok(())
    }

    pub(crate) fn reserve_desktop_upgrade_lifecycle(&self) -> Result<(), String> {
        if self
            .desktop_upgrade_reserved
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return Err("当前已有桌面端更新任务正在占用网关生命周期。".to_string());
        }
        Ok(())
    }

    pub(crate) fn release_desktop_upgrade_lifecycle(&self) {
        self.desktop_upgrade_reserved.store(false, Ordering::SeqCst);
    }

    /// 串行化官方 mgy 首次下载安装，先原子占位拒绝并发重入，再获取生命周期锁与启停/原地更新互斥；
    /// 同时维护权威 `installing_mgy` 状态并通过事件通知重开后的主窗口同步锁定
    pub(crate) fn with_mgy_install_guard<T>(
        &self,
        app: &AppHandle,
        f: impl FnOnce() -> Result<T, String>,
    ) -> Result<T, String> {
        if self
            .updating_binary
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return Err("当前已有 mgy 更新或下载任务在进行，请稍候。".to_string());
        }
        self.installing_mgy.store(true, Ordering::SeqCst);
        let _ = app.emit("mgy-ops-changed", ());
        struct ResetFlags<'a> {
            updating: &'a AtomicBool,
            installing: &'a AtomicBool,
            app: AppHandle,
        }
        impl Drop for ResetFlags<'_> {
            fn drop(&mut self) {
                self.installing.store(false, Ordering::SeqCst);
                self.updating.store(false, Ordering::SeqCst);
                let _ = self.app.emit("mgy-ops-changed", ());
            }
        }
        let _reset = ResetFlags {
            updating: &self.updating_binary,
            installing: &self.installing_mgy,
            app: app.clone(),
        };

        let _life = self.lifecycle.lock().unwrap();
        self.ensure_not_shutting_down()?;
        self.ensure_not_desktop_upgrading()?;
        if self.poll_managed_pid().is_some() {
            return Err("当前受管 mgy 网关正在运行，请先停止网关后再重新下载。".to_string());
        }
        f()
    }

    /// 桌面端自更新前在生命周期锁内捕获当前真实运行中的受管网关可执行文件与数据目录，并优雅停止，供失败回滚原样恢复
    pub(crate) fn stop_managed_for_desktop_upgrade(
        &self,
        app: &AppHandle,
    ) -> Result<Option<(PathBuf, PathBuf)>, String> {
        let _life = self.lifecycle.lock().unwrap();
        let running_target = {
            let mut guard = self.managed.lock().unwrap();
            let mut exited = false;
            let res = match &mut *guard {
                ManagedSlot::Running(proc) => match proc.child.try_wait() {
                    Ok(Some(_)) | Err(_) => {
                        exited = true;
                        None
                    }
                    Ok(None) => Some((proc.mgy_bin.clone(), proc.data_dir.clone())),
                },
                ManagedSlot::Idle | ManagedSlot::Stopping { .. } => None,
            };
            if exited {
                *guard = ManagedSlot::Idle;
            }
            res
        };
        self.stop_managed_locked(Some(app))?;
        Ok(running_target)
    }

    /// 桌面端自更新回滚时按原先精确的 `(mgy_bin, data_dir)` 恢复受管网关，并核验确实运行了目标可执行文件
    pub(crate) fn restore_managed_after_desktop_upgrade_rollback(
        &self,
        app: &AppHandle,
        target: (&Path, &Path),
    ) -> Result<(), String> {
        let _life = self.lifecycle.lock().unwrap();
        let expected_bin = canonicalize_binary_path(target.0);
        let expected_dir = absolutize_path(target.1.to_path_buf());
        if self.poll_managed_pid().is_some() {
            let matches_expected = {
                let guard = self.managed.lock().unwrap();
                matches!(
                    &*guard,
                    ManagedSlot::Running(proc)
                        if same_canonical_path(&proc.mgy_bin, &expected_bin)
                            && same_canonical_path(&proc.data_dir, &expected_dir)
                )
            };
            if matches_expected {
                return Ok(());
            }
            return Err("受管网关已被其他实例占用，无法按原目标恢复。".to_string());
        }
        self.start_managed_with_target_locked(app, Some(target))
            .map(|_| ())
    }

    /// 验证新下载的 mgy 可执行文件可用并读取其版本号
    pub(crate) fn verify_downloaded_mgy(&self, bin: &Path) -> Result<String, String> {
        let data_dir = self.active_data_dir();
        match self.probe_binary_meta_uncached(bin, &data_dir) {
            BinaryProbeOutcome::V1 { version, .. } if !version.trim().is_empty() => Ok(version),
            BinaryProbeOutcome::Legacy { version, .. } if !version.trim().is_empty() => Ok(version),
            BinaryProbeOutcome::Failed(err) => {
                Err(format!("已下载的 mgy 无法正常执行校验：{err}"))
            }
            _ => Err("已下载的 mgy 未返回有效版本号。".to_string()),
        }
    }

    /// 在开始下载官方 mgy 前预检即将合并的暂存非路径偏好字段，避免耗尽下载后再在接管配置阶段因非法字段触发回滚
    pub(crate) fn preflight_adopt_downloaded_mgy_path(
        &self,
        installed_path: &Path,
    ) -> Result<(), String> {
        let _io = self.settings_io_lock.lock().unwrap();
        let live_prefs = self.prefs.lock().unwrap().clone();
        let staged_prefs = self.staged.lock().unwrap().prefs.clone();
        let mut next = live_prefs.clone();
        if let Some(staged_p) = staged_prefs {
            next.auto_start_gateway_on_launch = staged_p.auto_start_gateway_on_launch;
            next.custom_data_dir = staged_p.custom_data_dir;
            next.proxy_mode = staged_p.proxy_mode;
            next.custom_proxy_url = staged_p.custom_proxy_url;
            next.github_mirror_url = staged_p.github_mirror_url;
        }
        next.theme_mode = live_prefs.theme_mode;
        next.language = live_prefs.language;
        // 仅预检非路径字段合法性；mgy_path 即将被新下载的官方程序替换
        let _ = installed_path;
        next.mgy_path = None;
        normalize_preferences(next)?;
        Ok(())
    }

    /// 将下载完成的官方 mgy 接入当前配置：保留用户尚未落盘的非路径偏好变更与当前实时主题，
    /// 清空旧暂存并推进代际，记录权威接管快照并广播事件供重开后的主窗口同步代际。
    pub(crate) fn adopt_downloaded_mgy_path(
        &self,
        app: &AppHandle,
        installed_path: &Path,
    ) -> Result<AdoptedPrefsSnapshot, String> {
        let _io = self.settings_io_lock.lock().unwrap();
        let canonical_installed = canonicalize_binary_path(installed_path);
        let auto_hit = discover_mgy_binary()
            .map(|p| canonicalize_binary_path(&p))
            .map(|p| same_canonical_path(&p, &canonical_installed))
            .unwrap_or(false);

        let live_prefs = self.prefs.lock().unwrap().clone();
        let staged_prefs = self.staged.lock().unwrap().prefs.clone();
        let mut next = live_prefs.clone();
        if let Some(staged_p) = staged_prefs {
            next.auto_start_gateway_on_launch = staged_p.auto_start_gateway_on_launch;
            next.custom_data_dir = staged_p.custom_data_dir;
            next.proxy_mode = staged_p.proxy_mode;
            next.custom_proxy_url = staged_p.custom_proxy_url;
            next.github_mirror_url = staged_p.github_mirror_url;
        }
        next.theme_mode = live_prefs.theme_mode;
        next.language = live_prefs.language;
        next.mgy_path = if auto_hit {
            None
        } else {
            Some(installed_path.to_string_lossy().to_string())
        };
        let normalized = normalize_preferences(next)?;
        self.save_preferences(&normalized)?;
        *self.prefs.lock().unwrap() = normalized.clone();
        let active_ws = self.current_window_session();
        let (write_gen, stage_gen) = {
            let mut st = self.staged.lock().unwrap();
            st.prefs = None;
            st.prefs_error = None;
            st.last_prefs_window_session = active_ws;
            st.last_prefs_write_session = active_ws;
            st.last_prefs_stage_gen = st.last_prefs_stage_gen.saturating_add(1);
            st.last_prefs_write_gen = st.last_prefs_write_gen.saturating_add(1);
            (st.last_prefs_write_gen, st.last_prefs_stage_gen)
        };
        let snapshot = AdoptedPrefsSnapshot {
            prefs: normalized,
            window_session: active_ws,
            write_gen,
            stage_gen,
        };
        *self.last_adopted_prefs.lock().unwrap() = Some(snapshot.clone());
        *self.binary_meta_cache.lock().unwrap() = None;
        *self.checked_update.lock().unwrap() = None;
        let _ = app.emit("mgy-prefs-adopted", &snapshot);
        Ok(snapshot)
    }

    /// 分配单调主题写入序号（在进入阻塞池前调用，确保连续切换主题时最终落盘严格按用户操作顺序收敛）
    pub fn next_theme_save_seq(&self) -> u64 {
        self.theme_save_seq.fetch_add(1, Ordering::SeqCst) + 1
    }

    /// 独立持久化外观主题到偏好文件，供异步命令在后台线程执行，避免阻塞主 UI 事件循环
    pub fn set_theme_mode_sequenced(&self, mode: &str, seq: u64) -> Result<String, String> {
        let normalized_mode = match mode.trim() {
            "system" => "system",
            "light" => "light",
            "dark" => "dark",
            other => return Err(format!("不支持的主题模式：{other}")),
        };
        let _io = self.settings_io_lock.lock().unwrap();
        if seq < self.theme_save_seq.load(Ordering::SeqCst) {
            return Ok(self
                .prefs
                .lock()
                .unwrap()
                .theme_mode
                .clone()
                .unwrap_or_else(|| normalized_mode.to_string()));
        }
        let mut next = self.prefs.lock().unwrap().clone();
        next.theme_mode = Some(normalized_mode.to_string());
        let normalized = normalize_preferences(next)?;
        self.save_preferences(&normalized)?;
        *self.prefs.lock().unwrap() = normalized;
        if let Some(staged_prefs) = self.staged.lock().unwrap().prefs.as_mut() {
            staged_prefs.theme_mode = Some(normalized_mode.to_string());
        }
        Ok(normalized_mode.to_string())
    }

    /// 分配单调语言写入序号（确保连续切换界面语言时最终落盘严格按用户操作顺序收敛）
    pub fn next_language_save_seq(&self) -> u64 {
        self.language_save_seq.fetch_add(1, Ordering::SeqCst) + 1
    }

    pub fn current_language_save_seq(&self) -> u64 {
        self.language_save_seq.load(Ordering::SeqCst)
    }

    /// 独立持久化界面语言偏好到配置文件，供异步命令在后台线程执行
    pub fn set_language_mode_sequenced(
        &self,
        mode: &str,
        seq: u64,
        interactive: bool,
    ) -> Result<String, String> {
        let normalized_mode = normalize_language_mode(mode)
            .ok_or_else(|| format!("不支持的语言模式：{mode}"))?;
        let _io = self.settings_io_lock.lock().unwrap();
        if seq < self.language_save_seq.load(Ordering::SeqCst) {
            return Ok(self
                .prefs
                .lock()
                .unwrap()
                .language
                .clone()
                .unwrap_or_else(|| normalized_mode.to_string()));
        }
        let mut next = self.prefs.lock().unwrap().clone();
        // 自动同步只在全新安装时建立偏好。已有配置可能来自旧版或暂时无法读取。
        if next.language.as_deref() == Some(normalized_mode)
            || (!interactive && app_prefs_path().try_exists().unwrap_or(true))
        {
            return Ok(normalized_mode.to_string());
        }
        if self.staged.lock().unwrap().frozen_for_quit {
            return Err("退出期间无法保存语言设置".to_string());
        }
        next.language = Some(normalized_mode.to_string());
        let normalized = normalize_preferences(next)?;
        self.save_preferences(&normalized)?;
        *self.prefs.lock().unwrap() = normalized;
        if let Some(staged_prefs) = self.staged.lock().unwrap().prefs.as_mut() {
            staged_prefs.language = Some(normalized_mode.to_string());
        }
        Ok(normalized_mode.to_string())
    }

    fn ensure_not_shutting_down(&self) -> Result<(), String> {
        if self.shutting_down.load(Ordering::SeqCst) {
            return Err("应用正在退出，已取消当前网关操作。".to_string());
        }
        Ok(())
    }

    // 调用方持有 settings_io_lock，内存中仍是本次修改之前的偏好。
    fn save_preferences(&self, next: &AppPreferences) -> Result<(), String> {
        let previous = self.get_preferences();
        save_preferences_at(&app_prefs_path(), &previous, next)
    }

    pub fn get_preferences(&self) -> AppPreferences {
        self.prefs.lock().unwrap().clone()
    }

    pub fn network_config(&self) -> crate::updater::NetworkConfig {
        let p = self.prefs.lock().unwrap();
        crate::updater::NetworkConfig {
            proxy_mode: p.proxy_mode.clone(),
            custom_proxy_url: p.custom_proxy_url.clone(),
            github_mirror_url: p.github_mirror_url.clone(),
        }
    }

    pub fn update_preferences(&self, mut next: AppPreferences) -> Result<AppPreferences, String> {
        // 主题与界面语言统一由各自专用命令权威写入，普通设置保存与退出落盘一律保留当前实时值
        {
            let cur = self.prefs.lock().unwrap();
            next.theme_mode = cur.theme_mode.clone();
            next.language = cur.language.clone();
        }
        let normalized = normalize_preferences(next)?;
        self.save_preferences(&normalized)?;
        let mgy_path_changed = {
            let mut guard = self.prefs.lock().unwrap();
            let changed = guard.mgy_path != normalized.mgy_path;
            *guard = normalized.clone();
            changed
        };
        *self.binary_meta_cache.lock().unwrap() = None;
        if mgy_path_changed {
            *self.checked_update.lock().unwrap() = None;
        }
        Ok(normalized)
    }

    pub fn active_data_dir_strict(&self) -> Result<PathBuf, String> {
        let custom = self.prefs.lock().unwrap().custom_data_dir.clone();
        resolve_data_dir_strict(custom.as_deref())
    }

    pub fn active_data_dir(&self) -> PathBuf {
        let custom = self.prefs.lock().unwrap().custom_data_dir.clone();
        resolve_data_dir(custom.as_deref())
    }

    /// 严格解析 mgy 可执行文件绝对路径：显式偏好路径与显式环境变量 MULTIGRAVITY_MGY_PATH 缺失时均立即报错，绝不静默回退到其他安装
    pub fn resolve_mgy_binary_strict(&self) -> Result<PathBuf, String> {
        let configured = self.prefs.lock().unwrap().mgy_path.clone();
        if let Some(p) = configured {
            let trimmed = p.trim();
            if !trimmed.is_empty() {
                let pb = absolutize_path(PathBuf::from(trimmed));
                if pb.is_file() {
                    return Ok(pb);
                }
                return Err(format!(
                    "已配置的 mgy 程序路径不存在或不是有效文件：{}",
                    pb.display()
                ));
            }
        }
        if let Ok(env_bin) = std::env::var("MULTIGRAVITY_MGY_PATH") {
            let trimmed = env_bin.trim();
            if !trimmed.is_empty() {
                let pb = absolutize_path(PathBuf::from(trimmed));
                if pb.is_file() {
                    return Ok(pb);
                }
                return Err(format!(
                    "环境变量 MULTIGRAVITY_MGY_PATH 指定的程序不存在或不是有效文件：{}",
                    pb.display()
                ));
            }
        }
        discover_mgy_binary()
            .map(absolutize_path)
            .ok_or_else(|| "未找到官方 mgy 程序，请在「设置」页面指定路径。".to_string())
    }

    pub fn resolve_mgy_binary(&self) -> Option<PathBuf> {
        self.resolve_mgy_binary_strict().ok()
    }

    pub fn push_log(&self, app: Option<&AppHandle>, stream: &str, raw_line: &str) {
        let cleaned = raw_line.trim_end_matches(&['\r', '\n'][..]);
        if cleaned.is_empty() {
            return;
        }
        // 入队即脱敏，确保实时推送、内存读取和导出日志统一不暴露凭据
        let safe_msg = sanitize_log_line(cleaned);
        let level = infer_log_level(&safe_msg, stream);
        let entry = {
            let mut store = self.log_store.lock().unwrap();
            let seq = store.next_seq;
            store.next_seq += 1;
            let entry = LogEntry {
                seq,
                timestamp: Utc::now().format("%H:%M:%S").to_string(),
                stream: stream.to_string(),
                level,
                message: safe_msg,
            };
            if store.ring.len() >= MAX_LOG_LINES {
                store.ring.pop_front();
            }
            store.ring.push_back(entry.clone());
            entry
        };
        if let Some(handle) = app {
            let _ = handle.emit("mgy-log", &entry);
        }
    }

    pub fn list_logs(&self) -> Vec<LogEntry> {
        self.log_store.lock().unwrap().ring.iter().cloned().collect()
    }

    /// 原子清空日志缓冲并返回已确认的序号截断点，避免清空后前端误删新到达日志
    pub fn clear_logs(&self) -> u64 {
        let mut store = self.log_store.lock().unwrap();
        store.ring.clear();
        store.next_seq
    }

    pub fn export_sanitized_logs(&self) -> String {
        let store = self.log_store.lock().unwrap();
        store
            .ring
            .iter()
            .map(|e| {
                format!(
                    "{} [{}] {}",
                    e.timestamp,
                    e.level.to_uppercase(),
                    sanitize_log_line(&e.message)
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// 清理已退出但尚未回收的受管子进程句柄
    pub(crate) fn poll_managed_pid(&self) -> Option<u32> {
        let mut guard = self.managed.lock().unwrap();
        let mut exited = false;
        let pid = match &mut *guard {
            ManagedSlot::Running(proc) => match proc.child.try_wait() {
                Ok(Some(_)) | Err(_) => {
                    exited = true;
                    None
                }
                Ok(None) => Some(proc.pid),
            },
            ManagedSlot::Idle | ManagedSlot::Stopping { .. } => None,
        };
        if exited {
            *guard = ManagedSlot::Idle;
        }
        pid
    }

    fn is_managed_stopping(&self) -> bool {
        matches!(*self.managed.lock().unwrap(), ManagedSlot::Stopping { .. })
    }

    /// 为指定窗口会话与尝试编号同步预留配对等待票据；若窗口已销毁或该尝试已被取消则返回 None
    pub fn reserve_pair_wait_ticket_for_window(
        &self,
        window_session: u64,
        attempt_id: u64,
    ) -> Result<Option<u64>, String> {
        self.ensure_not_shutting_down()?;
        if window_session == 0 || attempt_id == 0 {
            return Ok(None);
        }
        let mut pw = self.pair_wait.lock().unwrap();
        if pw.active_window_session != window_session || attempt_id <= pw.cancelled_up_to_attempt {
            return Ok(None);
        }
        pw.gen = pw.gen.saturating_add(1);
        Ok(Some(pw.gen))
    }

    /// 按来源窗口会话与尝试编号取消配对创建与配对等待：延迟到达的旧取消请求绝不会误杀新建立的配对流程
    pub fn cancel_pair_wait_scoped(&self, window_session: Option<u64>, attempt_id: Option<u64>) {
        let taken = {
            let mut pw = self.pair_wait.lock().unwrap();
            match (window_session, attempt_id) {
                (Some(ws), Some(aid)) => {
                    if ws == 0 || pw.active_window_session != ws {
                        None
                    } else {
                        pw.cancelled_up_to_attempt = pw.cancelled_up_to_attempt.max(aid);
                        for create in &pw.active_creates {
                            if create.window_session == ws && create.attempt_id <= aid {
                                create.cancelled.store(true, Ordering::SeqCst);
                            }
                        }
                        let should_take = pw
                            .active
                            .as_ref()
                            .is_some_and(|a| a.window_session == ws && a.attempt_id <= aid);
                        if should_take {
                            pw.gen = pw.gen.saturating_add(1);
                            pw.active.take()
                        } else {
                            None
                        }
                    }
                }
                _ => {
                    pw.gen = pw.gen.saturating_add(1);
                    for create in &pw.active_creates {
                        create.cancelled.store(true, Ordering::SeqCst);
                    }
                    pw.active.take()
                }
            }
        };
        if let Some(active) = taken {
            active.terminate_and_reap();
        }
    }

    /// 无条件取消当前正在后台阻塞等待扫码的 `mgy pair --wait-session` 子进程（用于后端停机/更新/退出）
    pub fn cancel_pair_wait(&self) {
        self.cancel_pair_wait_scoped(None, None);
    }

    /// 绕开共享元数据缓存直接执行一次独立的 `mgy version --json` 探测（用于更新校验，防止同长度/同时间戳原地替换命中旧缓存）
    fn probe_binary_meta_uncached(&self, mgy_bin: &Path, data_dir: &Path) -> BinaryProbeOutcome {
        let canonical_path = canonicalize_binary_path(mgy_bin);
        match run_mgy_json(
            mgy_bin,
            &["version"],
            Some(data_dir),
            TIMEOUT_FAST_CLI,
            Some("version"),
        ) {
            Ok(data) => {
                let ver = data
                    .get("version")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let src = data
                    .get("install_source")
                    .and_then(Value::as_str)
                    .unwrap_or("standalone")
                    .to_string();
                let caps = data
                    .get("capabilities")
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(Value::as_str)
                            .map(String::from)
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default();
                BinaryProbeOutcome::V1 {
                    version: ver,
                    install_source: src,
                    capabilities: caps,
                }
            }
            Err(err) if err.code == "non_json_output" || err.code == "legacy_cli" => {
                match run_hidden_command(mgy_bin, &["version"], Some(data_dir), TIMEOUT_FAST_CLI) {
                    Ok(s) => {
                        let ver = s
                            .trim()
                            .strip_prefix("Multigravity (mgy) ")
                            .unwrap_or(s.trim())
                            .to_string();
                        BinaryProbeOutcome::Legacy {
                            version: ver,
                            install_source: detect_install_source_from_path(&canonical_path),
                        }
                    }
                    Err(legacy_err) => BinaryProbeOutcome::Failed(legacy_err),
                }
            }
            Err(err) => BinaryProbeOutcome::Failed(err.message),
        }
    }

    /// 探测 mgy 版本、安装来源与官方 v1 --json 能力列表（携带目标 data_dir 与规范路径上下文并纳入缓存键）
    fn probe_binary_meta(&self, mgy_bin: &Path, data_dir: &Path) -> BinaryProbeOutcome {
        let canonical_path = canonicalize_binary_path(mgy_bin);
        let meta_sig = fs::metadata(&canonical_path)
            .ok()
            .map(|m| (m.len(), m.modified().ok()));

        if let Some((len, modified)) = meta_sig {
            let guard = self.binary_meta_cache.lock().unwrap();
            if let Some(cached) = guard.as_ref() {
                if cached.path == mgy_bin
                    && cached.canonical_path == canonical_path
                    && cached.data_dir == data_dir
                    && cached.file_len == len
                    && cached.modified == modified
                {
                    return cached.outcome.clone();
                }
            }
        }

        let outcome = self.probe_binary_meta_uncached(mgy_bin, data_dir);

        // 仅缓存确定性结果（V1 / Legacy），临时超时或文件占用错误不写入缓存
        if let Some((len, modified)) = meta_sig {
            if !matches!(outcome, BinaryProbeOutcome::Failed(_)) {
                let mut guard = self.binary_meta_cache.lock().unwrap();
                *guard = Some(CachedBinaryMeta {
                    path: mgy_bin.to_path_buf(),
                    canonical_path,
                    data_dir: data_dir.to_path_buf(),
                    file_len: len,
                    modified,
                    outcome: outcome.clone(),
                });
            }
        }

        outcome
    }

    pub fn get_overview(&self, check_service: bool) -> GatewayOverview {
        self.get_overview_with_target(check_service, None)
    }

    fn get_overview_with_target(
        &self,
        check_service: bool,
        target_override: Option<(&Path, &Path)>,
    ) -> GatewayOverview {
        // 正在执行 mgy.exe 替换更新时暂停拉起 status/version 子进程，避免在 Windows 下触发 binary_locked
        if target_override.is_none() && self.updating_binary.load(Ordering::SeqCst) {
            if let Some(cached) = self.last_overview.lock().unwrap().clone() {
                return cached;
            }
        }

        let mut warnings: Vec<String> = Vec::new();
        let (data_dir, data_dir_invalid, mgy_bin, configured_mgy_path) =
            if let Some((ov_bin, ov_dir)) = target_override {
                (
                    absolutize_path(ov_dir.to_path_buf()),
                    false,
                    Some(canonicalize_binary_path(ov_bin)),
                    ov_bin.to_string_lossy().to_string(),
                )
            } else {
                let data_dir_res = self.active_data_dir_strict();
                let invalid = data_dir_res.is_err();
                let dir = match data_dir_res {
                    Ok(dir) => dir,
                    Err(err) => {
                        warnings.push(err);
                        self.active_data_dir()
                    }
                };
                let configured_path = self
                    .prefs
                    .lock()
                    .unwrap()
                    .mgy_path
                    .clone()
                    .unwrap_or_default()
                    .trim()
                    .to_string();
                let bin = match self.resolve_mgy_binary_strict() {
                    Ok(bin) => Some(bin),
                    Err(err) => {
                        if !configured_path.is_empty() {
                            warnings.push(err);
                        }
                        None
                    }
                };
                (dir, invalid, bin, configured_path)
            };
        let effective_cfg = load_effective_launch_config(&data_dir);
        let env_path = resolve_env_path(&data_dir).to_string_lossy().to_string();
        let managed_pid = self.poll_managed_pid();
        let managed_snapshot: Option<(String, bool, u64)> = {
            let guard = self.managed.lock().unwrap();
            match &*guard {
                ManagedSlot::Running(p) => {
                    Some((p.bound_host.clone(), p.launched_trust_lan, p.launched_config_rev))
                }
                ManagedSlot::Idle | ManagedSlot::Stopping { .. } => None,
            }
        };

        let (mgy_path_str, mgy_found, mgy_version, install_source, capabilities, probe_outcome) =
            match &mgy_bin {
                Some(bin) => {
                    let outcome = self.probe_binary_meta(bin, &data_dir);
                    match &outcome {
                        BinaryProbeOutcome::V1 {
                            version,
                            install_source,
                            capabilities,
                        } => (
                            bin.to_string_lossy().to_string(),
                            true,
                            version.clone(),
                            install_source.clone(),
                            capabilities.clone(),
                            Some(outcome),
                        ),
                        BinaryProbeOutcome::Legacy {
                            version,
                            install_source,
                        } => (
                            bin.to_string_lossy().to_string(),
                            true,
                            version.clone(),
                            install_source.clone(),
                            Vec::new(),
                            Some(outcome),
                        ),
                        BinaryProbeOutcome::Failed(reason) => {
                            warnings.push(format!("探测 mgy 版本失败：{reason}"));
                            (
                                bin.to_string_lossy().to_string(),
                                true,
                                String::new(),
                                detect_install_source_from_path(bin),
                                Vec::new(),
                                Some(outcome),
                            )
                        }
                    }
                }
                None => (
                    configured_mgy_path,
                    false,
                    String::new(),
                    "unknown".to_string(),
                    Vec::new(),
                    None,
                ),
            };

        let v1_ready = REQUIRED_V1_CAPS
            .iter()
            .all(|req| capabilities.iter().any(|c| c == req));

        let effective_bind_host = managed_snapshot
            .as_ref()
            .map(|(h, _, _)| h.clone())
            .unwrap_or_else(|| effective_cfg.host.clone());

        let mut overview = GatewayOverview {
            mgy_path: mgy_path_str,
            mgy_found,
            mgy_version,
            install_source,
            capabilities: capabilities.clone(),
            v1_ready,
            ownership: if managed_pid.is_some() {
                "running_managed".to_string()
            } else {
                "stopped".to_string()
            },
            managed_pid,
            gateway_online: false,
            control_endpoint_unavailable: false,
            running_version: String::new(),
            gateway_id: String::new(),
            gateway_name: String::new(),
            e2ee_enabled: false,
            listen_host: "127.0.0.1".to_string(),
            effective_bind_host,
            listen_port: effective_cfg.port,
            workbench_url: format!("http://127.0.0.1:{}/", effective_cfg.port),
            upstream_state: "unknown".to_string(),
            upstream_version: String::new(),
            upstream_port: 0,
            upstream_reason: String::new(),
            endpoints: Vec::new(),
            lan_addresses: Vec::new(),
            paired_device_count: None,
            trust_lan: effective_cfg.trust_lan,
            saved_trust_lan: effective_cfg.trust_lan,
            lan_trust_source: "config".to_string(),
            trust_lan_pending_restart: false,
            config_pending_restart: false,
            data_dir: data_dir.to_string_lossy().to_string(),
            env_path,
            service_installed: false,
            service_running: false,
            service_backend: String::new(),
            service_name: String::new(),
            warnings,
        };

        // 优先走官方 `mgy status --json`（非法 profile 时跳过探测，避免错读默认目录状态）
        if !data_dir_invalid {
            if let Some(bin) = &mgy_bin {
                if has_cap(&capabilities, "status.v1") {
                    let mut args = vec!["status"];
                    if !check_service {
                        args.push("--no-service");
                    }
                    match run_mgy_json(
                        bin,
                        &args,
                        Some(&data_dir),
                        TIMEOUT_FAST_CLI,
                        Some("status"),
                    ) {
                        Ok(d) => {
                            apply_cli_status_json(&mut overview, &d);
                            if check_service {
                                if let Some(svc) = d.get("service").filter(|v| !v.is_null()) {
                                    let cached = CachedServiceState {
                                        data_dir: data_dir.clone(),
                                        installed: svc
                                            .get("installed")
                                            .and_then(Value::as_bool)
                                            .unwrap_or(false),
                                        running: svc
                                            .get("running")
                                            .and_then(Value::as_bool)
                                            .unwrap_or(false),
                                        backend: svc
                                            .get("backend")
                                            .and_then(Value::as_str)
                                            .unwrap_or("")
                                            .to_string(),
                                        name: svc
                                            .get("name")
                                            .and_then(Value::as_str)
                                            .unwrap_or("")
                                            .to_string(),
                                    };
                                    *self.last_service_state.lock().unwrap() = Some(cached);
                                }
                            } else if let Some(cached) =
                                self.last_service_state.lock().unwrap().clone()
                            {
                                if cached.data_dir == data_dir {
                                    overview.service_installed = cached.installed;
                                    overview.service_running = cached.running;
                                    overview.service_backend = cached.backend;
                                    overview.service_name = cached.name;
                                }
                            }
                            if (overview.gateway_online || overview.control_endpoint_unavailable)
                                && managed_pid.is_none()
                            {
                                overview.ownership = "running_external".to_string();
                            }
                            let current_cfg_rev = self.env_config_rev.load(Ordering::SeqCst);
                            if let Some((_, launched_trust, launched_rev)) = &managed_snapshot {
                                // 受管进程以启动时捕获的 TrustLAN 为真实生效策略，若保存配置已变更则标记待重启
                                if overview.lan_trust_source == "config" {
                                    overview.trust_lan = *launched_trust;
                                    overview.lan_trust_source = "runtime".to_string();
                                }
                                overview.trust_lan_pending_restart =
                                    *launched_trust != effective_cfg.trust_lan;
                                overview.config_pending_restart = overview.trust_lan_pending_restart
                                    || *launched_rev < current_cfg_rev;
                            } else if overview.ownership == "running_external"
                                && !overview.control_endpoint_unavailable
                            {
                                // 外部实例须校验 runtime.json 中的实际监听绑定；无法核实时按回环保守收口，避免展示不可达的局域网地址
                                if let Some(rt_host) = read_verified_runtime_bind_host(
                                    &data_dir,
                                    &overview.gateway_id,
                                    overview.listen_port,
                                ) {
                                    overview.effective_bind_host = rt_host;
                                } else {
                                    overview.effective_bind_host = overview.listen_host.clone();
                                }
                            }
                            if is_loopback_listen_host(&overview.effective_bind_host) {
                                overview
                                    .endpoints
                                    .retain(|ep| !ep.endpoint_type.eq_ignore_ascii_case("lan"));
                            }
                            if overview.gateway_online || overview.control_endpoint_unavailable {
                                overview.lan_addresses = collect_lan_addresses(&overview);
                            }
                            *self.last_overview.lock().unwrap() = Some(overview.clone());
                            return overview;
                        }
                        Err(err) => {
                            // 已声明 status.v1 但调用失败时绝不静默回退旧 HTTP 接口，保留明确诊断
                            overview
                                .warnings
                                .push(format_cli_error_message("查询网关状态", &err));
                            *self.last_overview.lock().unwrap() = Some(overview.clone());
                            return overview;
                        }
                    }
                }
            }
        }

        // 仅在确认是旧版 mgy 或未配置二进制且 profile 合法时，才做无凭据回环只读健康探测
        if !data_dir_invalid && !matches!(probe_outcome, Some(BinaryProbeOutcome::Failed(_))) {
            self.populate_overview_via_readonly_loopback(&mut overview);
        }
        if (overview.gateway_online || overview.control_endpoint_unavailable)
            && managed_pid.is_none()
        {
            overview.ownership = "running_external".to_string();
        }
        let current_cfg_rev = self.env_config_rev.load(Ordering::SeqCst);
        if let Some((_, launched_trust, launched_rev)) = &managed_snapshot {
            overview.trust_lan = *launched_trust;
            overview.lan_trust_source = "runtime".to_string();
            overview.trust_lan_pending_restart = *launched_trust != effective_cfg.trust_lan;
            overview.config_pending_restart =
                overview.trust_lan_pending_restart || *launched_rev < current_cfg_rev;
        } else if overview.ownership == "running_external" && !overview.control_endpoint_unavailable
        {
            overview.effective_bind_host = overview.listen_host.clone();
        }
        if is_loopback_listen_host(&overview.effective_bind_host) {
            overview
                .endpoints
                .retain(|ep| !ep.endpoint_type.eq_ignore_ascii_case("lan"));
        }
        if overview.gateway_online || overview.control_endpoint_unavailable {
            overview.lan_addresses = collect_lan_addresses(&overview);
        }
        *self.last_overview.lock().unwrap() = Some(overview.clone());
        overview
    }

    /// 旧版 mgy 兼容只读探测：只读无凭据的 `/api/v1/version` 与 `/healthz`，绝不向未认证端口发送 admin_token
    fn populate_overview_via_readonly_loopback(&self, overview: &mut GatewayOverview) {
        let port = overview.listen_port;
        let candidates = ["127.0.0.1", "[::1]"];
        let agent = ureq::AgentBuilder::new()
            .timeout(Duration::from_millis(1800))
            .build();

        for host in candidates {
            let base = format!("http://{host}:{port}");
            let ver_ok = agent
                .get(&format!("{base}/api/v1/version"))
                .call()
                .ok()
                .and_then(|r| r.into_json::<Value>().ok())
                .map(|v| {
                    v.get("app_name")
                        .and_then(Value::as_str)
                        .map(|s| s.eq_ignore_ascii_case("Multigravity"))
                        .unwrap_or(false)
                })
                .unwrap_or(false);
            if !ver_ok {
                continue;
            }
            if let Ok(resp) = agent.get(&format!("{base}/healthz")).call() {
                if let Ok(hj) = resp.into_json::<Value>() {
                    if hj.get("status").and_then(Value::as_str) == Some("ok") {
                        overview.gateway_online = true;
                        overview.running_version = hj
                            .get("version")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string();
                        overview.e2ee_enabled =
                            hj.get("e2ee").and_then(Value::as_bool).unwrap_or(false);
                        overview.listen_host = host.to_string();
                        overview.workbench_url = format!("{base}/");
                        break;
                    }
                }
            }
        }
    }

    /// 以无黑框受管子进程拉起官方 `mgy run -qr=false`
    pub fn start_managed(&self, app: &AppHandle) -> Result<GatewayOverview, String> {
        self.ensure_not_shutting_down()?;
        self.ensure_not_desktop_upgrading()?;
        let _life = self.lifecycle.lock().unwrap();
        self.ensure_not_shutting_down()?;
        self.ensure_not_desktop_upgrading()?;
        self.start_managed_locked(app)
    }

    fn start_managed_locked(&self, app: &AppHandle) -> Result<GatewayOverview, String> {
        self.start_managed_with_target_locked(app, None)
    }

    fn start_managed_with_target_locked(
        &self,
        app: &AppHandle,
        target_override: Option<(&Path, &Path)>,
    ) -> Result<GatewayOverview, String> {
        self.ensure_not_shutting_down()?;
        if self.poll_managed_pid().is_some() {
            return Ok(self.get_overview(false));
        }

        if target_override.is_none() {
            let current = self.get_overview(true);
            if current.ownership == "running_external" {
                return Err(
                    "检测到本机已有外部 mgy 实例正在运行，请先点击「停止外部实例并托管」后再启动。"
                        .to_string(),
                );
            }
        }

        let (raw_mgy_bin, data_dir) = match target_override {
            Some((bin, dir)) => (bin.to_path_buf(), dir.to_path_buf()),
            None => (self.resolve_mgy_binary_strict()?, self.active_data_dir_strict()?),
        };
        // 启动时即固化真实可执行文件路径与文件系统身份，防止后续符号链接重定向或替换导致更新/恢复误判运行身份
        let mgy_bin = canonicalize_binary_path(&raw_mgy_bin);
        let mgy_identity = FileIdentity::of_concrete(&mgy_bin);
        let (supports_data_dir_flag, supports_stop_v1) =
            match self.probe_binary_meta(&mgy_bin, &data_dir) {
                BinaryProbeOutcome::V1 { capabilities, .. } => (
                    has_cap(&capabilities, "envelope.v1"),
                    has_cap(&capabilities, "stop.v1"),
                ),
                _ => (false, false),
            };

        let mut cmd = Command::new(&mgy_bin);
        cmd.arg("run").arg("-qr=false");
        // 旧版 mgy（如 v1.3.3）的 run 子命令未注册 --data-dir，仅在确认支持 envelope.v1 时追加
        if supports_data_dir_flag {
            cmd.arg("--data-dir").arg(&data_dir);
        }
        cmd.env("MULTIGRAVITY_DATA_DIR", &data_dir)
            .env("MGY_DISABLE_REMOTE_UPDATE", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some(explicit_env) = resolve_explicit_env_override() {
            cmd.env("MULTIGRAVITY_ENV", explicit_env);
        }

        // 保持与桌面端和 CLI 探测完全一致的工作目录，确保 MULTIGRAVITY_LOAD_CWD_ENV=1 等配置语义一致
        let launch_cfg = load_effective_launch_config(&data_dir);
        if let Some(ref log_level) = launch_cfg.log_level {
            // 上游 mgy 在加载 .env 之前即初始化日志级别，需在进程环境中显式传入按优先级解析后的 MULTIGRAVITY_LOG_LEVEL
            cmd.env("MULTIGRAVITY_LOG_LEVEL", log_level);
        }
        let bound_host = launch_cfg.host;
        let launched_trust_lan = launch_cfg.trust_lan;
        let launched_config_rev = self.env_config_rev.load(Ordering::SeqCst);

        self.ensure_not_shutting_down()?;

        #[cfg(windows)]
        {
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        #[cfg(target_os = "linux")]
        let mut child = spawn_with_linux_pdeathsig(cmd)
            .map_err(|e| format!("启动 mgy 失败: {e}"))?;
        #[cfg(target_os = "macos")]
        let (mut child, mac_guard) = spawn_with_macos_parent_guard(cmd)
            .map_err(|e| format!("启动 mgy 失败: {e}"))?;
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("启动 mgy 失败: {e}"))?;
        let pid = child.id();

        if self.shutting_down.load(Ordering::SeqCst) {
            graceful_terminate_and_reap_child(&mut child, Duration::from_millis(800));
            return Err("应用正在退出，已中止拉起受管网关。".to_string());
        }

        #[cfg(windows)]
        let job = match attach_kill_on_close_job(&child) {
            Ok(j) => j,
            Err(err) => {
                terminate_and_reap_child(&mut child);
                return Err(format!("绑定受管进程保护失败，已终止子进程：{err}"));
            }
        };

        let stdout = child.stdout.take();
        let stderr = child.stderr.take();

        {
            let mut guard = self.managed.lock().unwrap();
            *guard = ManagedSlot::Running(ManagedProcess {
                child,
                pid,
                mgy_bin: mgy_bin.clone(),
                mgy_identity,
                data_dir: data_dir.clone(),
                bound_host,
                launched_trust_lan,
                launched_config_rev,
                supports_stop_v1,
                #[cfg(windows)]
                _job: job,
                #[cfg(target_os = "macos")]
                _mac_guard: mac_guard,
            });
        }

        self.push_log(
            Some(app),
            "desktop",
            &format!("已启动受管 mgy 进程 (PID {pid})，路径: {}", mgy_bin.display()),
        );

        if let Some(out) = stdout {
            let log_store = Arc::clone(&self.log_store);
            let handle = app.clone();
            thread::spawn(move || pump_pipe(out, "stdout", log_store, handle));
        }
        if let Some(err) = stderr {
            let log_store = Arc::clone(&self.log_store);
            let handle = app.clone();
            thread::spawn(move || pump_pipe(err, "stderr", log_store, handle));
        }

        for _ in 0..20 {
            thread::sleep(Duration::from_millis(300));
            if self.shutting_down.load(Ordering::SeqCst) {
                // 进程已登记到 self.managed，直接返回释放 lifecycle 锁，交由统一退出协调器按剩余预算先发 SIGTERM 优雅停机
                return Err("应用正在退出，已交由退出流程优雅停止受管网关。".to_string());
            }
            if self.poll_managed_pid().is_none() {
                return Err(
                    "mgy 进程启动后意外退出，请查看「实时日志」排查端口冲突或配置错误。"
                        .to_string(),
                );
            }
            let st = self.get_overview_with_target(false, target_override);
            if st.gateway_online || st.control_endpoint_unavailable {
                return Ok(st);
            }
        }

        Err("受管 mgy 进程已启动，但在超时时间内未通过本地状态探活，请查看「实时日志」确认监听端口与配置。".to_string())
    }

    /// 优雅停止当前受管子进程：保留共享停机槽位直至子进程真正回收，绝不误停外部用户自己启动的网关
    pub fn stop_managed(&self, app: Option<&AppHandle>) -> Result<(), String> {
        self.ensure_not_desktop_upgrading()?;
        let _life = self.lifecycle.lock().unwrap();
        self.ensure_not_desktop_upgrading()?;
        self.stop_managed_locked(app)
    }

    /// 取消正在执行中的更新辅助进程并等待其在截止时间内回收；Windows 下如更新中途被强停导致主程序停留在 .old，立即核验并恢复原程序并记录诊断
    fn cancel_active_update_and_wait(&self, app: Option<&AppHandle>, deadline: Instant) {
        let active = {
            let guard = self.active_update.lock().unwrap();
            guard.as_ref().map(|op| {
                (
                    Arc::clone(&op.cancel),
                    Arc::clone(&op.done),
                    op.target_bin.clone(),
                    op.orig_identity.clone(),
                )
            })
        };
        if let Some((cancel, done, target_bin, orig_identity)) = active {
            cancel.store(true, Ordering::SeqCst);
            let remaining = deadline.saturating_duration_since(Instant::now());
            if !remaining.is_zero() {
                let (lock, cvar) = &*done;
                let g = lock.lock().unwrap();
                let _ = cvar.wait_timeout_while(g, remaining, |finished| !*finished);
            }
            #[cfg(windows)]
            if let Some(orig) = orig_identity.as_ref() {
                match recover_interrupted_windows_binary(&target_bin, orig) {
                    WindowsBinaryRecovery::TargetPresent => {}
                    WindowsBinaryRecovery::Recovered => {
                        self.push_log(
                            app,
                            "desktop",
                            &format!(
                                "退出清理：检测到更新中断导致 {} 缺失，已校验并从 .old 备份恢复原程序",
                                target_bin.display()
                            ),
                        );
                    }
                    WindowsBinaryRecovery::Failed(reason) => {
                        self.push_log(
                            app,
                            "desktop",
                            &format!(
                                "退出清理：更新中断导致 {} 缺失且自动恢复 .old 失败：{reason}",
                                target_bin.display()
                            ),
                        );
                    }
                }
            }
            #[cfg(not(windows))]
            let _ = (app, &target_bin, &orig_identity);
        }
    }

    /// 退出路径专用限时停机：先协同取消并回收在途更新器，再受同一绝对截止时间约束停止并回收受管网关
    pub fn stop_managed_for_shutdown(&self, app: Option<&AppHandle>, deadline: Instant) {
        self.begin_shutdown();
        self.cancel_active_update_and_wait(app, deadline);
        let lock_deadline = (Instant::now() + Duration::from_millis(1000)).min(deadline);

        let acquired_life = loop {
            if self.is_managed_stopping() {
                self.escalate_managed_for_shutdown(app, deadline, false);
                return;
            }
            match self.lifecycle.try_lock() {
                Ok(guard) => break Some(guard),
                Err(_) if Instant::now() < lock_deadline => {
                    thread::sleep(Duration::from_millis(40));
                }
                Err(_) => break None,
            }
        };

        if let Some(_life) = acquired_life {
            let _ = self.stop_managed_locked_with_deadline(
                app,
                deadline,
                Duration::from_secs(3),
                Duration::from_millis(1000),
            );
        } else {
            self.escalate_managed_for_shutdown(app, deadline, false);
        }
    }

    /// 绕过 lifecycle 锁直接升级终结/回收当前受管子进程（覆盖 Running 与并发 Stopping 两种状态）
    pub fn force_kill_managed_child(&self, app: Option<&AppHandle>) {
        let deadline = Instant::now() + Duration::from_secs(3);
        self.cancel_active_update_and_wait(app, deadline);
        self.escalate_managed_for_shutdown(app, deadline, true);
    }

    fn escalate_managed_for_shutdown(
        &self,
        app: Option<&AppHandle>,
        deadline: Instant,
        hard_immediate: bool,
    ) {
        enum Action {
            None,
            KillDirect(ManagedProcess),
            EscalateStopping {
                child: Arc<Mutex<Option<Child>>>,
                cancel_stop_helper: Arc<AtomicBool>,
                hard_kill: Arc<AtomicBool>,
                done: Arc<(Mutex<bool>, Condvar)>,
            },
        }

        let action = {
            let mut guard = self.managed.lock().unwrap();
            match std::mem::replace(&mut *guard, ManagedSlot::Idle) {
                ManagedSlot::Idle => Action::None,
                ManagedSlot::Running(proc) => Action::KillDirect(proc),
                ManagedSlot::Stopping {
                    child,
                    cancel_stop_helper,
                    hard_kill,
                    done,
                    #[cfg(windows)]
                    _job,
                    #[cfg(target_os = "macos")]
                    _mac_guard,
                } => {
                    let child_clone = Arc::clone(&child);
                    let cancel_clone = Arc::clone(&cancel_stop_helper);
                    let hard_clone = Arc::clone(&hard_kill);
                    let done_clone = Arc::clone(&done);
                    *guard = ManagedSlot::Stopping {
                        child,
                        cancel_stop_helper,
                        hard_kill,
                        done,
                        #[cfg(windows)]
                        _job,
                        #[cfg(target_os = "macos")]
                        _mac_guard,
                    };
                    Action::EscalateStopping {
                        child: child_clone,
                        cancel_stop_helper: cancel_clone,
                        hard_kill: hard_clone,
                        done: done_clone,
                    }
                }
            }
        };

        match action {
            Action::None => {}
            Action::KillDirect(mut proc) => {
                let pid = proc.pid;
                #[cfg(unix)]
                if !hard_immediate {
                    send_unix_sigterm_to_child(&proc.child);
                    let grace_until = (Instant::now() + Duration::from_millis(1200))
                        .min(deadline.checked_sub(Duration::from_millis(400)).unwrap_or(deadline));
                    let mut exited = false;
                    while Instant::now() < grace_until {
                        if matches!(proc.child.try_wait(), Ok(Some(_)) | Err(_)) {
                            exited = true;
                            break;
                        }
                        thread::sleep(Duration::from_millis(40));
                    }
                    if exited {
                        self.push_log(
                            app,
                            "desktop",
                            &format!("退出清理：受管 mgy 进程已优雅停止 (PID {pid})"),
                        );
                        return;
                    }
                }
                terminate_and_reap_child(&mut proc.child);
                self.push_log(app, "desktop", &format!("退出清理：已终止受管 mgy 进程 (PID {pid})"));
            }
            Action::EscalateStopping {
                child,
                cancel_stop_helper,
                hard_kill,
                done,
            } => {
                // 先取消慢速停机助手，Unix 下发送 SIGTERM 并在剩余退出预算内等待优雅退出，超时后再升级为强杀
                cancel_stop_helper.store(true, Ordering::SeqCst);
                if !hard_immediate {
                    #[cfg(unix)]
                    if let Ok(ch_guard) = child.lock() {
                        if let Some(c) = ch_guard.as_ref() {
                            send_unix_sigterm_to_child(c);
                        }
                    }
                    let grace_until = deadline
                        .checked_sub(Duration::from_millis(500))
                        .unwrap_or(deadline);
                    let grace_wait = grace_until.saturating_duration_since(Instant::now());
                    if !grace_wait.is_zero() {
                        let (lock, cvar) = &*done;
                        let g = lock.lock().unwrap();
                        let (res_g, _) = cvar
                            .wait_timeout_while(g, grace_wait, |finished| !*finished)
                            .unwrap();
                        if *res_g {
                            return;
                        }
                    }
                }
                hard_kill.store(true, Ordering::SeqCst);
                if let Ok(mut ch_guard) = child.lock() {
                    if let Some(c) = ch_guard.as_mut() {
                        #[cfg(unix)]
                        kill_unix_process_group(c.id());
                        let _ = c.kill();
                    }
                }
                let remaining = deadline.saturating_duration_since(Instant::now());
                if !remaining.is_zero() {
                    let (lock, cvar) = &*done;
                    let g = lock.lock().unwrap();
                    let _ = cvar.wait_timeout_while(g, remaining, |finished| !*finished);
                }
            }
        }
    }

    fn stop_managed_locked(&self, app: Option<&AppHandle>) -> Result<(), String> {
        let deadline = Instant::now() + TIMEOUT_CONTROL_CLI + Duration::from_secs(4);
        self.stop_managed_locked_with_deadline(app, deadline, TIMEOUT_CONTROL_CLI, Duration::from_secs(3))
    }

    fn stop_managed_locked_with_deadline(
        &self,
        app: Option<&AppHandle>,
        deadline: Instant,
        max_cli_timeout: Duration,
        max_grace_wait: Duration,
    ) -> Result<(), String> {
        self.cancel_pair_wait();

        // 原子将 Running 切换为 Stopping 槽位，由当前线程作为唯一 wait/reap 持有者，同时保留并发退出升级通道
        let stopping_ctx = {
            let mut guard = self.managed.lock().unwrap();
            match std::mem::replace(&mut *guard, ManagedSlot::Idle) {
                ManagedSlot::Idle => None,
                ManagedSlot::Stopping {
                    child,
                    cancel_stop_helper,
                    hard_kill,
                    done,
                    #[cfg(windows)]
                    _job,
                    #[cfg(target_os = "macos")]
                    _mac_guard,
                } => {
                    let done_clone = Arc::clone(&done);
                    *guard = ManagedSlot::Stopping {
                        child,
                        cancel_stop_helper,
                        hard_kill,
                        done,
                        #[cfg(windows)]
                        _job,
                        #[cfg(target_os = "macos")]
                        _mac_guard,
                    };
                    drop(guard);
                    let remaining = deadline.saturating_duration_since(Instant::now());
                    if !remaining.is_zero() {
                        let (lock, cvar) = &*done_clone;
                        let g = lock.lock().unwrap();
                        let _ = cvar.wait_timeout_while(g, remaining, |finished| !*finished);
                    }
                    return Ok(());
                }
                ManagedSlot::Running(mut proc) => {
                    if matches!(proc.child.try_wait(), Ok(Some(_)) | Err(_)) {
                        None
                    } else {
                        let child_arc = Arc::new(Mutex::new(Some(proc.child)));
                        let cancel_stop_helper = Arc::new(AtomicBool::new(false));
                        let hard_kill = Arc::new(AtomicBool::new(false));
                        let done = Arc::new((Mutex::new(false), Condvar::new()));
                        *guard = ManagedSlot::Stopping {
                            child: Arc::clone(&child_arc),
                            cancel_stop_helper: Arc::clone(&cancel_stop_helper),
                            hard_kill: Arc::clone(&hard_kill),
                            done: Arc::clone(&done),
                            #[cfg(windows)]
                            _job: proc._job,
                            #[cfg(target_os = "macos")]
                            _mac_guard: proc._mac_guard,
                        };
                        Some((
                            proc.pid,
                            proc.mgy_bin,
                            proc.data_dir,
                            proc.supports_stop_v1,
                            child_arc,
                            cancel_stop_helper,
                            hard_kill,
                            done,
                        ))
                    }
                }
            }
        };

        let Some((
            pid,
            mgy_bin,
            data_dir,
            supports_stop_v1,
            child_arc,
            cancel_stop_helper,
            hard_kill,
            done,
        )) = stopping_ctx
        else {
            return Ok(());
        };

        // 复用启动时缓存的 stop.v1 能力，并传入可中断标志，确保并发 Quit 升级时立刻终止并回收 stop 辅助子进程
        let mut cli_stop_succeeded = false;
        if supports_stop_v1
            && !cancel_stop_helper.load(Ordering::SeqCst)
            && !hard_kill.load(Ordering::SeqCst)
        {
            let remaining = deadline.saturating_duration_since(Instant::now());
            let cli_timeout = remaining
                .checked_sub(Duration::from_millis(1200))
                .unwrap_or(Duration::ZERO)
                .min(max_cli_timeout);
            if !cli_timeout.is_zero() {
                match run_mgy_json_cancellable(
                    &mgy_bin,
                    &["stop", "--no-service"],
                    Some(&data_dir),
                    cli_timeout,
                    Some("stop"),
                    Some(cancel_stop_helper.as_ref()),
                ) {
                    Ok(data) => {
                        // 仅当上游明确返回 stopped:true 时才认为命令行停机已生效；
                        // 若网关刚拉起尚未拿到实例锁，上游可能返回 already_stopped:true / stopped:false，此时须继续走 SIGTERM 优雅停机
                        cli_stop_succeeded = data
                            .get("stopped")
                            .and_then(Value::as_bool)
                            .unwrap_or(false);
                    }
                    Err(err) => {
                        if err.code != "cancelled" {
                            self.push_log(
                                app,
                                "desktop",
                                &format!("优雅停机返回提示 ({}): {}", err.code, err.message),
                            );
                        }
                    }
                }
            }
        }

        // Unix 下若命令行停机失败、未执行、上游报告未实际停机或被并发退出中止，且子进程仍存活，先发 SIGTERM 优雅关闭其受管 CLI，超时后再升级 SIGKILL
        #[cfg(unix)]
        if !cli_stop_succeeded && !hard_kill.load(Ordering::SeqCst) {
            if let Ok(mut ch_guard) = child_arc.lock() {
                if let Some(c) = ch_guard.as_mut() {
                    match c.try_wait() {
                        Ok(Some(_)) => {
                            *ch_guard = None;
                        }
                        Ok(None) => {
                            send_unix_sigterm_to_child(c);
                        }
                        Err(_) => {}
                    }
                }
            }
        }
        #[cfg(not(unix))]
        let _ = cli_stop_succeeded;

        let mut exited = false;
        let grace_deadline = (Instant::now() + max_grace_wait).min(deadline);
        loop {
            if let Ok(mut ch_guard) = child_arc.lock() {
                if let Some(c) = ch_guard.as_mut() {
                    if matches!(c.try_wait(), Ok(Some(_))) {
                        *ch_guard = None;
                        exited = true;
                        break;
                    }
                } else {
                    exited = true;
                    break;
                }
            }
            if hard_kill.load(Ordering::SeqCst) || Instant::now() >= grace_deadline {
                break;
            }
            thread::sleep(Duration::from_millis(50));
        }

        if !exited {
            let taken = child_arc.lock().unwrap().take();
            if let Some(mut c) = taken {
                terminate_and_reap_child(&mut c);
            }
        }

        // 先释放停机槽位，再广播完成信号，保证唤醒后的并发 Quit 看到完全干净的状态
        *self.managed.lock().unwrap() = ManagedSlot::Idle;
        {
            let (lock, cvar) = &*done;
            let mut finished = lock.lock().unwrap();
            *finished = true;
            cvar.notify_all();
        }
        self.push_log(app, "desktop", &format!("已停止受管 mgy 进程 (PID {pid})"));
        Ok(())
    }

    pub fn restart_managed(&self, app: &AppHandle) -> Result<GatewayOverview, String> {
        self.ensure_not_shutting_down()?;
        self.ensure_not_desktop_upgrading()?;
        let _life = self.lifecycle.lock().unwrap();
        self.ensure_not_shutting_down()?;
        self.ensure_not_desktop_upgrading()?;
        self.stop_managed_locked(Some(app))?;
        thread::sleep(Duration::from_millis(300));
        self.start_managed_locked(app)
    }

    /// 经用户确认后，使用官方 `mgy stop --json` 优雅停止外部实例（含防后台服务自动拉活），再切回桌面端托管
    pub fn takeover_external_instance(&self, app: &AppHandle) -> Result<GatewayOverview, String> {
        self.ensure_not_shutting_down()?;
        self.ensure_not_desktop_upgrading()?;
        let _life = self.lifecycle.lock().unwrap();
        self.ensure_not_shutting_down()?;
        self.ensure_not_desktop_upgrading()?;
        self.cancel_pair_wait();
        let data_dir = self.active_data_dir_strict()?;
        let bin = self.resolve_mgy_binary_strict()?;

        match self.probe_binary_meta(&bin, &data_dir) {
            BinaryProbeOutcome::V1 { capabilities, .. } if has_cap(&capabilities, "stop.v1") => {
                match run_mgy_json(
                    &bin,
                    &["stop"],
                    Some(&data_dir),
                    TIMEOUT_CONTROL_CLI,
                    Some("stop"),
                ) {
                    Ok(data) => {
                        let svc_stopped = data
                            .get("service_stopped")
                            .and_then(Value::as_bool)
                            .unwrap_or(false);
                        if svc_stopped {
                            self.push_log(
                                Some(app),
                                "desktop",
                                "已通过 mgy stop --json 优雅停止外部后台服务与网关，正在切换为桌面端托管...",
                            );
                        } else {
                            self.push_log(
                                Some(app),
                                "desktop",
                                "已通过 mgy stop --json 优雅停止外部 mgy 实例，正在切换为桌面端托管...",
                            );
                        }
                        thread::sleep(Duration::from_millis(300));
                        self.start_managed_locked(app)
                    }
                    Err(err) => Err(format_cli_error_message("停止外部实例", &err)),
                }
            }
            BinaryProbeOutcome::Failed(reason) => {
                Err(format!("探测 mgy 能力失败（{reason}），已中止接管以免误伤其他进程。"))
            }
            _ => Err(
                "当前 mgy 版本不支持安全的 `mgy stop --json` 接管协议。为避免误杀同机其他实例，请先手动关闭外部 mgy 或升级至最新版 mgy。"
                    .to_string(),
            ),
        }
    }

    /// 通过官方 `mgy service uninstall --json` 停止并移除系统后台服务
    pub fn uninstall_os_service(&self, app: &AppHandle) -> Result<ServiceUninstallView, String> {
        self.ensure_not_shutting_down()?;
        self.ensure_not_desktop_upgrading()?;
        let _life = self.lifecycle.lock().unwrap();
        self.ensure_not_shutting_down()?;
        self.ensure_not_desktop_upgrading()?;
        let bin = self.resolve_mgy_binary_strict()?;
        let data_dir = self.active_data_dir_strict()?;
        match self.probe_binary_meta(&bin, &data_dir) {
            BinaryProbeOutcome::V1 { capabilities, .. } if has_cap(&capabilities, "stop.v1") => {}
            BinaryProbeOutcome::Failed(reason) => {
                return Err(format!("探测 mgy 能力失败：{reason}"));
            }
            _ => {
                return Err(
                    "当前 mgy 版本不支持 `mgy service uninstall --json`，请先升级 mgy。"
                        .to_string(),
                );
            }
        }
        let data = run_mgy_json(
            &bin,
            &["service", "uninstall"],
            Some(&data_dir),
            TIMEOUT_CONTROL_CLI,
            Some("service uninstall"),
        )
        .map_err(|e| format_cli_error_message("卸载后台服务", &e))?;

        let view = ServiceUninstallView {
            backend: data
                .get("backend")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            name: data
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            removed: data
                .get("removed")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            was_installed: data
                .get("was_installed")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        };
        if view.removed || !view.was_installed {
            *self.last_service_state.lock().unwrap() = Some(CachedServiceState {
                data_dir,
                installed: false,
                running: false,
                backend: view.backend.clone(),
                name: view.name.clone(),
            });
        }
        if view.removed {
            self.push_log(
                Some(app),
                "desktop",
                &format!("已卸载系统后台服务 {} ({})", view.name, view.backend),
            );
        }
        Ok(view)
    }

    /// 签发一次性配对二维码会话（按来源窗口会话与尝试编号限定作用域并支持取消，防止状态探活期间被取消后仍消耗网关配对配额）
    pub fn create_pairing_session(
        &self,
        window_session: u64,
        attempt_id: u64,
    ) -> Result<PairingSessionInfo, String> {
        let cancel_flag = Arc::new(AtomicBool::new(false));
        let create_id = {
            let mut pw = self.pair_wait.lock().unwrap();
            if self.shutting_down.load(Ordering::SeqCst)
                || window_session == 0
                || attempt_id == 0
                || pw.active_window_session != window_session
                || attempt_id <= pw.cancelled_up_to_attempt
            {
                return Err("当前配对生成请求已过期，请重试。".to_string());
            }
            let id = pw.next_create_id;
            pw.next_create_id = pw.next_create_id.saturating_add(1);
            pw.active_creates.push(ActivePairCreate {
                id,
                window_session,
                attempt_id,
                cancelled: Arc::clone(&cancel_flag),
            });
            id
        };
        let _create_guard = ActivePairCreateGuard {
            state: &self.pair_wait,
            id: create_id,
        };

        if attempt_id > 1 {
            self.cancel_pair_wait_scoped(Some(window_session), Some(attempt_id - 1));
        }

        let overview = self.get_overview(false);
        if !overview.gateway_online {
            return Err("网关当前未运行，请先启动网关再生成配对二维码。".to_string());
        }
        let data_dir = self.active_data_dir_strict()?;
        let bin = self.resolve_mgy_binary_strict()?;
        if !has_cap(&overview.capabilities, "pair.v1") {
            return Err(
                "当前 mgy 版本过旧，不支持无日志泄露的静默配对协议（pair.v1），请先在「设置」中升级 mgy。"
                    .to_string(),
            );
        }

        // 状态探活结束后再次核验文档会话与尝试编号，确认未被取消再调用 mgy pair，避免白白消耗网关每分钟配对限流配额
        {
            let pw = self.pair_wait.lock().unwrap();
            if cancel_flag.load(Ordering::SeqCst)
                || self.shutting_down.load(Ordering::SeqCst)
                || pw.active_window_session != window_session
                || attempt_id <= pw.cancelled_up_to_attempt
            {
                return Err("当前配对生成请求已取消。".to_string());
            }
        }

        let d = run_mgy_json_cancellable(
            &bin,
            &["pair"],
            Some(&data_dir),
            TIMEOUT_FAST_CLI,
            Some("pair"),
            Some(cancel_flag.as_ref()),
        )
        .map_err(|e| {
            if e.code == "cancelled" {
                "当前配对生成请求已取消。".to_string()
            } else {
                format_cli_error_message("生成配对码", &e)
            }
        })?;

        if cancel_flag.load(Ordering::SeqCst) {
            return Err("当前配对生成请求已取消。".to_string());
        }

        let code = d
            .get("code")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string();
        let uri = d
            .get("uri")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string();
        if code.is_empty() || uri.is_empty() {
            return Err("网关未返回有效的配对码或二维码链接，请重试。".to_string());
        }

        let endpoints = d
            .get("endpoints")
            .and_then(Value::as_array)
            .map(|arr| parse_endpoints(arr))
            .filter(|list| !list.is_empty())
            .unwrap_or(overview.endpoints);
        let session_id = d
            .get("session_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from);
        let expires_in = d
            .get("expires_in_seconds")
            .and_then(Value::as_u64)
            .unwrap_or(300);

        Ok(PairingSessionInfo {
            code,
            uri,
            expires_at: d
                .get("expires_at")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            expires_in_seconds: expires_in,
            supports_wait: session_id.is_some(),
            session_id,
            endpoints,
        })
    }

    /// 两步式配对第二步：后台阻塞等待 `mgy pair --wait-session <id> --timeout <sec> --json`
    /// 绑定窗口会话 ID、尝试编号与代际票据，配合 Job Object / PDEATHSIG / macOS 管道监护保护，彻底隔离旧窗口销毁与旧取消竞态。
    pub fn wait_pairing_session_with_ticket(
        &self,
        session_id: &str,
        timeout_sec: u32,
        my_gen: u64,
        window_session: u64,
        attempt_id: u64,
    ) -> Result<PairWaitResult, String> {
        let sid = session_id.trim();
        if !is_safe_cli_token(sid) {
            return Err("配对会话 ID 格式无效".to_string());
        }
        let bin = self.resolve_mgy_binary_strict()?;
        let clamped_timeout = timeout_sec.clamp(1, 300);
        let data_dir = self.active_data_dir_strict()?;

        // 取出旧等待句柄并在锁外终止回收（若窗口会话已失效、尝试已被取消或票据已被覆盖则直接取消）
        let prev_wait = {
            let mut pw = self.pair_wait.lock().unwrap();
            if self.shutting_down.load(Ordering::SeqCst)
                || window_session == 0
                || pw.active_window_session != window_session
                || attempt_id <= pw.cancelled_up_to_attempt
                || pw.gen != my_gen
            {
                return Ok(PairWaitResult {
                    status: "cancelled".to_string(),
                    device: None,
                    message: String::new(),
                });
            }
            pw.active.take()
        };
        if let Some(old) = prev_wait {
            old.terminate_and_reap();
        }

        let mut cmd = Command::new(&bin);
        cmd.arg("pair")
            .arg("--wait-session")
            .arg(sid)
            .arg("--timeout")
            .arg(clamped_timeout.to_string())
            .arg("--data-dir")
            .arg(&data_dir)
            .arg("--json")
            .env("MULTIGRAVITY_DATA_DIR", &data_dir)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some(explicit_env) = resolve_explicit_env_override() {
            cmd.env("MULTIGRAVITY_ENV", explicit_env);
        }
        #[cfg(windows)]
        {
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        #[cfg(target_os = "linux")]
        let mut child = spawn_with_linux_pdeathsig(cmd)
            .map_err(|e| format!("启动配对等待进程失败: {e}"))?;
        #[cfg(target_os = "macos")]
        let (mut child, mac_guard) = spawn_with_macos_parent_guard(cmd)
            .map_err(|e| format!("启动配对等待进程失败: {e}"))?;
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("启动配对等待进程失败: {e}"))?;
        #[cfg(windows)]
        let job = match attach_kill_on_close_job(&child) {
            Ok(j) => j,
            Err(err) => {
                terminate_and_reap_child(&mut child);
                return Err(format!("绑定配对等待进程保护失败：{err}"));
            }
        };

        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| "无法读取配对等待输出流".to_string())?;
        let stderr = child.stderr.take();
        #[cfg(unix)]
        let child_pid = child.id();
        let cancelled = Arc::new(AtomicBool::new(false));
        let child_arc = Arc::new(Mutex::new(Some(child)));

        // 登记前复核窗口会话、尝试编号与代际：若 spawn 期间已收到取消、窗口销毁或新等待请求，立刻终止并回收本进程
        let superseded = {
            let mut pw = self.pair_wait.lock().unwrap();
            if self.shutting_down.load(Ordering::SeqCst)
                || pw.active_window_session != window_session
                || attempt_id <= pw.cancelled_up_to_attempt
                || pw.gen != my_gen
            {
                true
            } else {
                pw.active = Some(ActivePairWait {
                    gen: my_gen,
                    window_session,
                    attempt_id,
                    cancelled: Arc::clone(&cancelled),
                    child: Arc::clone(&child_arc),
                    #[cfg(windows)]
                    _job: job,
                    #[cfg(target_os = "macos")]
                    _mac_guard: mac_guard,
                });
                false
            }
        };
        if superseded {
            if let Some(mut stale_child) = child_arc.lock().unwrap().take() {
                terminate_and_reap_child(&mut stale_child);
            }
            return Ok(PairWaitResult {
                status: "cancelled".to_string(),
                device: None,
                message: String::new(),
            });
        }

        // 后台非阻塞收集 stdout/stderr，主等待循环全程保持取消句柄注册直至子进程确认终止且流回收完毕
        let (out_tx, out_rx) = mpsc::channel();
        let (err_tx, err_rx) = mpsc::channel();
        thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = stdout.take(256 * 1024).read_to_end(&mut buf);
            let _ = out_tx.send(buf);
        });
        thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(err_pipe) = stderr {
                let _ = err_pipe.take(64 * 1024).read_to_end(&mut buf);
            }
            let _ = err_tx.send(buf);
        });

        let deadline = Instant::now() + Duration::from_secs(clamped_timeout as u64 + 10);
        enum PairStop {
            Exited,
            Cancelled,
            TimedOut,
        }

        let stop = loop {
            if cancelled.load(Ordering::SeqCst) || self.shutting_down.load(Ordering::SeqCst) {
                if let Some(mut c) = child_arc.lock().unwrap().take() {
                    terminate_and_reap_child(&mut c);
                }
                break PairStop::Cancelled;
            }
            let exited_now = {
                let mut ch_guard = child_arc.lock().unwrap();
                match ch_guard.as_mut() {
                    Some(c) => match c.try_wait() {
                        Ok(Some(_)) => {
                            *ch_guard = None;
                            true
                        }
                        Ok(None) => false,
                        Err(_) => {
                            if let Some(mut c_err) = ch_guard.take() {
                                terminate_and_reap_child(&mut c_err);
                            }
                            true
                        }
                    },
                    None => true,
                }
            };
            if exited_now {
                if cancelled.load(Ordering::SeqCst) {
                    break PairStop::Cancelled;
                }
                break PairStop::Exited;
            }
            if Instant::now() >= deadline {
                if let Some(mut c) = child_arc.lock().unwrap().take() {
                    terminate_and_reap_child(&mut c);
                }
                break PairStop::TimedOut;
            }
            thread::sleep(Duration::from_millis(25));
        };

        let release_active_slot = || {
            let mut pw = self.pair_wait.lock().unwrap();
            if pw.active.as_ref().is_some_and(|a| a.gen == my_gen) {
                let _ = pw.active.take();
            }
        };

        match stop {
            PairStop::Cancelled => {
                release_active_slot();
                let _ = out_rx.recv_timeout(Duration::from_millis(120));
                let _ = err_rx.recv_timeout(Duration::from_millis(120));
                return Ok(PairWaitResult {
                    status: "cancelled".to_string(),
                    device: None,
                    message: String::new(),
                });
            }
            PairStop::TimedOut => {
                release_active_slot();
                let _ = out_rx.recv_timeout(Duration::from_millis(120));
                let _ = err_rx.recv_timeout(Duration::from_millis(120));
                return Ok(PairWaitResult {
                    status: "timeout".to_string(),
                    device: None,
                    message: "等待扫码超时，配对码仍在有效期内".to_string(),
                });
            }
            PairStop::Exited => {}
        }

        // 受本地绝对截止时间与取消信号双重约束的流收集，防止孙进程继承管道拖死配对线程
        let stdout_buf = match recv_stream_cancellable(&out_rx, deadline, Some(cancelled.as_ref())) {
            Ok(b) => b,
            Err(StreamWaitErr::Cancelled) => {
                #[cfg(unix)]
                kill_unix_process_group(child_pid);
                release_active_slot();
                return Ok(PairWaitResult {
                    status: "cancelled".to_string(),
                    device: None,
                    message: String::new(),
                });
            }
            Err(StreamWaitErr::TimedOut) => {
                #[cfg(unix)]
                kill_unix_process_group(child_pid);
                release_active_slot();
                return Ok(PairWaitResult {
                    status: "timeout".to_string(),
                    device: None,
                    message: "等待扫码超时，配对码仍在有效期内".to_string(),
                });
            }
        };
        let stderr_buf = match recv_stream_cancellable(&err_rx, deadline, Some(cancelled.as_ref())) {
            Ok(b) => b,
            Err(StreamWaitErr::Cancelled) => {
                #[cfg(unix)]
                kill_unix_process_group(child_pid);
                release_active_slot();
                return Ok(PairWaitResult {
                    status: "cancelled".to_string(),
                    device: None,
                    message: String::new(),
                });
            }
            Err(StreamWaitErr::TimedOut) => {
                #[cfg(unix)]
                kill_unix_process_group(child_pid);
                release_active_slot();
                Vec::new()
            }
        };

        let was_cancelled = {
            let mut pw = self.pair_wait.lock().unwrap();
            if pw.active.as_ref().is_some_and(|a| a.gen == my_gen) {
                let _ = pw.active.take();
            }
            cancelled.load(Ordering::SeqCst)
                || pw.active_window_session != window_session
                || pw.gen != my_gen
        };
        if was_cancelled {
            return Ok(PairWaitResult {
                status: "cancelled".to_string(),
                device: None,
                message: String::new(),
            });
        }
        let raw = String::from_utf8_lossy(&stdout_buf).to_string();
        let stderr_text = String::from_utf8_lossy(&stderr_buf).trim().to_string();

        if raw.trim().is_empty() {
            return Ok(PairWaitResult {
                status: "failed".to_string(),
                device: None,
                message: if stderr_text.is_empty() {
                    "配对等待进程异常退出，请重试。".to_string()
                } else {
                    format!("配对等待异常中断：{}", sanitize_log_line(&stderr_text))
                },
            });
        }

        match parse_cli_json_envelope(&raw, Some("pair")) {
            Ok(data) => {
                let status_str = data
                    .get("status")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                if status_str != "paired" {
                    return Ok(PairWaitResult {
                        status: match status_str {
                            "expired" => "expired".to_string(),
                            "timeout" => "timeout".to_string(),
                            _ => "failed".to_string(),
                        },
                        device: None,
                        message: match status_str {
                            "expired" => "当前配对码已过期，请点击重新生成".to_string(),
                            "timeout" => "等待扫码超时，配对码仍在有效期内".to_string(),
                            _ => "未能确认配对完成，请重试".to_string(),
                        },
                    });
                }

                let device = data.get("device").map(|dev| PairedDeviceSummary {
                    device_id: dev
                        .get("device_id")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                    device_name: dev
                        .get("device_name")
                        .and_then(Value::as_str)
                        .unwrap_or("移动设备")
                        .to_string(),
                    platform: dev
                        .get("platform")
                        .and_then(Value::as_str)
                        .unwrap_or("unknown")
                        .to_string(),
                    paired_at: dev
                        .get("paired_at")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                    e2ee_ready: dev
                        .get("e2ee_ready")
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                });
                let dev_name = device
                    .as_ref()
                    .map(|d| d.device_name.as_str())
                    .unwrap_or("新设备");
                Ok(PairWaitResult {
                    status: "paired".to_string(),
                    message: format!("配对成功：{dev_name} 已接入网关"),
                    device,
                })
            }
            Err(err) => {
                if was_cancelled {
                    return Ok(PairWaitResult {
                        status: "cancelled".to_string(),
                        device: None,
                        message: String::new(),
                    });
                }
                let expired = err
                    .details
                    .as_ref()
                    .and_then(|d| d.get("expired"))
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let detail_status = err
                    .details
                    .as_ref()
                    .and_then(|d| d.get("status"))
                    .and_then(Value::as_str)
                    .unwrap_or("");

                if err.code == "timeout" {
                    if expired {
                        return Ok(PairWaitResult {
                            status: "expired".to_string(),
                            device: None,
                            message: "当前配对码已过期，请点击重新生成".to_string(),
                        });
                    }
                    return Ok(PairWaitResult {
                        status: "timeout".to_string(),
                        device: None,
                        message: "等待扫码超时，配对码仍在有效期内".to_string(),
                    });
                }
                if err.code == "gateway_offline" {
                    return Ok(PairWaitResult {
                        status: "gateway_offline".to_string(),
                        device: None,
                        message: "网关已停止，等待扫码结束".to_string(),
                    });
                }
                if detail_status == "failed" {
                    return Ok(PairWaitResult {
                        status: "failed".to_string(),
                        device: None,
                        message: "手机已扫码但网关保存设备凭据失败，请重新生成二维码重试"
                            .to_string(),
                    });
                }
                Err(format_cli_error_message("等待扫码配对", &err))
            }
        }
    }

    /// 列出已配对设备（支持 devices.v1 在线与离线双模式）
    pub fn list_devices(&self) -> Result<DevicesListView, String> {
        let data_dir = self.active_data_dir_strict()?;
        let bin = self.resolve_mgy_binary_strict()?;

        match self.probe_binary_meta(&bin, &data_dir) {
            BinaryProbeOutcome::V1 { capabilities, .. } if has_cap(&capabilities, "devices.v1") => {
                let d = run_mgy_json(
                    &bin,
                    &["list"],
                    Some(&data_dir),
                    TIMEOUT_FAST_CLI,
                    Some("list"),
                )
                .map_err(|e| format_cli_error_message("获取设备列表", &e))?;
                let source = d
                    .get("source")
                    .and_then(Value::as_str)
                    .unwrap_or("offline")
                    .to_string();
                let devices = d
                    .get("devices")
                    .and_then(Value::as_array)
                    .map(|arr| parse_paired_devices(arr))
                    .unwrap_or_default();
                let warnings = d
                    .get("warnings")
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(Value::as_str)
                            .map(String::from)
                            .collect()
                    })
                    .unwrap_or_default();
                Ok(DevicesListView {
                    source,
                    devices,
                    warnings,
                })
            }
            BinaryProbeOutcome::Failed(reason) => Err(format!("探测 mgy 能力失败：{reason}")),
            _ => Err(
                "当前 mgy 版本过旧，不支持结构化设备列表（devices.v1），请先升级 mgy。"
                    .to_string(),
            ),
        }
    }

    /// 吊销单台设备授权（支持 devices.v1 在线与离线安全持锁吊销，严格校验设备 ID 防参数注入）
    pub fn revoke_device(&self, device_id: &str) -> Result<(), String> {
        self.ensure_not_shutting_down()?;
        self.ensure_not_desktop_upgrading()?;
        let _life = self.lifecycle.lock().unwrap();
        self.ensure_not_shutting_down()?;
        self.ensure_not_desktop_upgrading()?;
        let clean = device_id.trim();
        if !is_safe_cli_token(clean) {
            return Err("设备 ID 格式非法".to_string());
        }
        let data_dir = self.active_data_dir_strict()?;
        let bin = self.resolve_mgy_binary_strict()?;

        match self.probe_binary_meta(&bin, &data_dir) {
            BinaryProbeOutcome::V1 { capabilities, .. } if has_cap(&capabilities, "devices.v1") => {
                run_mgy_json(
                    &bin,
                    &["clear", clean],
                    Some(&data_dir),
                    TIMEOUT_CONTROL_CLI,
                    Some("clear"),
                )
                .map_err(|e| format_cli_error_message("吊销设备授权", &e))?;
                Ok(())
            }
            BinaryProbeOutcome::Failed(reason) => Err(format!("探测 mgy 能力失败：{reason}")),
            _ => Err(
                "当前 mgy 版本过旧，不支持结构化设备吊销（devices.v1），请先升级 mgy。"
                    .to_string(),
            ),
        }
    }

    /// 按用户确认的精确设备 ID 列表逐台吊销授权（绝不调用 `clear --all`，防止并发新配对设备被误删），并返回部分失败明细
    pub fn revoke_devices(&self, device_ids: &[String]) -> Result<RevokeDevicesResult, String> {
        self.ensure_not_shutting_down()?;
        self.ensure_not_desktop_upgrading()?;
        let _life = self.lifecycle.lock().unwrap();
        self.ensure_not_shutting_down()?;
        self.ensure_not_desktop_upgrading()?;
        let mut clean_ids: Vec<String> = Vec::new();
        for raw in device_ids {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                continue;
            }
            if !is_safe_cli_token(trimmed) {
                return Err(format!("设备 ID 格式非法：{trimmed}"));
            }
            if !clean_ids.iter().any(|existing| existing == trimmed) {
                clean_ids.push(trimmed.to_string());
            }
        }
        if clean_ids.is_empty() {
            return Ok(RevokeDevicesResult {
                revoked_count: 0,
                failed: Vec::new(),
            });
        }

        let data_dir = self.active_data_dir_strict()?;
        let bin = self.resolve_mgy_binary_strict()?;
        match self.probe_binary_meta(&bin, &data_dir) {
            BinaryProbeOutcome::V1 { capabilities, .. } if has_cap(&capabilities, "devices.v1") => {}
            BinaryProbeOutcome::Failed(reason) => {
                return Err(format!("探测 mgy 能力失败：{reason}"));
            }
            _ => {
                return Err("当前 mgy 版本不支持结构化设备吊销（devices.v1），请先升级 mgy。".to_string());
            }
        }

        let mut revoked_count = 0usize;
        let mut failed: Vec<RevokeDeviceFailure> = Vec::new();
        for id in clean_ids {
            match run_mgy_json(
                &bin,
                &["clear", &id],
                Some(&data_dir),
                TIMEOUT_CONTROL_CLI,
                Some("clear"),
            ) {
                Ok(_) => {
                    revoked_count += 1;
                }
                Err(e) => {
                    failed.push(RevokeDeviceFailure {
                        device_id: id,
                        error: format_cli_error_message("吊销设备授权", &e),
                    });
                }
            }
        }
        Ok(RevokeDevicesResult {
            revoked_count,
            failed,
        })
    }

    /// 仅清理属于当前检查请求 ID 的更新检查快照，避免旧请求擦除较新的检查快照
    fn clear_checked_update_if_owned(&self, expected_check_id: Option<u64>) {
        let mut guard = self.checked_update.lock().unwrap();
        let should_clear = match (expected_check_id, guard.as_ref()) {
            (Some(exp_cid), Some(snap)) => snap.check_id == exp_cid,
            (None, Some(_)) => true,
            _ => false,
        };
        if should_clear {
            *guard = None;
        }
    }

    /// 检查官方 mgy 更新（通过 lifecycle 锁与更新执行串行化，并在检查前后比对同一文件身份、绑定请求序号）
    pub fn check_mgy_update(&self) -> Result<UpdateCheckView, String> {
        self.ensure_not_shutting_down()?;
        self.ensure_not_desktop_upgrading()?;
        let _life = self.lifecycle.lock().unwrap();
        self.ensure_not_shutting_down()?;
        self.ensure_not_desktop_upgrading()?;
        let bin = self.resolve_mgy_binary_strict()?;
        let data_dir = self.active_data_dir_strict()?;
        let canonical_bin = canonicalize_binary_path(&bin);
        let my_check_id = self.update_check_seq.fetch_add(1, Ordering::SeqCst) + 1;
        let pre_check_identity = FileIdentity::of_concrete(&canonical_bin).ok_or_else(|| {
            format!(
                "无法读取目标 mgy 文件身份信息：{}",
                canonical_bin.display()
            )
        })?;

        match self.probe_binary_meta_uncached(&canonical_bin, &data_dir) {
            BinaryProbeOutcome::V1 {
                version: cur_ver,
                install_source: fallback_source,
                capabilities,
            } if has_cap(&capabilities, "update.v1") => {
                let net_cfg = self.network_config();
                let d = run_mgy_json_with_network(
                    &canonical_bin,
                    &["update", "--check"],
                    Some(&data_dir),
                    TIMEOUT_UPDATE_CHECK,
                    Some("update"),
                    None,
                    Some(&net_cfg),
                )
                .map_err(|e| format_cli_error_message("检查更新", &e))?;

                let up_to_date = d
                    .get("up_to_date")
                    .and_then(Value::as_bool)
                    .ok_or_else(|| "更新检查响应缺少 up_to_date 字段".to_string())?;
                let current_version = d
                    .get("current_version")
                    .and_then(Value::as_str)
                    .unwrap_or(&cur_ver)
                    .to_string();
                let latest_version = d
                    .get("latest_version")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let tag = d
                    .get("tag")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let release_tag = d
                    .get("release_tag")
                    .and_then(Value::as_str)
                    .unwrap_or(&tag)
                    .to_string();
                let channel = d
                    .get("channel")
                    .and_then(Value::as_str)
                    .unwrap_or("stable")
                    .to_string();
                let install_source = d
                    .get("install_source")
                    .and_then(Value::as_str)
                    .unwrap_or(&fallback_source)
                    .to_string();
                let upgrade_command = d
                    .get("upgrade_command")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let release_url = d
                    .get("release_url")
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or("https://github.com/GHSaiMo/antigravity-mobile/releases/latest")
                    .to_string();
                let resolved_target_path = d
                    .get("target_path")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(|s| canonicalize_binary_path(Path::new(s)))
                    .unwrap_or_else(|| canonical_bin.clone());

                // 检查返回后复核文件身份：仅当检查前后为同一物理文件且未被更新的检查请求取代时才记录检查快照
                let post_check_identity = FileIdentity::of_concrete(&resolved_target_path)
                    .ok_or_else(|| {
                        format!(
                            "检查更新完成后目标 mgy 文件不可读取：{}",
                            resolved_target_path.display()
                        )
                    })?;
                if !pre_check_identity.matches(&post_check_identity) {
                    return Err(format!(
                        "检查更新期间目标 mgy 可执行文件已发生变化（检查前 {}，返回后 {}），请重新检查更新。",
                        pre_check_identity.canonical_path.display(),
                        post_check_identity.canonical_path.display()
                    ));
                }
                // 在同一互斥临界区内判断最新序号并写入快照，避免慢速旧检查回写导致 check_id 倒退
                {
                    let mut guard = self.checked_update.lock().unwrap();
                    let latest_seq = self.update_check_seq.load(Ordering::SeqCst);
                    let current_stored_id = guard.as_ref().map(|s| s.check_id).unwrap_or(0);
                    if latest_seq == my_check_id && my_check_id >= current_stored_id {
                        *guard = Some(CheckedUpdateSnapshot {
                            check_id: my_check_id,
                            identity: post_check_identity,
                        });
                    }
                }
                let target_path = resolved_target_path.to_string_lossy().to_string();

                let message = if up_to_date {
                    format!("当前已是最新版本 v{current_version}")
                } else if install_source == "winget" || install_source == "homebrew" {
                    if upgrade_command.is_empty() {
                        format!(
                            "发现新版本 v{latest_version}（当前 v{current_version}）。当前由 {install_source} 管理，请通过对应包管理器升级。"
                        )
                    } else {
                        format!(
                            "发现新版本 v{latest_version}（当前 v{current_version}）。当前由 {install_source} 管理，建议执行 `{upgrade_command}` 升级。"
                        )
                    }
                } else {
                    format!(
                        "发现新版本 v{latest_version}（当前 v{current_version}），可直接点击下方按钮一键更新。"
                    )
                };

                Ok(UpdateCheckView {
                    check_id: my_check_id,
                    current_version,
                    latest_version,
                    tag,
                    release_tag,
                    channel,
                    up_to_date,
                    update_available: !up_to_date,
                    install_source,
                    upgrade_command,
                    release_url,
                    target_path,
                    message,
                })
            }
            BinaryProbeOutcome::Failed(reason) => Err(format!("探测 mgy 能力失败：{reason}")),
            BinaryProbeOutcome::Legacy {
                version: cur_ver,
                install_source: fallback_source,
            }
            | BinaryProbeOutcome::V1 {
                version: cur_ver,
                install_source: fallback_source,
                ..
            } => {
                // 旧版 mgy 兼容检查：显式校验退出码，失败直接报错而不误报“已是最新”
                let out = run_hidden_command(
                    &bin,
                    &["update", "--check"],
                    Some(&data_dir),
                    TIMEOUT_UPDATE_CHECK,
                )?;
                let update_available = out.contains("发现新版本")
                    || out.to_ascii_lowercase().contains("new version")
                    || out.to_ascii_lowercase().contains("update available");
                Ok(UpdateCheckView {
                    check_id: 0,
                    current_version: cur_ver,
                    latest_version: String::new(),
                    tag: String::new(),
                    release_tag: String::new(),
                    channel: "stable".to_string(),
                    up_to_date: false,
                    update_available,
                    install_source: fallback_source,
                    upgrade_command: "mgy update".to_string(),
                    release_url: "https://github.com/GHSaiMo/antigravity-mobile/releases/latest"
                        .to_string(),
                    target_path: canonical_bin.to_string_lossy().to_string(),
                    message: out.trim().to_string(),
                })
            }
        }
    }

    /// 核验更新目标的规范路径、文件系统身份、检查请求 ID 与实时版本（始终绕开共享缓存直查 `version --json`）
    fn revalidate_update_target(
        &self,
        expected_path: Option<&str>,
        expected_version: Option<&str>,
        expected_check_id: Option<u64>,
        require_checked_identity: bool,
        expected_identity: Option<&FileIdentity>,
        data_dir: &Path,
    ) -> Result<(PathBuf, FileIdentity, String, String), UpdateRevalidateError> {
        let invalidate_check = || {
            self.clear_checked_update_if_owned(expected_check_id);
            *self.binary_meta_cache.lock().unwrap() = None;
        };

        let bin = self
            .resolve_mgy_binary_strict()
            .map_err(UpdateRevalidateError::TargetChanged)?;
        let concrete_bin = canonicalize_binary_path(&bin);
        let Some(current_identity) = FileIdentity::of_concrete(&concrete_bin) else {
            invalidate_check();
            return Err(UpdateRevalidateError::TargetChanged(format!(
                "目标 mgy 可执行文件已不存在或无法读取：{}，已中止更新，请重新检查更新。",
                concrete_bin.display()
            )));
        };

        // 绝不对已记录的 expected_path 再次解析符号链接，直接与当前规范路径精确比对
        if let Some(exp_path) = expected_path.map(str::trim).filter(|s| !s.is_empty()) {
            let exp_path_ref = Path::new(exp_path);
            if !same_canonical_path(&concrete_bin, exp_path_ref) {
                invalidate_check();
                return Err(UpdateRevalidateError::TargetChanged(format!(
                    "目标 mgy 程序已变更（当前实际指向 {}，而非此前检查的 {}），已中止更新，请重新检查更新。",
                    concrete_bin.display(),
                    exp_path_ref.display()
                )));
            }
        }

        let checked_snap = self.checked_update.lock().unwrap().clone();
        if require_checked_identity && checked_snap.is_none() {
            return Err(UpdateRevalidateError::IdSuperseded(
                "更新检查状态已失效，请重新检查更新后再试。".to_string(),
            ));
        }
        if let Some(ref snap) = checked_snap {
            if let Some(exp_cid) = expected_check_id {
                if exp_cid == 0 || snap.check_id != exp_cid {
                    invalidate_check();
                    return Err(UpdateRevalidateError::IdSuperseded(
                        "当前更新检查结果已被新的检查覆盖或失效，请重新检查更新。".to_string(),
                    ));
                }
            }
            if !snap.identity.matches(&current_identity) {
                invalidate_check();
                return Err(UpdateRevalidateError::TargetChanged(format!(
                    "目标 mgy 可执行文件在检查更新后已被替换或修改（当前 {}，此前检查 {}），已中止更新，请重新检查更新。",
                    current_identity.canonical_path.display(),
                    snap.identity.canonical_path.display()
                )));
            }
        }
        if let Some(exp_id) = expected_identity {
            if !exp_id.matches(&current_identity) {
                invalidate_check();
                return Err(UpdateRevalidateError::TargetChanged(format!(
                    "停机期间目标 mgy 可执行文件已被替换（当前 {}，停机前为 {}），已中止更新并作废本次检查，请重新检查更新。",
                    current_identity.canonical_path.display(),
                    exp_id.canonical_path.display()
                )));
            }
        }

        // 更新前始终绕开共享缓存直查 `version --json`，防止原地改写同长度/同时间戳二进制命中旧缓存导致意外降级
        let (cur_ver, fallback_source) =
            match self.probe_binary_meta_uncached(&concrete_bin, data_dir) {
                BinaryProbeOutcome::V1 {
                    version,
                    install_source,
                    capabilities,
                } if has_cap(&capabilities, "update.v1") => (version, install_source),
                BinaryProbeOutcome::Failed(reason) => {
                    return Err(UpdateRevalidateError::Transient(format!(
                        "探测 mgy 能力失败：{reason}"
                    )));
                }
                _ => {
                    invalidate_check();
                    return Err(UpdateRevalidateError::TargetChanged(
                        "当前 mgy 版本不支持 `--json` 一键更新，请先手动升级一次 mgy。".to_string(),
                    ));
                }
            };

        if let Some(exp_ver) = expected_version.map(str::trim).filter(|s| !s.is_empty()) {
            if cur_ver.is_empty() || cur_ver != exp_ver {
                invalidate_check();
                return Err(UpdateRevalidateError::TargetChanged(format!(
                    "目标 mgy 版本已变更（当前 v{}，此前检查为 v{exp_ver}），已中止更新，请重新检查更新。",
                    if cur_ver.is_empty() { "unknown" } else { cur_ver.as_str() }
                )));
            }
        }

        // 版本探测返回后、启动更新器前再次核验规范路径、原生文件身份与检查序号，防止探测窗口内被替换导致意外降级
        let post_bin = self
            .resolve_mgy_binary_strict()
            .map_err(UpdateRevalidateError::TargetChanged)?;
        let post_concrete = canonicalize_binary_path(&post_bin);
        let Some(post_identity) = FileIdentity::of_concrete(&post_concrete) else {
            invalidate_check();
            return Err(UpdateRevalidateError::TargetChanged(format!(
                "版本探测完成后目标 mgy 可执行文件不可读取：{}，已中止更新，请重新检查更新。",
                post_concrete.display()
            )));
        };
        if !same_canonical_path(&post_concrete, &concrete_bin)
            || !current_identity.matches(&post_identity)
        {
            invalidate_check();
            return Err(UpdateRevalidateError::TargetChanged(format!(
                "版本探测期间目标 mgy 可执行文件已被替换（当前 {}，探测前 {}），已中止更新，请重新检查更新。",
                post_identity.canonical_path.display(),
                current_identity.canonical_path.display()
            )));
        }
        if let Some(exp_path) = expected_path.map(str::trim).filter(|s| !s.is_empty()) {
            let exp_path_ref = Path::new(exp_path);
            if !same_canonical_path(&post_concrete, exp_path_ref) {
                invalidate_check();
                return Err(UpdateRevalidateError::TargetChanged(format!(
                    "目标 mgy 程序已变更（当前实际指向 {}，而非此前检查的 {}），已中止更新，请重新检查更新。",
                    post_concrete.display(),
                    exp_path_ref.display()
                )));
            }
        }
        let post_checked_snap = self.checked_update.lock().unwrap().clone();
        if require_checked_identity && post_checked_snap.is_none() {
            return Err(UpdateRevalidateError::IdSuperseded(
                "更新检查状态已失效，请重新检查更新后再试。".to_string(),
            ));
        }
        if let Some(ref snap) = post_checked_snap {
            if let Some(exp_cid) = expected_check_id {
                if exp_cid == 0 || snap.check_id != exp_cid {
                    invalidate_check();
                    return Err(UpdateRevalidateError::IdSuperseded(
                        "当前更新检查结果已被新的检查覆盖或失效，请重新检查更新。".to_string(),
                    ));
                }
            }
            if !snap.identity.matches(&post_identity) {
                invalidate_check();
                return Err(UpdateRevalidateError::TargetChanged(format!(
                    "版本探测期间目标 mgy 文件身份已变更（当前 {}，此前检查 {}），已中止更新，请重新检查更新。",
                    post_identity.canonical_path.display(),
                    snap.identity.canonical_path.display()
                )));
            }
        }
        if let Some(exp_id) = expected_identity {
            if !exp_id.matches(&post_identity) {
                invalidate_check();
                return Err(UpdateRevalidateError::TargetChanged(format!(
                    "停机期间目标 mgy 可执行文件已被替换（当前 {}，停机前为 {}），已中止更新并作废本次检查，请重新检查更新。",
                    post_identity.canonical_path.display(),
                    exp_id.canonical_path.display()
                )));
            }
        }

        Ok((post_concrete, post_identity, cur_ver, fallback_source))
    }

    /// 统一更新入口：在生命周期锁内先结束可能阻塞的配对等待，再按规范路径、原生文件身份、检查序号与实时版本核验目标并在拉起更新器边界再次复核
    pub fn apply_mgy_update_verified(
        &self,
        app: &AppHandle,
        expected_path: Option<&str>,
        expected_version: Option<&str>,
        target_tag: Option<&str>,
        expected_check_id: Option<u64>,
    ) -> Result<UpdateApplyView, String> {
        self.ensure_not_shutting_down()?;
        self.ensure_not_desktop_upgrading()?;
        let _life = self.lifecycle.lock().unwrap();
        self.ensure_not_shutting_down()?;
        self.ensure_not_desktop_upgrading()?;

        // 停机前先快照并校验本次更新使用的网络配置，防止空自定义代理等配置错误触发无意义的网关停机
        let net_cfg = self.network_config();
        crate::updater::validate_network_config_for_request(&net_cfg)?;

        // 在最终校验之前先完成可能阻塞的配对等待取消，缩小校验到拉起更新器之间的窗口
        self.cancel_pair_wait();

        let make_check_invalidated_view = |msg: String, path_str: String| UpdateApplyView {
            updated: false,
            up_to_date: false,
            current_version: expected_version.unwrap_or("").to_string(),
            latest_version: String::new(),
            checksum_verified: false,
            install_source: "standalone".to_string(),
            upgrade_command: String::new(),
            gateway_running: false,
            running_version: String::new(),
            service_installed: false,
            restart_required: false,
            target_path: path_str,
            error_code: Some("check_invalidated".to_string()),
            message: msg,
        };

        let clean_target_tag = match target_tag.map(str::trim).filter(|s| !s.is_empty()) {
            Some(tag) => {
                if !is_safe_cli_token(tag) {
                    self.clear_checked_update_if_owned(expected_check_id);
                    return Ok(make_check_invalidated_view(
                        "目标更新版本标签格式无效，请重新检查更新。".to_string(),
                        expected_path.unwrap_or("").to_string(),
                    ));
                }
                Some(tag)
            }
            None => None,
        };

        let data_dir = self.active_data_dir_strict()?;
        let require_checked = expected_path.is_some()
            || expected_version.is_some()
            || clean_target_tag.is_some()
            || expected_check_id.is_some();
        let (concrete_bin, current_identity, cur_ver, fallback_source) = match self
            .revalidate_update_target(
                expected_path,
                expected_version,
                expected_check_id,
                require_checked,
                None,
                &data_dir,
            ) {
            Ok(v) => v,
            Err(UpdateRevalidateError::TargetChanged(msg))
            | Err(UpdateRevalidateError::IdSuperseded(msg)) => {
                return Ok(make_check_invalidated_view(
                    msg,
                    expected_path.unwrap_or("").to_string(),
                ));
            }
            Err(UpdateRevalidateError::Transient(msg)) => {
                return Err(msg);
            }
        };

        // 仅当当前受管进程启动时固化的真实路径与文件身份均与更新目标一致时才停机恢复，绝不误停运行中的其他实例
        let _ = self.poll_managed_pid();
        let managed_target_to_restart: Option<(PathBuf, PathBuf)> = {
            let guard = self.managed.lock().unwrap();
            match &*guard {
                ManagedSlot::Running(proc) => {
                    let path_match = same_canonical_path(&proc.mgy_bin, &concrete_bin);
                    let id_match = match &proc.mgy_identity {
                        Some(a) => a.matches(&current_identity),
                        None => path_match,
                    };
                    if path_match && id_match {
                        Some((proc.mgy_bin.clone(), proc.data_dir.clone()))
                    } else {
                        None
                    }
                }
                ManagedSlot::Idle | ManagedSlot::Stopping { .. } => None,
            }
        };

        struct ResetUpdatingMgy<'a> {
            flag: &'a AtomicBool,
            app: AppHandle,
        }
        impl Drop for ResetUpdatingMgy<'_> {
            fn drop(&mut self) {
                self.flag.store(false, Ordering::SeqCst);
                let _ = self.app.emit("mgy-ops-changed", ());
            }
        }
        self.updating_mgy.store(true, Ordering::SeqCst);
        let _ = app.emit("mgy-ops-changed", ());
        let _reset_updating_mgy = ResetUpdatingMgy {
            flag: &self.updating_mgy,
            app: app.clone(),
        };

        let mut aborted_due_to_target_change = false;
        let update_outcome = {
            self.updating_binary.store(true, Ordering::SeqCst);
            let _reset_updating = FlagResetGuard(&self.updating_binary);

            if managed_target_to_restart.is_some() {
                self.stop_managed_locked(Some(app))?;
                thread::sleep(Duration::from_millis(300));
                self.ensure_not_shutting_down()?;
                // 停机等待结束后、启动更新器前先结束任何新配对等待，再绕开缓存核验规范路径、原生文件身份、检查序号与实时版本
                self.cancel_pair_wait();
                let mut post_check = self.revalidate_update_target(
                    expected_path,
                    expected_version,
                    expected_check_id,
                    require_checked,
                    Some(&current_identity),
                    &data_dir,
                );
                if matches!(post_check, Err(UpdateRevalidateError::Transient(_)))
                    && !self.shutting_down.load(Ordering::SeqCst)
                {
                    thread::sleep(Duration::from_millis(200));
                    post_check = self.revalidate_update_target(
                        expected_path,
                        expected_version,
                        expected_check_id,
                        require_checked,
                        Some(&current_identity),
                        &data_dir,
                    );
                }
                match post_check {
                    Ok((post_bin, post_identity, post_ver, post_source)) => self
                        .apply_mgy_update_locked(
                            app,
                            &post_bin,
                            Some(&post_identity),
                            expected_check_id,
                            require_checked,
                            &data_dir,
                            &post_ver,
                            &post_source,
                            clean_target_tag,
                            &net_cfg,
                        ),
                    Err(UpdateRevalidateError::TargetChanged(msg)) => {
                        aborted_due_to_target_change = true;
                        Ok(make_check_invalidated_view(
                            msg,
                            concrete_bin.to_string_lossy().to_string(),
                        ))
                    }
                    Err(UpdateRevalidateError::IdSuperseded(msg)) => {
                        // 仅检查 ID 被更新覆盖而目标程序文件身份未变化时，允许恢复启动原受管网关
                        let still_intact = FileIdentity::of_concrete(&concrete_bin)
                            .is_some_and(|id| id.matches(&current_identity));
                        aborted_due_to_target_change = !still_intact;
                        Ok(make_check_invalidated_view(
                            msg,
                            concrete_bin.to_string_lossy().to_string(),
                        ))
                    }
                    Err(UpdateRevalidateError::Transient(msg)) => {
                        let still_intact = FileIdentity::of_concrete(&concrete_bin)
                            .is_some_and(|id| id.matches(&current_identity));
                        aborted_due_to_target_change = !still_intact;
                        Err(msg)
                    }
                }
            } else {
                self.apply_mgy_update_locked(
                    app,
                    &concrete_bin,
                    Some(&current_identity),
                    expected_check_id,
                    require_checked,
                    &data_dir,
                    &cur_ver,
                    &fallback_source,
                    clean_target_tag,
                    &net_cfg,
                )
            }
        };

        // 退出替换保护后清空状态与二进制元数据缓存；仅当更新已生效或确认最新时，按所属 check_id 精确清理 checked_update，
        // 绝不误清并发或后续新建的检查快照
        *self.last_overview.lock().unwrap() = None;
        *self.binary_meta_cache.lock().unwrap() = None;
        if matches!(&update_outcome, Ok(res) if res.updated || res.up_to_date) {
            self.clear_checked_update_if_owned(expected_check_id);
        }

        // 若退出流程已经启动，不再重启受管网关，确保关闭过程立刻收敛
        if self.shutting_down.load(Ordering::SeqCst) {
            return Err("应用正在退出，已取消更新并停止恢复网关。".to_string());
        }

        match update_outcome {
            Ok(mut res) => {
                let skip_restart = aborted_due_to_target_change
                    || res.error_code.as_deref() == Some("windows_recovery_failed")
                    || (res.error_code.as_deref() == Some("check_invalidated")
                        && !FileIdentity::of_concrete(&concrete_bin)
                            .is_some_and(|id| id.matches(&current_identity)));
                if !skip_restart {
                    if let Some((orig_bin, orig_data_dir)) = managed_target_to_restart {
                        match self.start_managed_with_target_locked(
                            app,
                            Some((&orig_bin, &orig_data_dir)),
                        ) {
                            Ok(live) => {
                                let online =
                                    live.gateway_online || live.control_endpoint_unavailable;
                                res.gateway_running = online;
                                if !live.running_version.is_empty() {
                                    res.running_version = live.running_version.clone();
                                }
                                if res.updated && online {
                                    res.restart_required = false;
                                    let ver_label = if !res.running_version.is_empty() {
                                        res.running_version.as_str()
                                    } else {
                                        res.latest_version.as_str()
                                    };
                                    res.message =
                                        format!("已更新至 v{ver_label} 并自动重启网关生效。");
                                } else if res.updated {
                                    res.restart_required = true;
                                    res.message = format!(
                                        "已更新至 v{}，但网关状态尚未就绪，请手动检查并重启。",
                                        res.latest_version
                                    );
                                }
                            }
                            Err(restart_err) => {
                                res.gateway_running = false;
                                if res.updated {
                                    res.restart_required = true;
                                    res.message = format!(
                                        "程序已更新至 v{}，但自动重启网关失败：{restart_err}",
                                        res.latest_version
                                    );
                                } else {
                                    res.message = format!(
                                        "{}（恢复启动受管网关失败：{restart_err}）",
                                        res.message
                                    );
                                }
                            }
                        }
                    }
                }
                Ok(res)
            }
            Err(update_err) => {
                if aborted_due_to_target_change {
                    Err(update_err)
                } else if let Some((orig_bin, orig_data_dir)) = managed_target_to_restart {
                    match self.start_managed_with_target_locked(
                        app,
                        Some((&orig_bin, &orig_data_dir)),
                    ) {
                        Ok(_) => Err(format!("{update_err}（已自动恢复原受管网关运行）")),
                        Err(restart_err) => {
                            Err(format!("{update_err}（同时恢复启动原网关失败：{restart_err}）"))
                        }
                    }
                } else {
                    Err(update_err)
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn apply_mgy_update_locked(
        &self,
        app: &AppHandle,
        bin: &Path,
        orig_identity: Option<&FileIdentity>,
        expected_check_id: Option<u64>,
        require_checked_identity: bool,
        data_dir: &Path,
        cur_ver: &str,
        fallback_source: &str,
        target_tag: Option<&str>,
        net_cfg: &crate::updater::NetworkConfig,
    ) -> Result<UpdateApplyView, String> {
        self.ensure_not_shutting_down()?;
        let target_path_str = bin.to_string_lossy().to_string();

        // 在拉起更新器子进程的最后边界执行非阻塞复核（规范路径、原生文件身份与检查序号），收窄校验到 spawn 之间的窗口
        let launch_invalid_reason: Option<String> = (|| {
            let resolved = match self.resolve_mgy_binary_strict() {
                Ok(p) => canonicalize_binary_path(&p),
                Err(e) => return Some(e),
            };
            if !same_canonical_path(&resolved, bin) {
                return Some(format!(
                    "启动更新器前目标 mgy 路径已变更（当前 {}，校验时 {}），已中止更新，请重新检查更新。",
                    resolved.display(),
                    bin.display()
                ));
            }
            let Some(launch_id) = FileIdentity::of_concrete(&resolved) else {
                return Some(format!(
                    "启动更新器前目标 mgy 文件不可读取：{}，已中止更新，请重新检查更新。",
                    resolved.display()
                ));
            };
            if let Some(orig) = orig_identity {
                if !orig.matches(&launch_id) {
                    return Some(format!(
                        "启动更新器前目标 mgy 可执行文件已被替换（{}），已中止更新，请重新检查更新。",
                        resolved.display()
                    ));
                }
            }
            let snap = self.checked_update.lock().unwrap().clone();
            if require_checked_identity && snap.is_none() {
                return Some("更新检查状态已失效，请重新检查更新后再试。".to_string());
            }
            if let Some(ref s) = snap {
                if let Some(exp_cid) = expected_check_id {
                    if exp_cid == 0 || s.check_id != exp_cid {
                        return Some("当前更新检查结果已被新的检查覆盖，请重新检查更新。".to_string());
                    }
                }
                if !s.identity.matches(&launch_id) {
                    return Some(format!(
                        "启动更新器前目标 mgy 文件身份已与检查快照不一致（{}），已中止更新，请重新检查更新。",
                        resolved.display()
                    ));
                }
            }
            None
        })();
        if let Some(reason) = launch_invalid_reason {
            self.clear_checked_update_if_owned(expected_check_id);
            *self.binary_meta_cache.lock().unwrap() = None;
            return Ok(UpdateApplyView {
                updated: false,
                up_to_date: false,
                current_version: cur_ver.to_string(),
                latest_version: String::new(),
                checksum_verified: false,
                install_source: fallback_source.to_string(),
                upgrade_command: String::new(),
                gateway_running: false,
                running_version: String::new(),
                service_installed: false,
                restart_required: false,
                target_path: target_path_str,
                error_code: Some("check_invalidated".to_string()),
                message: reason,
            });
        }

        let cancel = Arc::new(AtomicBool::new(false));
        let done = Arc::new((Mutex::new(false), Condvar::new()));
        {
            let mut slot = self.active_update.lock().unwrap();
            if self.shutting_down.load(Ordering::SeqCst) {
                return Err("应用正在退出，已取消更新。".to_string());
            }
            *slot = Some(ActiveUpdateOp {
                cancel: Arc::clone(&cancel),
                done: Arc::clone(&done),
                target_bin: bin.to_path_buf(),
                orig_identity: orig_identity.cloned(),
            });
        }
        let _update_guard = ActiveUpdateGuard {
            slot: &self.active_update,
            done,
        };

        let mut args: Vec<&str> = vec!["update"];
        if let Some(tag) = target_tag {
            args.push("--version");
            args.push(tag);
        }

        let run_res = run_mgy_json_with_network(
            bin,
            &args,
            Some(data_dir),
            TIMEOUT_UPDATE_APPLY,
            Some("update"),
            Some(cancel.as_ref()),
            Some(net_cfg),
        );
        #[cfg(windows)]
        let mut windows_recovery_note: Option<String> = None;
        #[cfg(windows)]
        let mut windows_recovery_failed = false;
        #[cfg(windows)]
        if run_res.is_err() {
            if let Some(orig) = orig_identity {
                let mut old_os = bin.as_os_str().to_os_string();
                old_os.push(".old");
                let old_path = PathBuf::from(old_os);
                match recover_interrupted_windows_binary(bin, orig) {
                    WindowsBinaryRecovery::TargetPresent => {}
                    WindowsBinaryRecovery::Recovered => {
                        self.push_log(
                            Some(app),
                            "desktop",
                            "检测到更新器异常退出导致主程序缺失，已校验并从 .old 备份恢复原 mgy 可执行文件",
                        );
                        windows_recovery_note =
                            Some("已自动从 .old 备份恢复原 mgy 程序。".to_string());
                    }
                    WindowsBinaryRecovery::Failed(reason) => {
                        windows_recovery_failed = true;
                        let detail = format!(
                            "原程序 {} 缺失且从备份 {} 自动恢复失败：{reason}",
                            bin.display(),
                            old_path.display()
                        );
                        self.push_log(Some(app), "desktop", &detail);
                        windows_recovery_note = Some(detail);
                    }
                }
            }
        }
        match run_res {
            Ok(d) => {
                let updated = d.get("updated").and_then(Value::as_bool).unwrap_or(false);
                let up_to_date = d
                    .get("up_to_date")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let current_version = d
                    .get("current_version")
                    .and_then(Value::as_str)
                    .unwrap_or(cur_ver)
                    .to_string();
                let latest_version = d
                    .get("latest_version")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let checksum_verified = d
                    .get("checksum_verified")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let install_source = d
                    .get("install_source")
                    .and_then(Value::as_str)
                    .unwrap_or(fallback_source)
                    .to_string();
                let upgrade_command = d
                    .get("upgrade_command")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let gateway_running = d
                    .get("gateway_running")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let running_version = d
                    .get("running_version")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let service_installed = d
                    .get("service_installed")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let restart_required = d
                    .get("restart_required")
                    .and_then(Value::as_bool)
                    .unwrap_or(updated && gateway_running);

                if updated {
                    *self.binary_meta_cache.lock().unwrap() = None;
                    self.push_log(
                        Some(app),
                        "desktop",
                        &format!("mgy 已更新: v{current_version} -> v{latest_version}"),
                    );
                }

                let message = if updated {
                    if restart_required {
                        format!(
                            "已将 mgy 更新至 v{latest_version}（SHA-256 校验{}），重启网关后即可生效。",
                            if checksum_verified { "通过" } else { "已完成" }
                        )
                    } else {
                        format!("已将 mgy 更新至 v{latest_version}。")
                    }
                } else {
                    format!("当前已是最新版本 v{current_version}，无需更新。")
                };

                Ok(UpdateApplyView {
                    updated,
                    up_to_date,
                    current_version,
                    latest_version,
                    checksum_verified,
                    install_source,
                    upgrade_command,
                    gateway_running,
                    running_version,
                    service_installed,
                    restart_required,
                    target_path: target_path_str,
                    error_code: None,
                    message,
                })
            }
            Err(err) => {
                let details = err.details.as_ref();
                let install_source = details
                    .and_then(|d| d.get("install_source"))
                    .and_then(Value::as_str)
                    .unwrap_or(fallback_source)
                    .to_string();
                let upgrade_command = details
                    .and_then(|d| d.get("upgrade_command"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let gateway_running = details
                    .and_then(|d| d.get("gateway_running"))
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let running_version = details
                    .and_then(|d| d.get("running_version"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let service_installed = details
                    .and_then(|d| d.get("service_installed"))
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                #[allow(unused_mut)]
                let mut message = format_cli_error_message("更新 mgy", &err);
                #[allow(unused_mut)]
                let mut error_code = err.code;
                #[cfg(windows)]
                if let Some(note) = windows_recovery_note {
                    message = format!("{message}（{note}）");
                    if windows_recovery_failed {
                        error_code = "windows_recovery_failed".to_string();
                    }
                }
                Ok(UpdateApplyView {
                    updated: false,
                    up_to_date: false,
                    current_version: cur_ver.to_string(),
                    latest_version: String::new(),
                    checksum_verified: false,
                    install_source,
                    upgrade_command,
                    gateway_running,
                    running_version,
                    service_installed,
                    restart_required: false,
                    target_path: target_path_str,
                    error_code: Some(error_code),
                    message,
                })
            }
        }
    }
}

enum UpdateRevalidateError {
    TargetChanged(String),
    IdSuperseded(String),
    Transient(String),
}

fn has_cap(caps: &[String], target: &str) -> bool {
    caps.iter().any(|c| c == target)
}

/// 校验传递给 CLI 位置参数的 ID 令牌（拒绝以 `-` 开头或含非法字符，防止参数注入）
fn is_safe_cli_token(raw: &str) -> bool {
    !raw.is_empty()
        && raw.len() <= 128
        && !raw.starts_with('-')
        && raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
}

fn parse_endpoints(arr: &[Value]) -> Vec<EndpointInfo> {
    arr.iter()
        .filter_map(|item| {
            Some(EndpointInfo {
                endpoint_type: item.get("type")?.as_str()?.to_string(),
                url: item.get("url")?.as_str()?.to_string(),
            })
        })
        .collect()
}

fn parse_paired_devices(arr: &[Value]) -> Vec<PairedDeviceView> {
    arr.iter()
        .map(|d| PairedDeviceView {
            id: d
                .get("device_id")
                .or_else(|| d.get("id"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            name: d
                .get("device_name")
                .or_else(|| d.get("name"))
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .unwrap_or("未命名设备")
                .to_string(),
            platform: d
                .get("platform")
                .and_then(Value::as_str)
                .unwrap_or("unknown")
                .to_string(),
            created_at: d
                .get("created_at")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            last_seen_at: d
                .get("last_seen_at")
                .or_else(|| d.get("last_used_at"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            last_seen_ip: d
                .get("last_seen_ip")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            e2ee_ready: d
                .get("e2ee_ready")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        })
        .collect()
}

struct CapturedOutput {
    success: bool,
    exit_code: Option<i32>,
    stdout: String,
    stderr: String,
    truncated: bool,
}

enum StreamWaitErr {
    Cancelled,
    TimedOut,
}

/// 以 50ms 步进在截止时间内收集子进程输出流，确保流等待阶段同样可被取消信号立即打断
fn recv_stream_cancellable(
    rx: &mpsc::Receiver<Vec<u8>>,
    deadline: Instant,
    cancel_flag: Option<&AtomicBool>,
) -> Result<Vec<u8>, StreamWaitErr> {
    loop {
        if cancel_flag.is_some_and(|f| f.load(Ordering::SeqCst)) {
            return Err(StreamWaitErr::Cancelled);
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(StreamWaitErr::TimedOut);
        }
        let slice = remaining.min(Duration::from_millis(50));
        match rx.recv_timeout(slice) {
            Ok(bytes) => return Ok(bytes),
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(Vec::new()),
        }
    }
}

#[cfg(any(windows, test))]
#[derive(Debug, PartialEq, Eq)]
enum WindowsBinaryRecovery {
    TargetPresent,
    Recovered,
    Failed(String),
}

#[cfg(windows)]
fn move_file_without_overwrite(src: &Path, dst: &Path) -> Result<(), std::io::Error> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS, ERROR_FILE_EXISTS};
    use windows_sys::Win32::Storage::FileSystem::MoveFileW;

    let src_w: Vec<u16> = src
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let dst_w: Vec<u16> = dst
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let ok = unsafe { MoveFileW(src_w.as_ptr(), dst_w.as_ptr()) };
    if ok != 0 {
        return Ok(());
    }
    let code = unsafe { GetLastError() };
    if code == ERROR_ALREADY_EXISTS || code == ERROR_FILE_EXISTS {
        return Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "目标可执行文件已重新存在",
        ));
    }
    Err(std::io::Error::from_raw_os_error(code as i32))
}

#[cfg(all(not(windows), test))]
fn move_file_without_overwrite(src: &Path, dst: &Path) -> Result<(), std::io::Error> {
    // 原子硬链接到目标路径（若目标已存在则原子返回 AlreadyExists），成功后移除 .old 链接
    fs::hard_link(src, dst)?;
    let _ = fs::remove_file(src);
    Ok(())
}

/// Windows 下更新器异常退出/强停时的原子非覆盖校验回滚：
/// 每次重试均重新检查目标是否存在、`.old` 是否为普通文件且原生文件身份与更新前一致，并使用 MoveFileW 保证绝不覆盖重新出现的目标程序。
#[cfg(any(windows, test))]
fn recover_interrupted_windows_binary(
    target_bin: &Path,
    orig_identity: &FileIdentity,
) -> WindowsBinaryRecovery {
    let mut old_os = target_bin.as_os_str().to_os_string();
    old_os.push(".old");
    let old_path = PathBuf::from(old_os);
    let mut last_err = String::new();

    for attempt in 0..6 {
        if target_bin.exists() {
            return WindowsBinaryRecovery::TargetPresent;
        }
        let meta = match fs::symlink_metadata(&old_path) {
            Ok(m) => m,
            Err(err) => {
                return WindowsBinaryRecovery::Failed(format!(
                    "未找到备份文件 {}：{err}",
                    old_path.display()
                ));
            }
        };
        if !meta.file_type().is_file() {
            return WindowsBinaryRecovery::Failed(format!(
                "备份路径 {} 不是普通文件，已跳过恢复",
                old_path.display()
            ));
        }
        let Some(old_id) = FileIdentity::of_concrete(&old_path) else {
            return WindowsBinaryRecovery::Failed(format!(
                "无法读取备份文件 {} 的原生文件身份，已跳过恢复",
                old_path.display()
            ));
        };
        if !orig_identity.matches_same_file_contents(&old_id) {
            return WindowsBinaryRecovery::Failed(format!(
                "备份文件 {} 与更新前原程序文件身份不一致，已拒绝覆盖恢复",
                old_path.display()
            ));
        }

        match move_file_without_overwrite(&old_path, target_bin) {
            Ok(()) => return WindowsBinaryRecovery::Recovered,
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
                return WindowsBinaryRecovery::TargetPresent;
            }
            Err(err) => {
                last_err = err.to_string();
                if attempt < 5 {
                    thread::sleep(Duration::from_millis(50));
                }
            }
        }
    }
    if target_bin.exists() {
        return WindowsBinaryRecovery::TargetPresent;
    }
    WindowsBinaryRecovery::Failed(format!(
        "原子恢复 {} -> {} 失败：{last_err}",
        old_path.display(),
        target_bin.display()
    ))
}

/// 带超时、可中断信号、进程组/Job 隔离与限时流回收的隐藏子进程执行器（防止孙进程继承管道拖死清理）
fn run_command_with_timeout_cancellable(
    mut cmd: Command,
    timeout: Duration,
    max_bytes: u64,
    cancel_flag: Option<&AtomicBool>,
) -> Result<CapturedOutput, CliJsonError> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(unix)]
    unsafe {
        cmd.pre_exec(|| {
            let _ = libc::setpgid(0, 0);
            Ok(())
        });
    }

    if cancel_flag.is_some_and(|f| f.load(Ordering::SeqCst)) {
        return Err(CliJsonError {
            code: "cancelled".to_string(),
            message: "操作已被中断".to_string(),
            retry_after_seconds: None,
            details: None,
        });
    }

    let mut child = cmd.spawn().map_err(|e| CliJsonError {
        code: "spawn_error".to_string(),
        message: format!("无法启动 mgy 进程: {e}"),
        retry_after_seconds: None,
        details: None,
    })?;

    #[cfg(windows)]
    let job_guard = attach_kill_on_close_job(&child).ok();

    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let (out_tx, out_rx) = mpsc::channel();
    let (err_tx, err_rx) = mpsc::channel();

    thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(p) = stdout_pipe {
            let _ = p.take(max_bytes + 1).read_to_end(&mut buf);
        }
        let _ = out_tx.send(buf);
    });
    thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(p) = stderr_pipe {
            let _ = p.take(max_bytes + 1).read_to_end(&mut buf);
        }
        let _ = err_tx.send(buf);
    });

    enum WaitStop {
        Exited(std::process::ExitStatus),
        Cancelled,
        TimedOut,
    }

    let deadline = Instant::now() + timeout;
    let stop = loop {
        match child.try_wait() {
            Ok(Some(st)) => break WaitStop::Exited(st),
            Ok(None) => {
                if cancel_flag.is_some_and(|f| f.load(Ordering::SeqCst)) {
                    terminate_and_reap_child(&mut child);
                    break WaitStop::Cancelled;
                }
                if Instant::now() >= deadline {
                    terminate_and_reap_child(&mut child);
                    break WaitStop::TimedOut;
                }
                thread::sleep(Duration::from_millis(25));
            }
            Err(_) => {
                terminate_and_reap_child(&mut child);
                break WaitStop::TimedOut;
            }
        }
    };

    let exit_status = match stop {
        WaitStop::Exited(st) => st,
        WaitStop::Cancelled => {
            #[cfg(windows)]
            drop(job_guard);
            let _ = out_rx.recv_timeout(Duration::from_millis(120));
            let _ = err_rx.recv_timeout(Duration::from_millis(120));
            return Err(CliJsonError {
                code: "cancelled".to_string(),
                message: "操作已被中断".to_string(),
                retry_after_seconds: None,
                details: None,
            });
        }
        WaitStop::TimedOut => {
            #[cfg(windows)]
            drop(job_guard);
            let _ = out_rx.recv_timeout(Duration::from_millis(120));
            let _ = err_rx.recv_timeout(Duration::from_millis(120));
            return Err(CliJsonError {
                code: "timeout".to_string(),
                message: format!("mgy 命令执行超时（>{} 秒）", timeout.as_secs()),
                retry_after_seconds: None,
                details: None,
            });
        }
    };

    // 将同一截止时间与取消信号延伸至输出流收集，防止继承 stdout/stderr 的孙进程阻塞退出或超时清理
    let out_bytes = match recv_stream_cancellable(&out_rx, deadline, cancel_flag) {
        Ok(b) => b,
        Err(StreamWaitErr::Cancelled) => {
            #[cfg(unix)]
            kill_unix_process_group(child.id());
            #[cfg(windows)]
            drop(job_guard);
            return Err(CliJsonError {
                code: "cancelled".to_string(),
                message: "操作已被中断".to_string(),
                retry_after_seconds: None,
                details: None,
            });
        }
        Err(StreamWaitErr::TimedOut) => {
            #[cfg(unix)]
            kill_unix_process_group(child.id());
            #[cfg(windows)]
            drop(job_guard);
            return Err(CliJsonError {
                code: "timeout".to_string(),
                message: format!("等待 mgy 标准输出关闭超时（>{} 秒）", timeout.as_secs()),
                retry_after_seconds: None,
                details: None,
            });
        }
    };
    let err_bytes = match recv_stream_cancellable(&err_rx, deadline, cancel_flag) {
        Ok(b) => b,
        Err(StreamWaitErr::Cancelled) => {
            #[cfg(unix)]
            kill_unix_process_group(child.id());
            #[cfg(windows)]
            drop(job_guard);
            return Err(CliJsonError {
                code: "cancelled".to_string(),
                message: "操作已被中断".to_string(),
                retry_after_seconds: None,
                details: None,
            });
        }
        Err(StreamWaitErr::TimedOut) => {
            #[cfg(unix)]
            kill_unix_process_group(child.id());
            #[cfg(windows)]
            drop(job_guard);
            return Err(CliJsonError {
                code: "timeout".to_string(),
                message: format!("等待 mgy 错误输出关闭超时（>{} 秒）", timeout.as_secs()),
                retry_after_seconds: None,
                details: None,
            });
        }
    };
    let truncated = out_bytes.len() as u64 > max_bytes || err_bytes.len() as u64 > max_bytes;

    Ok(CapturedOutput {
        success: exit_status.success(),
        exit_code: exit_status.code(),
        stdout: String::from_utf8_lossy(&out_bytes).to_string(),
        stderr: String::from_utf8_lossy(&err_bytes).to_string(),
        truncated,
    })
}

fn run_command_with_timeout(
    cmd: Command,
    timeout: Duration,
    max_bytes: u64,
) -> Result<CapturedOutput, CliJsonError> {
    run_command_with_timeout_cancellable(cmd, timeout, max_bytes, None)
}

/// 调用官方 `mgy <args...> [--data-dir <dir>] --json` 并按 v1 信封严格校验解析结果
fn run_mgy_json(
    bin: &Path,
    args: &[&str],
    data_dir: Option<&Path>,
    timeout: Duration,
    expected_cmd: Option<&str>,
) -> Result<Value, CliJsonError> {
    run_mgy_json_cancellable(bin, args, data_dir, timeout, expected_cmd, None)
}

fn run_mgy_json_cancellable(
    bin: &Path,
    args: &[&str],
    data_dir: Option<&Path>,
    timeout: Duration,
    expected_cmd: Option<&str>,
    cancel_flag: Option<&AtomicBool>,
) -> Result<Value, CliJsonError> {
    run_mgy_json_with_network(bin, args, data_dir, timeout, expected_cmd, cancel_flag, None)
}

fn run_mgy_json_with_network(
    bin: &Path,
    args: &[&str],
    data_dir: Option<&Path>,
    timeout: Duration,
    expected_cmd: Option<&str>,
    cancel_flag: Option<&AtomicBool>,
    net_cfg: Option<&crate::updater::NetworkConfig>,
) -> Result<Value, CliJsonError> {
    let mut cmd = Command::new(bin);
    cmd.args(args);
    if let Some(dir) = data_dir {
        cmd.arg("--data-dir")
            .arg(dir)
            .env("MULTIGRAVITY_DATA_DIR", dir);
    }
    if let Some(explicit_env) = resolve_explicit_env_override() {
        cmd.env("MULTIGRAVITY_ENV", explicit_env);
    }
    if let Some(cfg) = net_cfg {
        crate::updater::apply_proxy_env_to_command(&mut cmd, cfg).map_err(|msg| CliJsonError {
            code: "invalid_argument".to_string(),
            message: msg,
            retry_after_seconds: None,
            details: None,
        })?;
    }
    cmd.arg("--json");

    let output = run_command_with_timeout_cancellable(cmd, timeout, MAX_CLI_STREAM_BYTES, cancel_flag)?;
    if output.truncated {
        return Err(CliJsonError {
            code: "internal_error".to_string(),
            message: "mgy 输出超过安全大小上限，已中止解析".to_string(),
            retry_after_seconds: None,
            details: None,
        });
    }

    let raw = output.stdout.trim();
    if raw.is_empty() {
        let stderr_trim = output.stderr.trim();
        let is_legacy_flag_err = stderr_trim.contains("flag provided but not defined: -json")
            || stderr_trim.contains("unknown flag: --json");
        return Err(CliJsonError {
            code: if is_legacy_flag_err {
                "legacy_cli".to_string()
            } else {
                "internal_error".to_string()
            },
            message: if stderr_trim.is_empty() {
                format!(
                    "mgy 未返回有效 JSON 输出 (exit={:?})",
                    output.exit_code
                )
            } else {
                sanitize_log_line(stderr_trim)
            },
            retry_after_seconds: None,
            details: None,
        });
    }

    // 若返回的是明显非 JSON 文本（如旧版 `Multigravity (mgy) 1.3.3`），标记为 non_json_output 以便上层精准识别旧版
    if !raw.starts_with('{') && !raw.lines().any(|l| l.trim_start().starts_with('{')) {
        return Err(CliJsonError {
            code: "non_json_output".to_string(),
            message: "mgy 返回非 JSON 文本输出".to_string(),
            retry_after_seconds: None,
            details: None,
        });
    }

    let parsed = parse_cli_json_envelope(raw, expected_cmd)?;
    if !output.success {
        return Err(CliJsonError {
            code: "internal_error".to_string(),
            message: format!("mgy 返回 ok:true 但退出码异常 ({:?})", output.exit_code),
            retry_after_seconds: None,
            details: None,
        });
    }
    Ok(parsed)
}

fn parse_cli_json_envelope(raw: &str, expected_cmd: Option<&str>) -> Result<Value, CliJsonError> {
    let line = raw
        .lines()
        .rev()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("");
    let v: Value = serde_json::from_str(line).map_err(|e| CliJsonError {
        code: "internal_error".to_string(),
        message: format!("解析 mgy JSON 输出失败: {e}"),
        retry_after_seconds: None,
        details: None,
    })?;

    if v.get("schema_version").and_then(Value::as_u64) != Some(1) {
        return Err(CliJsonError {
            code: "internal_error".to_string(),
            message: "mgy JSON 信封版本不受支持（缺少 schema_version=1）".to_string(),
            retry_after_seconds: None,
            details: None,
        });
    }

    if let Some(expected) = expected_cmd {
        let actual = v.get("command").and_then(Value::as_str).unwrap_or("");
        if actual != expected {
            return Err(CliJsonError {
                code: "internal_error".to_string(),
                message: format!("mgy JSON 信封命令不匹配（期望 {expected}，实际 {actual}）"),
                retry_after_seconds: None,
                details: None,
            });
        }
    }

    if v.get("ok").and_then(Value::as_bool) == Some(true) {
        let data = v.get("data").cloned().unwrap_or(Value::Null);
        if data.is_null() {
            return Err(CliJsonError {
                code: "internal_error".to_string(),
                message: "mgy JSON 响应缺少 data 载荷".to_string(),
                retry_after_seconds: None,
                details: None,
            });
        }
        return Ok(data);
    }

    let err_obj = v.get("error");
    let code = err_obj
        .and_then(|e| e.get("code"))
        .and_then(Value::as_str)
        .unwrap_or("internal_error")
        .to_string();
    let message = err_obj
        .and_then(|e| e.get("message"))
        .and_then(Value::as_str)
        .unwrap_or("操作失败")
        .to_string();
    let retry_after_seconds = err_obj
        .and_then(|e| e.get("retry_after_seconds"))
        .and_then(Value::as_u64);
    let details = err_obj.and_then(|e| e.get("details")).cloned();

    Err(CliJsonError {
        code,
        message,
        retry_after_seconds,
        details,
    })
}

fn format_cli_error_message(action: &str, err: &CliJsonError) -> String {
    match err.code.as_str() {
        "gateway_offline" => format!("{action}失败：本地网关当前未运行，请先启动网关。"),
        "unauthorized" => {
            format!("{action}失败：管理员令牌校验未通过，请检查数据目录中的 admin_token。")
        }
        "not_found" => format!("{action}失败：目标设备或配对会话不存在（可能已被移除或过期）。"),
        "rate_limited" => {
            let sec = err.retry_after_seconds.unwrap_or(60);
            format!("{action}过于频繁，请等待 {sec} 秒后重试。")
        }
        "package_managed" => {
            let src = err
                .details
                .as_ref()
                .and_then(|d| d.get("install_source"))
                .and_then(Value::as_str)
                .unwrap_or("包管理器");
            let cmd = err
                .details
                .as_ref()
                .and_then(|d| d.get("upgrade_command"))
                .and_then(Value::as_str)
                .unwrap_or("");
            if cmd.is_empty() {
                format!("当前 mgy 由 {src} 管理，请使用对应包管理器升级。")
            } else {
                format!("当前 mgy 由 {src} 管理，请在终端执行 `{cmd}` 完成升级。")
            }
        }
        "binary_locked" => {
            let detail = err.message.trim();
            if detail.is_empty() {
                "目标 mgy.exe 或其 .old 备份文件正在被运行中的进程占用，请先停止占用进程后再更新。"
                    .to_string()
            } else {
                format!("目标 mgy.exe 或其 .old 备份文件被占用，请先停止相关网关进程后重试（{detail}）。")
            }
        }
        "elevation_required" => {
            format!("{action}需要管理员权限（当前目标由系统高权限服务或受保护目录托管）。")
        }
        "conflict" => format!("{action}受阻（冲突）：{}", err.message),
        "timeout" => format!("{action}超时，请稍后重试。"),
        "network_error" => format!("{action}失败：网络或代理连接异常，请检查网络设置后重试。"),
        _ => format!("{action}失败：{}", err.message),
    }
}

const MAX_SINGLE_LOG_LINE_BYTES: usize = 16 * 1024;

/// 读取带单行字节上限的原始字节行（超长行排空至换行并标记截断，遇到非法 UTF-8 时宽松替换，不中止管道读取）
fn read_bounded_log_line<R: BufRead>(reader: &mut R) -> Option<String> {
    let mut line_bytes: Vec<u8> = Vec::new();
    let mut truncated = false;
    let mut saw_any = false;

    loop {
        let avail = match reader.fill_buf() {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        };
        if avail.is_empty() {
            break;
        }
        saw_any = true;

        let newline_pos = avail.iter().position(|&b| b == b'\n');
        let consume_len = match newline_pos {
            Some(pos) => pos + 1,
            None => avail.len(),
        };

        if !truncated {
            let chunk = &avail[..consume_len];
            let remaining = MAX_SINGLE_LOG_LINE_BYTES.saturating_sub(line_bytes.len());
            if chunk.len() <= remaining {
                line_bytes.extend_from_slice(chunk);
            } else {
                line_bytes.extend_from_slice(&chunk[..remaining]);
                truncated = true;
            }
        }

        reader.consume(consume_len);
        if newline_pos.is_some() {
            break;
        }
    }

    if !saw_any {
        return None;
    }

    let mut text = String::from_utf8_lossy(&line_bytes)
        .trim_end_matches(&['\r', '\n'][..])
        .to_string();
    if truncated {
        text.push_str(" ...[truncated]");
    }
    Some(text)
}

fn pump_pipe<R: std::io::Read>(
    reader: R,
    stream: &str,
    log_store: Arc<Mutex<LogStore>>,
    app: AppHandle,
) {
    let mut buf = BufReader::new(reader);
    while let Some(cleaned) = read_bounded_log_line(&mut buf) {
        if cleaned.is_empty() {
            continue;
        }
        let level = infer_log_level(&cleaned, stream);
        let safe_msg = sanitize_log_line(&cleaned);
        let entry = {
            let mut store = log_store.lock().unwrap();
            let seq = store.next_seq;
            store.next_seq += 1;
            let entry = LogEntry {
                seq,
                timestamp: Utc::now().format("%H:%M:%S").to_string(),
                stream: stream.to_string(),
                level,
                message: safe_msg,
            };
            if store.ring.len() >= MAX_LOG_LINES {
                store.ring.pop_front();
            }
            store.ring.push_back(entry.clone());
            entry
        };
        let _ = app.emit("mgy-log", &entry);
    }
}

fn infer_log_level(msg: &str, stream: &str) -> String {
    let trimmed = msg.trim();
    if trimmed.starts_with('{') {
        if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(trimmed) {
            for key in ["level", "lvl", "severity"] {
                if let Some(raw) = map.get(key).and_then(Value::as_str) {
                    let lv = raw.trim().to_ascii_lowercase();
                    if matches!(lv.as_str(), "error" | "err" | "fatal" | "panic" | "dpanic") {
                        return "error".to_string();
                    }
                    if matches!(lv.as_str(), "warn" | "warning") {
                        return "warn".to_string();
                    }
                    if matches!(lv.as_str(), "info" | "debug" | "trace") {
                        return "info".to_string();
                    }
                }
            }
        }
    }

    let lower = msg.to_ascii_lowercase();
    if lower.contains("[error]")
        || lower.contains("level=error")
        || lower.contains("panic:")
        || msg.contains("❌")
    {
        "error".to_string()
    } else if lower.contains("[warn]")
        || lower.contains("level=warn")
        || lower.contains("warning")
        || msg.contains("⚠️")
    {
        "warn".to_string()
    } else if stream == "stderr" && (lower.contains("err=") || lower.contains("failed")) {
        "warn".to_string()
    } else {
        "info".to_string()
    }
}

fn is_sensitive_json_key(key: &str) -> bool {
    let k = key.trim().to_ascii_lowercase();
    matches!(k.as_str(), "code" | "pk" | "token" | "secret" | "password" | "authorization")
        || k.contains("token")
        || k.contains("secret")
        || k.contains("password")
        || k.contains("api_key")
        || k.contains("apikey")
        || k.contains("private_key")
        || k.contains("pair_code")
}

fn redact_json_value(val: &mut Value) {
    match val {
        Value::Object(map) => {
            for (k, v) in map.iter_mut() {
                if is_sensitive_json_key(k) {
                    if !v.is_null() {
                        *v = Value::String("<redacted>".to_string());
                    }
                } else {
                    redact_json_value(v);
                }
            }
        }
        Value::Array(arr) => {
            for item in arr.iter_mut() {
                redact_json_value(item);
            }
        }
        Value::String(s) => {
            let cleaned = sanitize_log_text(s);
            if cleaned != *s {
                *s = cleaned;
            }
        }
        _ => {}
    }
}

fn find_quoted_end(s: &str, quote_pos: usize, quote_ch: char) -> usize {
    let mut escaped = false;
    for (off, ch) in s[quote_pos + quote_ch.len_utf8()..].char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' {
            escaped = true;
            continue;
        }
        if ch == quote_ch {
            return quote_pos + quote_ch.len_utf8() + off;
        }
    }
    s.len()
}

fn sanitize_log_text(line: &str) -> String {
    let mut s = line.to_string();
    const MARKERS: &[&str] = &[
        "bearer ",
        "admin_token=",
        "access_token=",
        "device_token=",
        "token=",
        "code=",
        "pk=",
        "\"admin_token\":",
        "\"device_token\":",
        "\"access_token\":",
        "\"token\":",
        "\"code\":",
        "\"pk\":",
        "\"authorization\":",
        "\"secret\":",
        "\"password\":",
    ];
    for marker in MARKERS {
        let mut search_from = 0usize;
        while search_from < s.len() {
            let lower_tail = s[search_from..].to_ascii_lowercase();
            let Some(rel_idx) = lower_tail.find(marker) else {
                break;
            };
            let mut start = search_from + rel_idx + marker.len();
            if marker.ends_with(':') {
                while start < s.len() {
                    let ch = s[start..].chars().next().unwrap();
                    if ch.is_whitespace() {
                        start += ch.len_utf8();
                    } else {
                        break;
                    }
                }
            }
            if start >= s.len() {
                break;
            }

            let first_ch = s[start..].chars().next().unwrap();
            let (val_start, val_end, next_after) = if first_ch == '"' || first_ch == '\'' {
                let inner_start = start + first_ch.len_utf8();
                let inner_end = find_quoted_end(&s, start, first_ch);
                let after = if inner_end < s.len() {
                    inner_end + first_ch.len_utf8()
                } else {
                    inner_end
                };
                (inner_start, inner_end, after)
            } else {
                let end = s[start..]
                    .find(|c: char| {
                        c.is_whitespace() || matches!(c, '&' | '"' | '\'' | ',' | ';' | ')' | ']' | '}')
                    })
                    .map(|off| start + off)
                    .unwrap_or(s.len());
                (start, end, end)
            };

            if val_start >= val_end {
                let step = s[start..].chars().next().map(char::len_utf8).unwrap_or(1);
                search_from = next_after.max(start + step);
                continue;
            }
            if &s[val_start..val_end] == "<redacted>" {
                search_from = next_after;
                continue;
            }
            s.replace_range(val_start..val_end, "<redacted>");
            let delta = "<redacted>".len() as isize - (val_end - val_start) as isize;
            search_from = (next_after as isize + delta).max(0) as usize;
        }
    }
    s
}

/// 脱敏日志行：优先解析结构化 JSON 递归遮盖敏感字段，再处理文本/引号/转义凭据
fn sanitize_log_line(line: &str) -> String {
    let trimmed = line.trim();
    if trimmed.starts_with('{') {
        if let Ok(mut parsed) = serde_json::from_str::<Value>(trimmed) {
            redact_json_value(&mut parsed);
            if let Ok(serialized) = serde_json::to_string(&parsed) {
                return serialized;
            }
        }
    }
    sanitize_log_text(line)
}

fn apply_cli_status_json(overview: &mut GatewayOverview, d: &Value) {
    let state_str = d.get("state").and_then(Value::as_str).unwrap_or("");
    if let Some(arr) = d.get("warnings").and_then(Value::as_array) {
        overview.warnings = arr
            .iter()
            .filter_map(Value::as_str)
            .map(String::from)
            .collect();
    }
    let has_no_loopback = overview
        .warnings
        .iter()
        .any(|w| w == "no_loopback_control_endpoint")
        || d.get("reason_code").and_then(Value::as_str) == Some("no_loopback_control_endpoint");
    overview.gateway_online = state_str == "online";
    overview.control_endpoint_unavailable = !overview.gateway_online && has_no_loopback;
    overview.running_version = d
        .get("running_version")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    overview.gateway_id = d
        .get("gateway_id")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    overview.gateway_name = d
        .get("gateway_name")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    overview.e2ee_enabled = d
        .get("e2ee_enabled")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if let Some(listen) = d.get("listen") {
        if let Some(h) = listen.get("host").and_then(Value::as_str) {
            overview.listen_host = h.to_string();
            if overview.control_endpoint_unavailable && !h.trim().is_empty() {
                overview.effective_bind_host = h.trim().to_string();
            }
        }
        if let Some(p) = listen.get("port").and_then(Value::as_u64) {
            overview.listen_port = p as u16;
        }
        if let Some(u) = listen.get("probe_url").and_then(Value::as_str) {
            if !u.trim().is_empty() {
                overview.workbench_url = format!("{}/", u.trim_end_matches('/'));
            } else if overview.control_endpoint_unavailable {
                overview.workbench_url.clear();
            }
        } else if overview.control_endpoint_unavailable {
            overview.workbench_url.clear();
        }
    }
    if let Some(up) = d.get("upstream") {
        overview.upstream_state = up
            .get("state")
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_string();
        overview.upstream_reason = up
            .get("reason_code")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        overview.upstream_port = up.get("port").and_then(Value::as_u64).unwrap_or(0) as u16;
        overview.upstream_version = up
            .get("version")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
    }
    if let Some(svc) = d.get("service").filter(|v| !v.is_null()) {
        overview.service_installed = svc
            .get("installed")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        overview.service_running = svc
            .get("running")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        overview.service_backend = svc
            .get("backend")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        overview.service_name = svc
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
    }
    if let Some(arr) = d.get("endpoints").and_then(Value::as_array) {
        overview.endpoints = parse_endpoints(arr);
    }
    overview.paired_device_count = d
        .get("paired_device_count")
        .and_then(Value::as_u64)
        .map(|n| n as usize);
    if let Some(lan) = d.get("lan") {
        overview.trust_lan = lan
            .get("trust_lan")
            .and_then(Value::as_bool)
            .unwrap_or(overview.trust_lan);
        if let Some(src) = lan.get("source").and_then(Value::as_str) {
            if !src.trim().is_empty() {
                overview.lan_trust_source = src.trim().to_string();
            }
        }
    }
}

fn run_hidden_command(
    bin: &Path,
    args: &[&str],
    data_dir: Option<&Path>,
    timeout: Duration,
) -> Result<String, String> {
    let mut cmd = Command::new(bin);
    cmd.args(args);
    if let Some(dir) = data_dir {
        cmd.env("MULTIGRAVITY_DATA_DIR", dir);
    }
    if let Some(explicit_env) = resolve_explicit_env_override() {
        cmd.env("MULTIGRAVITY_ENV", explicit_env);
    }
    let output = run_command_with_timeout(cmd, timeout, MAX_CLI_STREAM_BYTES)
        .map_err(|e| e.message)?;
    if !output.success {
        let err_msg = if !output.stderr.trim().is_empty() {
            output.stderr.trim().to_string()
        } else if !output.stdout.trim().is_empty() {
            output.stdout.trim().to_string()
        } else {
            format!("命令执行失败 (exit={:?})", output.exit_code)
        };
        return Err(sanitize_log_line(&err_msg));
    }
    if !output.stdout.trim().is_empty() {
        Ok(output.stdout)
    } else {
        Ok(output.stderr)
    }
}

fn detect_install_source_from_path(path: &Path) -> String {
    let lower = path.to_string_lossy().to_ascii_lowercase();
    if lower.contains("microsoft\\winget") || lower.contains("microsoft/winget") {
        "winget".to_string()
    } else if lower.contains("/homebrew/") || lower.contains("/cellar/") {
        "homebrew".to_string()
    } else {
        "standalone".to_string()
    }
}

/// 解析可执行文件的规范真实路径（跟随符号链接），若文件不存在则回退到绝对路径
fn canonicalize_binary_path(path: &Path) -> PathBuf {
    let abs = absolutize_path(path.to_path_buf());
    fs::canonicalize(&abs).unwrap_or(abs)
}

#[cfg(windows)]
fn canonical_windows_key(raw: &str) -> String {
    let norm = normalize_windows_exe_path(raw);
    let mut chars = norm.chars();
    match (chars.next(), chars.next()) {
        (Some(d), Some(':')) if d.is_ascii_alphabetic() => {
            let mut out = String::with_capacity(norm.len());
            out.push(d.to_ascii_uppercase());
            out.push(':');
            out.push_str(chars.as_str());
            out
        }
        _ => norm,
    }
}

fn same_canonical_path(a: &Path, b: &Path) -> bool {
    #[cfg(windows)]
    {
        // fs::canonicalize 在 Windows 上通过 GetFinalPathNameByHandleW 已经归一化大小写不敏感目录的磁盘真实大小写，
        // 仅统一盘符大小写与前缀即可兼容大小写敏感 NTFS 目录，不会把 Work 与 work 混为一谈
        canonical_windows_key(&a.to_string_lossy()) == canonical_windows_key(&b.to_string_lossy())
    }
    #[cfg(not(windows))]
    {
        // macOS 与 Linux 上 canonicalize 已归一化大小写敏感/不敏感卷的真实路径，精确比对避免在区分大小写 APFS 卷上混淆不同文件
        a == b
    }
}

/// 读取 `<data_dir>/runtime.json` 核实外部实例真实监听主机（拒绝符号链接，严格校验 schema_version、端口与 gateway_id）
fn read_verified_runtime_bind_host(
    data_dir: &Path,
    gateway_id: &str,
    listen_port: u16,
) -> Option<String> {
    let runtime_path = data_dir.join("runtime.json");
    let meta = fs::symlink_metadata(&runtime_path).ok()?;
    if !meta.file_type().is_file() {
        return None;
    }
    let raw = fs::read_to_string(&runtime_path).ok()?;
    let v: Value = serde_json::from_str(&raw).ok()?;
    if v.get("schema_version").and_then(Value::as_u64) != Some(1) {
        return None;
    }
    let rt_port = v.get("listen_port").and_then(Value::as_u64).unwrap_or(0) as u16;
    if listen_port > 0 && rt_port != listen_port {
        return None;
    }
    let expected_gid = gateway_id.trim();
    if expected_gid.is_empty() {
        return None;
    }
    let rt_gid = v
        .get("gateway_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    if rt_gid != expected_gid {
        return None;
    }
    let rt_host = v
        .get("listen_host")
        .and_then(Value::as_str)
        .map(|s| s.trim().to_string())?;
    Some(rt_host)
}

/// 严格归一化应用偏好中的显式路径为绝对路径（含 Windows 盘符相对路径），确保跨目录/自启启动稳定一致
fn normalize_preferences(mut prefs: AppPreferences) -> Result<AppPreferences, String> {
    prefs.mgy_path = match prefs.mgy_path {
        Some(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                None
            } else {
                let abs = absolutize_path_strict(PathBuf::from(trimmed))?;
                Some(abs.to_string_lossy().to_string())
            }
        }
        None => None,
    };
    prefs.custom_data_dir = match prefs.custom_data_dir {
        Some(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                None
            } else {
                let abs = absolutize_path_strict(PathBuf::from(trimmed))?;
                Some(abs.to_string_lossy().to_string())
            }
        }
        None => None,
    };
    prefs.theme_mode = match prefs.theme_mode {
        Some(raw) => match raw.trim() {
            "" => None,
            "system" => Some("system".to_string()),
            "light" => Some("light".to_string()),
            "dark" => Some("dark".to_string()),
            _ => None,
        },
        None => None,
    };
    prefs.language = prefs
        .language
        .as_deref()
        .and_then(normalize_language_mode)
        .map(str::to_string);
    let mode_norm = prefs.proxy_mode.trim().to_ascii_lowercase();
    prefs.proxy_mode = match mode_norm.as_str() {
        "" | "system" => "system".to_string(),
        "direct" => "direct".to_string(),
        "custom" => "custom".to_string(),
        other => return Err(format!("不支持的代理模式：{other}")),
    };
    prefs.custom_proxy_url = match prefs.custom_proxy_url {
        Some(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(crate::updater::validate_custom_proxy_url(trimmed)
                    .map_err(|err| format!("[desktop:invalid_proxy] {err}"))?)
            }
        }
        None => None,
    };
    prefs.github_mirror_url = match prefs.github_mirror_url {
        Some(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(crate::updater::validate_github_mirror_url(trimmed)?)
            }
        }
        None => None,
    };
    Ok(prefs)
}

pub(crate) fn normalize_language_mode(raw: &str) -> Option<&'static str> {
    let tag = raw.split(['.', '@']).next()?.trim().to_ascii_lowercase().replace('_', "-");
    let mut parts = tag.split('-');
    match parts.next()? {
        "system" if tag == "system" => Some("system"),
        "en" => Some("en"),
        "zh" => {
            let has_script = |choices: &[&str]| parts.clone().any(|part| choices.contains(&part));
            let traditional = has_script(&["hant", "cht", "traditional"])
                || (!has_script(&["hans", "chs", "simplified"]) && has_script(&["tw", "hk", "mo"]));
            Some(if traditional { "zh-Hant" } else { "zh-CN" })
        }
        "ja" => Some("ja"),
        "tr" => Some("tr"),
        "vi" => Some("vi"),
        "ko" => Some("ko"),
        "pt" | "ptbr" => Some("pt-BR"),
        "ru" => Some("ru"),
        "es" => Some("es"),
        "de" => Some("de"),
        "fr" => Some("fr"),
        "id" | "in" => Some("id"),
        "th" => Some("th"),
        "it" => Some("it"),
        "pl" => Some("pl"),
        "ar" => Some("ar"),
        "uk" => Some("uk"),
        "he" | "iw" => Some("he"),
        "ms" => Some("ms"),
        _ => None,
    }
}

pub fn discover_mgy_binary() -> Option<PathBuf> {
    let bin_name = if cfg!(windows) { "mgy.exe" } else { "mgy" };

    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let local = dir.join(bin_name);
            if local.is_file() {
                return Some(local);
            }
        }
    }

    if let Ok(path_var) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join(bin_name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }

    let mut fallbacks: Vec<PathBuf> = Vec::new();
    if let Ok(home) = std::env::var("USERPROFILE").or_else(|_| std::env::var("HOME")) {
        let h = PathBuf::from(home);
        fallbacks.push(h.join(".local").join("bin").join(bin_name));
    }
    #[cfg(windows)]
    {
        if let Ok(local_app) = std::env::var("LOCALAPPDATA") {
            fallbacks.push(
                PathBuf::from(&local_app)
                    .join("Microsoft")
                    .join("WindowsApps")
                    .join(bin_name),
            );
        }
    }
    #[cfg(not(windows))]
    {
        fallbacks.push(PathBuf::from("/opt/homebrew/bin").join(bin_name));
        fallbacks.push(PathBuf::from("/usr/local/bin").join(bin_name));
    }
    let managed = managed_mgy_bin_path();
    if !fallbacks.iter().any(|p| p == &managed) {
        fallbacks.push(managed);
    }
    let managed_fallback = managed_mgy_fallback_bin_path();
    if !fallbacks.iter().any(|p| p == &managed_fallback) {
        fallbacks.push(managed_fallback);
    }
    fallbacks.into_iter().find(|p| p.is_file())
}

/// 跨平台托管 mgy 的用户级兜底路径：统一落盘于当前用户 `~/.multigravity/bin/mgy(.exe)`，与官方 mgy 用户体系对齐
pub fn managed_mgy_fallback_bin_path() -> PathBuf {
    let bin_name = if cfg!(windows) { "mgy.exe" } else { "mgy" };
    resolve_default_unprofiled_data_dir().join("bin").join(bin_name)
}

/// 计算本桌面端托管下载官方 mgy 的默认落盘路径：
/// Windows 可写安装/便携目录优先与 exe 同目录；只读目录（例如所有用户安装到 Program Files）、macOS 与 Linux 统一落至 `~/.multigravity/bin`
pub fn managed_mgy_bin_path() -> PathBuf {
    #[cfg(windows)]
    if !cfg!(debug_assertions) {
        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent() {
                if !is_cargo_target_dir(dir) {
                    let local = dir.join("mgy.exe");
                    // 拒绝同名目录或非普通文件，仅当不存在且目录可写或已是普通文件时使用程序同目录
                    if local.is_file() || (!local.exists() && dir_is_writable(dir)) {
                        return local;
                    }
                }
            }
        }
    }
    managed_mgy_fallback_bin_path()
}

/// Windows WebView2 缓存目录：优先收拢在可写程序目录同级 `webview-data`；
/// 若程序位于只读目录（如所有用户安装到 Program Files），则收拢到当前用户 `~/.multigravity/desktop-webview`，不向 AppData 散落隐藏缓存
#[cfg(windows)]
pub fn resolve_portable_webview_data_dir() -> Option<PathBuf> {
    if !cfg!(debug_assertions) {
        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent() {
                if !is_cargo_target_dir(dir) {
                    let webview_dir = dir.join("webview-data");
                    if (!webview_dir.exists() || webview_dir.is_dir())
                        && fs::create_dir_all(&webview_dir).is_ok()
                        && webview_dir.is_dir()
                        && dir_is_writable(&webview_dir)
                    {
                        return Some(webview_dir);
                    }
                }
            }
        }
        let user_webview = resolve_default_unprofiled_data_dir().join("desktop-webview");
        if (!user_webview.exists() || user_webview.is_dir())
            && fs::create_dir_all(&user_webview).is_ok()
            && user_webview.is_dir()
            && dir_is_writable(&user_webview)
        {
            return Some(user_webview);
        }
    }
    None
}

/// 判断目录是否属于 Cargo 构建产物目录（兼容 `target/{debug,release}` 与带 target triple 的 `target/<triple>/{debug,release}`）
#[cfg(any(windows, test))]
pub(crate) fn is_cargo_target_dir(dir: &Path) -> bool {
    let profile = dir.file_name().and_then(|s| s.to_str()).unwrap_or("");
    if !(profile.eq_ignore_ascii_case("debug") || profile.eq_ignore_ascii_case("release")) {
        return false;
    }
    let Some(parent) = dir.parent() else {
        return false;
    };
    let parent_name = parent.file_name().and_then(|s| s.to_str()).unwrap_or("");
    if parent_name.eq_ignore_ascii_case("target") {
        return true;
    }
    let Some(grandparent) = parent.parent() else {
        return false;
    };
    let grandparent_name = grandparent
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    grandparent_name.eq_ignore_ascii_case("target") && parent_name.contains('-')
}

#[cfg(windows)]
pub(crate) fn dir_is_writable(dir: &Path) -> bool {
    let probe = dir.join(format!(".mgy-desktop-probe-{}", std::process::id()));
    match fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
    {
        Ok(_) => {
            let _ = fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

const APP_PREFS_FILENAME: &str = "multigravity-desktop.json";

/// 全平台统一将桌面端偏好存放在当前用户的 `~/.multigravity/multigravity-desktop.json`，
/// 与官方 `mgy` 保持同一套用户隔离体系，无论单用户还是所有用户安装都清晰可控、易于彻底清理
fn app_prefs_path() -> PathBuf {
    resolve_default_unprofiled_data_dir().join(APP_PREFS_FILENAME)
}

fn load_app_preferences() -> AppPreferences {
    let path = app_prefs_path();
    if let Ok(s) = fs::read_to_string(&path) {
        if let Ok(parsed) = serde_json::from_str::<AppPreferences>(&s) {
            let normalized =
                normalize_preferences(parsed.clone()).unwrap_or_else(|_| parsed.clone());
            if normalized != parsed {
                let _ = save_preferences_at(&path, &parsed, &normalized);
            }
            return normalized;
        }
    }
    AppPreferences::default()
}

/// 仅合并本次改动的键，保留磁盘中其他设置和来自新版本的扩展字段。
fn save_preferences_at(
    path: &Path,
    previous: &AppPreferences,
    next: &AppPreferences,
) -> Result<(), String> {
    let _guard = PREFS_FILE_LOCK.lock().unwrap();
    let mut updated = serde_json::to_value(next).map_err(|err| err.to_string())?;
    match fs::read(path) {
        Ok(bytes) => {
            let mut disk: serde_json::Map<String, Value> =
                serde_json::from_slice(&bytes).map_err(|err| {
                    format!("[desktop:invalid_preferences] 设置文件格式异常，请检查 {}：{err}", path.display())
                })?;
            let old = serde_json::to_value(previous).map_err(|err| err.to_string())?;
            let patch = updated.as_object_mut().expect("AppPreferences is a JSON object");
            patch.retain(|key, value| old.get(key) != Some(value) && disk.get(key) != Some(value));
            if patch.is_empty() {
                return Ok(());
            }
            disk.append(patch);
            updated = Value::Object(disk);
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => return Err(crate::ui_error::file_error("读取设置文件失败", &err)),
    }
    let body = serde_json::to_vec_pretty(&updated).map_err(|err| err.to_string())?;
    atomic_write_file(path, &body)
}

#[cfg(any(target_os = "macos", test))]
const MACOS_LAUNCH_AGENT_LABEL: &str = "io.github.helloworldgithub114.multigravity-desktop";

#[cfg(any(target_os = "macos", test))]
fn escape_xml_text(raw: &str) -> String {
    raw.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

/// 生成 macOS LaunchAgent plist 内容（支持 --minimized 静默驻留托盘）
#[cfg(any(target_os = "macos", test))]
fn build_macos_launch_agent_plist(exe_path: &Path) -> String {
    let exe_escaped = escape_xml_text(&exe_path.to_string_lossy());
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>{MACOS_LAUNCH_AGENT_LABEL}</string>
    <key>ProgramArguments</key>
    <array>
        <string>{exe_escaped}</string>
        <string>--minimized</string>
    </array>
    <key>RunAtLoad</key>
    <true/>
    <key>KeepAlive</key>
    <false/>
</dict>
</plist>
"#
    )
}

/// 生成 Linux XDG Autostart .desktop 文件内容（严格遵守 Freedesktop Desktop Entry 两层转义规范）
#[cfg(any(target_os = "linux", test))]
fn build_linux_desktop_entry(exe_path: &Path) -> Result<String, String> {
    let raw = exe_path.to_string_lossy();
    if raw.is_empty() || raw.contains('\0') || raw.contains('\r') || raw.contains('\n') {
        return Err("当前可执行文件路径包含非法控制字符，无法写入 .desktop 启动项".to_string());
    }
    // 第 1 阶段：Exec 字段码转义（% -> %%）及双引号参数内转义（\ " ` $）
    let mut exec_arg = String::with_capacity(raw.len() + 8);
    for ch in raw.chars() {
        match ch {
            '%' => exec_arg.push_str("%%"),
            '\\' | '"' | '`' | '$' => {
                exec_arg.push('\\');
                exec_arg.push(ch);
            }
            _ => exec_arg.push(ch),
        }
    }
    // 第 2 阶段：Desktop Entry string 值级反斜杠转义（每个 \ 变为 \\）
    let desktop_exec_arg = exec_arg.replace('\\', "\\\\");
    Ok(format!(
        "[Desktop Entry]\nType=Application\nName=Multigravity Desktop\nComment=Companion desktop client for Multigravity gateway\nExec=\"{desktop_exec_arg}\" --minimized\nTerminal=false\nX-GNOME-Autostart-enabled=true\n"
    ))
}

#[cfg(any(target_os = "linux", test))]
fn is_linux_desktop_entry_enabled(raw: &str, expected_exec: &str) -> bool {
    let mut exec_matches = false;
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed == expected_exec {
            exec_matches = true;
        } else if let Some((k, v)) = trimmed.split_once('=') {
            let key = k.trim();
            let val = v.trim();
            if key == "Hidden" && val.eq_ignore_ascii_case("true") {
                return false;
            }
            if key == "X-GNOME-Autostart-enabled" && val.eq_ignore_ascii_case("false") {
                return false;
            }
        }
    }
    exec_matches
}

#[cfg(target_os = "macos")]
fn macos_launch_agent_path() -> Option<PathBuf> {
    let home = std::env::var_os("HOME")?;
    Some(
        PathBuf::from(home)
            .join("Library")
            .join("LaunchAgents")
            .join(format!("{MACOS_LAUNCH_AGENT_LABEL}.plist")),
    )
}

#[cfg(target_os = "linux")]
fn linux_autostart_desktop_path() -> Option<PathBuf> {
    // 遵循 XDG 规范：仅当 XDG_CONFIG_HOME 为绝对路径时采用，否则回退 $HOME/.config
    let config_dir = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(
        config_dir
            .join("autostart")
            .join("multigravity-desktop.desktop"),
    )
}

/// 归一化 Windows 可执行文件路径（去除 `\\?\` / `\\?\UNC\` 扩展路径前缀），兼容旧版 `current_exe` 与 Tauri `current_binary`
#[cfg(any(windows, test))]
fn normalize_windows_exe_path(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Some(unc) = trimmed.strip_prefix(r"\\?\UNC\") {
        return format!(r"\\{unc}");
    }
    if let Some(stripped) = trimmed.strip_prefix(r"\\?\") {
        return stripped.to_string();
    }
    trimmed.to_string()
}

#[cfg(any(windows, test))]
fn windows_autostart_entry_matches(stored: &str, current_exe: &Path) -> bool {
    let trimmed = stored.trim();
    let (raw_exe, rest) = if let Some(after_quote) = trimmed.strip_prefix('"') {
        let Some((exe_part, tail)) = after_quote.split_once('"') else {
            return false;
        };
        (exe_part, tail)
    } else {
        match trimmed.split_once(char::is_whitespace) {
            Some((exe_part, tail)) => (exe_part, tail),
            None => (trimmed, ""),
        }
    };
    let has_minimized = rest.split_whitespace().any(|arg| arg == "--minimized");
    if !has_minimized {
        return false;
    }
    let stored_norm = normalize_windows_exe_path(raw_exe);
    let current_norm = normalize_windows_exe_path(&current_exe.to_string_lossy());
    stored_norm.eq_ignore_ascii_case(&current_norm)
}

/// Windows 原生 HKCU Run 键管理开机自启（比对当前 exe 路径，移动便携目录后不误报已开启）
#[cfg(windows)]
pub fn get_autostart_enabled(current_exe: Option<&Path>) -> bool {
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY_CURRENT_USER, KEY_READ, REG_SZ,
    };
    let resolved = match current_exe {
        Some(p) => p.to_path_buf(),
        None => match std::env::current_exe() {
            Ok(p) => p,
            Err(_) => return false,
        },
    };
    let subkey: Vec<u16> = "Software\\Microsoft\\Windows\\CurrentVersion\\Run\0"
        .encode_utf16()
        .collect();
    let val_name: Vec<u16> = "MultigravityDesktop\0".encode_utf16().collect();
    unsafe {
        let mut hkey = std::ptr::null_mut();
        if RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_READ, &mut hkey) != 0 {
            return false;
        }
        let mut value_type: u32 = 0;
        let mut data_len: u32 = 0;
        let rc = RegQueryValueExW(
            hkey,
            val_name.as_ptr(),
            std::ptr::null_mut(),
            &mut value_type,
            std::ptr::null_mut(),
            &mut data_len,
        );
        if rc != 0 || value_type != REG_SZ || data_len < 2 || data_len > 8192 {
            RegCloseKey(hkey);
            return false;
        }
        let mut buf: Vec<u16> = vec![0u16; (data_len as usize + 1) / 2];
        let rc2 = RegQueryValueExW(
            hkey,
            val_name.as_ptr(),
            std::ptr::null_mut(),
            &mut value_type,
            buf.as_mut_ptr() as *mut u8,
            &mut data_len,
        );
        RegCloseKey(hkey);
        if rc2 != 0 {
            return false;
        }
        while buf.last() == Some(&0) {
            buf.pop();
        }
        let actual = String::from_utf16_lossy(&buf);
        windows_autostart_entry_matches(&actual, &resolved)
    }
}

#[cfg(target_os = "macos")]
pub fn get_autostart_enabled(current_exe: Option<&Path>) -> bool {
    let Some(plist_path) = macos_launch_agent_path() else {
        return false;
    };
    let exe = match current_exe {
        Some(p) => p.to_path_buf(),
        None => match std::env::current_exe() {
            Ok(p) => p,
            Err(_) => return false,
        },
    };
    let Ok(raw) = fs::read_to_string(plist_path) else {
        return false;
    };
    let expected = escape_xml_text(&exe.to_string_lossy());
    raw.contains(&format!("<string>{expected}</string>"))
}

#[cfg(target_os = "linux")]
pub fn get_autostart_enabled(current_exe: Option<&Path>) -> bool {
    let Some(desktop_path) = linux_autostart_desktop_path() else {
        return false;
    };
    let exe = match current_exe {
        Some(p) => p.to_path_buf(),
        None => match std::env::current_exe() {
            Ok(p) => p,
            Err(_) => return false,
        },
    };
    let Ok(raw) = fs::read_to_string(desktop_path) else {
        return false;
    };
    let Ok(expected) = build_linux_desktop_entry(&exe) else {
        return false;
    };
    let expected_exec = expected
        .lines()
        .find(|l| l.starts_with("Exec="))
        .unwrap_or_default();
    is_linux_desktop_entry_enabled(&raw, expected_exec)
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
pub fn get_autostart_enabled(_current_exe: Option<&Path>) -> bool {
    false
}

#[cfg(windows)]
pub fn set_autostart_enabled(enabled: bool, current_exe: &Path) -> Result<bool, String> {
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegSetValueExW, HKEY_CURRENT_USER, KEY_WRITE,
        REG_SZ,
    };
    let subkey: Vec<u16> = "Software\\Microsoft\\Windows\\CurrentVersion\\Run\0"
        .encode_utf16()
        .collect();
    let val_name: Vec<u16> = "MultigravityDesktop\0".encode_utf16().collect();
    unsafe {
        let mut hkey = std::ptr::null_mut();
        if RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_WRITE, &mut hkey) != 0 {
            return Err("无法打开当前用户注册表启动项".to_string());
        }
        if !enabled {
            let _ = RegDeleteValueW(hkey, val_name.as_ptr());
            RegCloseKey(hkey);
            return Ok(false);
        }
        let clean_exe = normalize_windows_exe_path(&current_exe.to_string_lossy());
        let cmd_val = format!("\"{clean_exe}\" --minimized\0");
        let wide: Vec<u16> = cmd_val.encode_utf16().collect();
        let rc = RegSetValueExW(
            hkey,
            val_name.as_ptr(),
            0,
            REG_SZ,
            wide.as_ptr() as *const u8,
            (wide.len() * 2) as u32,
        );
        RegCloseKey(hkey);
        if rc != 0 {
            return Err(format!("写入开机自启注册表失败 (code {rc})"));
        }
        Ok(true)
    }
}

#[cfg(target_os = "macos")]
pub fn set_autostart_enabled(enabled: bool, current_exe: &Path) -> Result<bool, String> {
    let plist_path =
        macos_launch_agent_path().ok_or_else(|| "无法定位用户 LaunchAgents 目录".to_string())?;
    if !enabled {
        match fs::remove_file(&plist_path) {
            Ok(()) => return Ok(false),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(e) => return Err(format!("移除开机自启项失败: {e}")),
        }
    }
    if let Some(parent) = plist_path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建 LaunchAgents 目录失败: {e}"))?;
    }
    let content = build_macos_launch_agent_plist(current_exe);
    fs::write(&plist_path, content).map_err(|e| format!("写入开机自启 plist 失败: {e}"))?;
    Ok(true)
}

#[cfg(target_os = "linux")]
pub fn set_autostart_enabled(enabled: bool, current_exe: &Path) -> Result<bool, String> {
    let desktop_path = linux_autostart_desktop_path()
        .ok_or_else(|| "无法定位 XDG autostart 配置目录".to_string())?;
    if !enabled {
        match fs::remove_file(&desktop_path) {
            Ok(()) => return Ok(false),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(e) => return Err(format!("移除开机自启项失败: {e}")),
        }
    }
    if let Some(parent) = desktop_path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建 autostart 目录失败: {e}"))?;
    }
    let content = build_linux_desktop_entry(current_exe)?;
    fs::write(&desktop_path, content).map_err(|e| format!("写入开机自启 .desktop 失败: {e}"))?;
    Ok(true)
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
pub fn set_autostart_enabled(_enabled: bool, _current_exe: &Path) -> Result<bool, String> {
    Err("当前平台暂未接入系统登录项管理".to_string())
}

fn is_loopback_listen_host(host: &str) -> bool {
    let h = host.trim().trim_matches(|c| c == '[' || c == ']');
    if h.eq_ignore_ascii_case("localhost") {
        return true;
    }
    if let Ok(ip) = h.parse::<IpAddr>() {
        return ip.is_loopback();
    }
    false
}

fn parse_scheme_and_port(url: &str) -> Option<(&str, u16)> {
    let (scheme, rest) = url.split_once("://")?;
    let authority = rest.split('/').next()?;
    let port_str = if authority.starts_with('[') {
        authority.rsplit_once("]:")?.1
    } else {
        authority.rsplit_once(':')?.1
    };
    let port = port_str.parse::<u16>().ok()?;
    Some((scheme, port))
}

fn lan_ip_sort_tier(ip: std::net::Ipv4Addr) -> u8 {
    let o = ip.octets();
    // 优先展示常见局域网段（192.168 / 10 / 172.16-31），其次 Tailscale/CGNAT（100.64-127），再其次其他非链路本地地址
    if o[0] == 192 && o[1] == 168 {
        0
    } else if o[0] == 10 {
        1
    } else if o[0] == 172 && (16..=31).contains(&o[1]) {
        2
    } else if o[0] == 100 && (64..=127).contains(&o[1]) {
        3
    } else {
        4
    }
}

fn is_wildcard_bind_host(host: &str) -> bool {
    let h = host.trim().trim_matches(|c| c == '[' || c == ']');
    h.is_empty() || h == "0.0.0.0" || h == "::"
}

fn is_local_virtual_adapter(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    // 保留 ZeroTier / Tailscale / WireGuard 等实用组网虚拟网卡，仅标记本地虚拟机/容器网桥
    if lower.contains("zerotier") || lower.contains("tailscale") || lower.contains("wireguard") {
        return false;
    }
    lower.contains("vethernet")
        || lower.contains("wsl")
        || lower.contains("hyper-v")
        || lower.contains("vmware")
        || lower.contains("virtualbox")
        || lower.contains("docker")
        || lower.contains("veth")
        || lower.starts_with("br-")
}

/// 组装并去重排序本机可用局域网 IPv4 链接列表（过滤回环与 169.254.x.x 链路本地地址，主地址置顶，虚拟网桥排后）
fn build_lan_address_list(
    entries: Vec<(String, std::net::Ipv4Addr)>,
    scheme: &str,
    port: u16,
    primary_lan_url: Option<&str>,
) -> Vec<LanAddressInfo> {
    use std::collections::HashSet;

    let normalized_primary = primary_lan_url.map(|u| u.trim_end_matches('/').to_ascii_lowercase());
    let mut seen_ips = HashSet::new();
    let mut rows: Vec<(u8, u8, u8, String, LanAddressInfo)> = Vec::new();

    for (iface_name, ip) in entries {
        if ip.is_loopback()
            || ip.is_link_local()
            || ip.is_unspecified()
            || ip.is_multicast()
            || ip.is_broadcast()
        {
            continue;
        }
        let ip_str = ip.to_string();
        if !seen_ips.insert(ip_str.clone()) {
            continue;
        }
        let url = format!("{scheme}://{ip_str}:{port}");
        let is_primary = normalized_primary
            .as_deref()
            .map(|p| p == url.to_ascii_lowercase())
            .unwrap_or(false);
        let name = iface_name.trim().to_string();
        let is_virtual = is_local_virtual_adapter(&name);
        let primary_rank = if is_primary { 0 } else { 1 };
        let virtual_rank = if is_virtual { 1 } else { 0 };
        let tier = lan_ip_sort_tier(ip);
        rows.push((
            primary_rank,
            virtual_rank,
            tier,
            name.to_ascii_lowercase(),
            LanAddressInfo {
                interface_name: name,
                ip: ip_str,
                url,
                is_virtual,
            },
        ));
    }

    rows.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| a.1.cmp(&b.1))
            .then_with(|| a.2.cmp(&b.2))
            .then_with(|| a.3.cmp(&b.3))
            .then_with(|| a.4.ip.cmp(&b.4.ip))
    });
    rows.into_iter().map(|r| r.4).collect()
}

/// Windows 过滤掉 OperStatus != IfOperStatusUp 的断开网卡
#[cfg(windows)]
fn active_windows_interface_indices() -> Option<std::collections::HashSet<u32>> {
    use std::collections::HashSet;
    use windows_sys::Win32::Foundation::{ERROR_BUFFER_OVERFLOW, ERROR_SUCCESS};
    use windows_sys::Win32::NetworkManagement::IpHelper::{
        GetAdaptersAddresses, GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_DNS_SERVER,
        GAA_FLAG_SKIP_MULTICAST, IP_ADAPTER_ADDRESSES_LH,
    };
    use windows_sys::Win32::NetworkManagement::Ndis::IfOperStatusUp;

    let flags = GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER;
    let mut buf_len: u32 = 16 * 1024;
    let mut buf: Vec<u8> = vec![0u8; buf_len as usize];

    for _ in 0..3 {
        let rc = unsafe {
            GetAdaptersAddresses(
                2, // AF_INET
                flags,
                std::ptr::null_mut(),
                buf.as_mut_ptr() as *mut IP_ADAPTER_ADDRESSES_LH,
                &mut buf_len,
            )
        };
        if rc == ERROR_BUFFER_OVERFLOW {
            buf.resize(buf_len as usize, 0);
            continue;
        }
        if rc != ERROR_SUCCESS {
            return None;
        }
        let mut up_indices = HashSet::new();
        let mut cur = buf.as_ptr() as *const IP_ADAPTER_ADDRESSES_LH;
        while !cur.is_null() {
            unsafe {
                let adapter = &*cur;
                if adapter.OperStatus == IfOperStatusUp {
                    let idx = adapter.Anonymous1.Anonymous.IfIndex;
                    if idx != 0 {
                        up_indices.insert(idx);
                    }
                }
                cur = adapter.Next;
            }
        }
        return Some(up_indices);
    }
    None
}

/// 枚举本机可访问的局域网/虚拟组网 IPv4 地址（严格按实际绑定地址决定是否展开：回环隐藏、单网卡仅返回绑定地址、通配才枚举全部活跃网卡）
fn collect_lan_addresses(overview: &GatewayOverview) -> Vec<LanAddressInfo> {
    let bind_host = overview.effective_bind_host.trim();
    if is_loopback_listen_host(bind_host) {
        return Vec::new();
    }

    let primary_lan = overview
        .endpoints
        .iter()
        .find(|e| e.endpoint_type.eq_ignore_ascii_case("lan"));

    // 外部运行实例且非控制端点不可用时，若实例自身未宣告局域网端点，绝不凭未生效的 .env 推测局域网地址
    if overview.ownership == "running_external"
        && !overview.control_endpoint_unavailable
        && primary_lan.is_none()
    {
        return Vec::new();
    }

    let (scheme, port) = primary_lan
        .and_then(|e| parse_scheme_and_port(&e.url))
        .unwrap_or(("http", overview.listen_port));
    if port == 0 {
        return Vec::new();
    }

    // 严格绑定单张非回环 IPv4 网卡时，只展示该明确绑定地址，不误展示未监听的其他网卡
    if !is_wildcard_bind_host(bind_host) {
        if let Ok(ip) = bind_host.parse::<std::net::Ipv4Addr>() {
            return build_lan_address_list(
                vec![("绑定网卡".to_string(), ip)],
                scheme,
                port,
                primary_lan.map(|e| e.url.as_str()),
            );
        }
        return Vec::new();
    }

    let Ok(ifaces) = if_addrs::get_if_addrs() else {
        return Vec::new();
    };
    #[cfg(windows)]
    let up_indices = active_windows_interface_indices();

    let entries = ifaces
        .into_iter()
        .filter_map(|iface| {
            #[cfg(windows)]
            if let Some(up) = &up_indices {
                if let Some(idx) = iface.index {
                    if !up.contains(&idx) {
                        return None;
                    }
                }
            }
            match iface.addr {
                if_addrs::IfAddr::V4(v4) if !iface.is_loopback() => Some((iface.name, v4.ip)),
                _ => None,
            }
        })
        .collect();

    build_lan_address_list(entries, scheme, port, primary_lan.map(|e| e.url.as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_v1_ok_and_error_envelopes() {
        let ok_raw = r#"{"schema_version":1,"command":"version","ok":true,"data":{"version":"1.3.4","capabilities":["envelope.v1"]}}"#;
        let data = parse_cli_json_envelope(ok_raw, Some("version")).expect("ok envelope");
        assert_eq!(data.get("version").and_then(Value::as_str), Some("1.3.4"));

        // 命令不匹配或缺少 data 必须拒收
        assert!(parse_cli_json_envelope(ok_raw, Some("status")).is_err());
        let null_data = r#"{"schema_version":1,"command":"version","ok":true,"data":null}"#;
        assert!(parse_cli_json_envelope(null_data, Some("version")).is_err());

        let rl_raw = r#"{"schema_version":1,"command":"pair","ok":false,"error":{"code":"rate_limited","message":"too many","retry_after_seconds":45}}"#;
        let err = parse_cli_json_envelope(rl_raw, Some("pair")).expect_err("rate_limited");
        assert_eq!(err.code, "rate_limited");
        assert_eq!(err.retry_after_seconds, Some(45));
        assert!(format_cli_error_message("生成配对码", &err).contains("45 秒"));

        let pm_raw = r#"{"schema_version":1,"command":"update","ok":false,"error":{"code":"package_managed","message":"winget","retry_after_seconds":null,"details":{"install_source":"winget","upgrade_command":"winget upgrade GHSaiMo.Multigravity"}}}"#;
        let pm_err = parse_cli_json_envelope(pm_raw, Some("update")).expect_err("package_managed");
        let msg = format_cli_error_message("更新 mgy", &pm_err);
        assert!(msg.contains("winget upgrade GHSaiMo.Multigravity"));
    }

    #[test]
    fn redacts_all_sensitive_log_markers_case_insensitively() {
        let line = "token=first&token=second Authorization: bearer tok_a Bearer tok_b code=c1 pk=p1 admin_token=adm1";
        let sanitized = sanitize_log_line(line);
        for secret in ["first", "second", "tok_a", "tok_b", "c1", "p1", "adm1"] {
            assert!(!sanitized.contains(secret), "leaked {secret} in {sanitized}");
        }

        // 引号包裹凭据（含转义引号）与 JSON 日志字段均须完整脱敏
        let quoted = r#"auth token="sec\"ret1" code='sec2' "admin_token": "sec3""#;
        let q_san = sanitize_log_line(quoted);
        for secret in ["sec", "ret1", "sec2", "sec3"] {
            assert!(!q_san.contains(secret), "leaked {secret} in {q_san}");
        }

        let json_line = r#"{"level":"ERROR","msg":"pair failed","token":"tok_json","nested":{"device_token":"tok_nested","detail":"bearer tok_inner"}}"#;
        assert_eq!(infer_log_level(json_line, "stdout"), "error");
        let j_san = sanitize_log_line(json_line);
        for secret in ["tok_json", "tok_nested", "tok_inner"] {
            assert!(!j_san.contains(secret), "leaked {secret} in {j_san}");
        }
    }

    #[test]
    fn bounded_log_reader_survives_invalid_utf8_and_oversized_lines() {
        let mut raw: Vec<u8> = Vec::new();
        raw.extend_from_slice(b"bad \xff\xfe bytes\n");
        raw.extend(std::iter::repeat(b'a').take(MAX_SINGLE_LOG_LINE_BYTES + 200));
        raw.extend_from_slice(b"\nafter_big\n");

        let mut reader = BufReader::new(&raw[..]);
        let l1 = read_bounded_log_line(&mut reader).expect("line 1");
        assert!(l1.contains("bad ") && l1.contains(" bytes"));
        let l2 = read_bounded_log_line(&mut reader).expect("line 2");
        assert!(l2.ends_with("...[truncated]"));
        let l3 = read_bounded_log_line(&mut reader).expect("line 3");
        assert_eq!(l3, "after_big");
        assert!(read_bounded_log_line(&mut reader).is_none());
    }

    #[test]
    fn rejects_unsafe_cli_tokens() {
        assert!(is_safe_cli_token("dev_abc-123.4"));
        assert!(!is_safe_cli_token(""));
        assert!(!is_safe_cli_token("--all"));
        assert!(!is_safe_cli_token("../gateway/status"));
        assert!(!is_safe_cli_token("dev 123"));
    }

    #[test]
    fn detects_only_cargo_target_dirs() {
        let rel: PathBuf = ["proj", "src-tauri", "target", "release"].iter().collect();
        let dbg: PathBuf = ["proj", "src-tauri", "target", "debug"].iter().collect();
        let triple_rel: PathBuf = [
            "proj",
            "src-tauri",
            "target",
            "x86_64-pc-windows-msvc",
            "release",
        ]
        .iter()
        .collect();
        let tools: PathBuf = ["target-tools", "mgy"].iter().collect();
        let desktop: PathBuf = ["Users", "target", "Desktop"].iter().collect();
        assert!(is_cargo_target_dir(&rel));
        assert!(is_cargo_target_dir(&dbg));
        assert!(is_cargo_target_dir(&triple_rel));
        assert!(!is_cargo_target_dir(&tools));
        assert!(!is_cargo_target_dir(&desktop));
    }

    #[test]
    fn builds_deduped_sorted_lan_address_list() {
        use std::net::Ipv4Addr;

        let entries = vec![
            ("Loopback".to_string(), Ipv4Addr::new(127, 0, 0, 1)),
            ("APIPA".to_string(), Ipv4Addr::new(169, 254, 12, 34)),
            ("ZeroTier".to_string(), Ipv4Addr::new(10, 147, 20, 8)),
            ("WLAN".to_string(), Ipv4Addr::new(192, 168, 1, 100)),
            ("WLAN-dup".to_string(), Ipv4Addr::new(192, 168, 1, 100)),
            ("Tailscale".to_string(), Ipv4Addr::new(100, 88, 12, 5)),
        ];
        let list = build_lan_address_list(
            entries,
            "http",
            58900,
            Some("http://10.147.20.8:58900"),
        );
        assert_eq!(list.len(), 3);
        // 官方主局域网地址应排在第一位
        assert_eq!(list[0].ip, "10.147.20.8");
        assert_eq!(list[0].interface_name, "ZeroTier");
        // 其余按 192.168 > 100.64 排序，且已过滤 127.x / 169.254.x 与重复 IP
        assert_eq!(list[1].ip, "192.168.1.100");
        assert_eq!(list[2].ip, "100.88.12.5");
    }

    #[test]
    fn generates_valid_macos_and_linux_autostart_manifests() {
        let mac_path = Path::new("/Applications/Multigravity & Desktop.app/Contents/MacOS/app");
        let plist = build_macos_launch_agent_plist(mac_path);
        assert!(plist.contains(MACOS_LAUNCH_AGENT_LABEL));
        assert!(plist.contains("Multigravity &amp; Desktop.app"));
        assert!(plist.contains("<string>--minimized</string>"));
        assert!(plist.contains("<key>RunAtLoad</key>"));

        let linux_path = Path::new(r#"/opt/My $App %1 "Dir"\bin/mgy-desktop"#);
        let desktop = build_linux_desktop_entry(linux_path).expect("valid desktop entry");
        // 验证两层转义（%%、\\$、\\\"、\\\\）以及 Hidden=true 检测
        assert!(desktop.contains("%%1"));
        assert!(desktop.contains("\\\\$App"));
        assert!(desktop.contains("\\\\\"Dir\\\\\""));
        assert!(desktop.contains("\\\\\\\\bin/mgy-desktop"));
        let exec_line = desktop.lines().find(|l| l.starts_with("Exec=")).unwrap();
        assert!(is_linux_desktop_entry_enabled(&desktop, exec_line));
        let disabled = format!("{desktop}Hidden=true\n");
        assert!(!is_linux_desktop_entry_enabled(&disabled, exec_line));

        // 含非法换行路径必须拒绝
        assert!(build_linux_desktop_entry(Path::new("/opt/bad\npath")).is_err());

        // Windows 扩展路径前缀 \\?\ 与普通路径须等价匹配且校验 --minimized 参数
        assert!(windows_autostart_entry_matches(
            r#""C:\Apps\multigravity-desktop.exe" --minimized"#,
            Path::new(r"\\?\C:\Apps\multigravity-desktop.exe"),
        ));
        assert!(windows_autostart_entry_matches(
            r#""\\?\UNC\server\share\multigravity-desktop.exe" --minimized"#,
            Path::new(r"\\server\share\multigravity-desktop.exe"),
        ));
        assert!(!windows_autostart_entry_matches(
            r#""C:\Apps\multigravity-desktop.exe""#,
            Path::new(r"C:\Apps\multigravity-desktop.exe"),
        ));
    }

    #[test]
    fn detects_no_loopback_control_endpoint_from_status_warnings() {
        let mut overview = GatewayOverview {
            mgy_path: String::new(),
            mgy_found: true,
            mgy_version: "1.4.0".to_string(),
            install_source: "standalone".to_string(),
            capabilities: Vec::new(),
            v1_ready: true,
            ownership: "running_managed".to_string(),
            managed_pid: Some(1234),
            gateway_online: false,
            control_endpoint_unavailable: false,
            running_version: String::new(),
            gateway_id: String::new(),
            gateway_name: String::new(),
            e2ee_enabled: false,
            listen_host: "127.0.0.1".to_string(),
            effective_bind_host: String::new(),
            listen_port: 58900,
            workbench_url: "http://127.0.0.1:58900/".to_string(),
            upstream_state: "unknown".to_string(),
            upstream_version: String::new(),
            upstream_port: 0,
            upstream_reason: String::new(),
            endpoints: Vec::new(),
            lan_addresses: Vec::new(),
            paired_device_count: None,
            trust_lan: false,
            saved_trust_lan: false,
            lan_trust_source: "config".to_string(),
            trust_lan_pending_restart: false,
            config_pending_restart: false,
            data_dir: String::new(),
            env_path: String::new(),
            service_installed: false,
            service_running: false,
            service_backend: String::new(),
            service_name: String::new(),
            warnings: Vec::new(),
        };
        let status_json: Value = serde_json::json!({
            "state": "offline",
            "listen": { "host": "192.168.1.50", "port": 59123, "probe_url": "" },
            "warnings": ["no_loopback_control_endpoint"]
        });
        apply_cli_status_json(&mut overview, &status_json);
        assert!(!overview.gateway_online);
        assert!(overview.control_endpoint_unavailable);
        assert_eq!(overview.listen_host, "192.168.1.50");
        assert_eq!(overview.effective_bind_host, "192.168.1.50");
        assert_eq!(overview.listen_port, 59123);
        assert!(overview.workbench_url.is_empty());
    }

    #[test]
    fn settings_save_protects_invalid_files_and_accepts_old_preferences() {
        let path = std::env::temp_dir().join(format!("mgy-prefs-{}.json", std::process::id()));
        let original = br#"{"mgy_path":"custom","proxy_mode":"direct","#;
        fs::write(&path, original).unwrap();
        let previous = AppPreferences::default();
        let mut prefs = previous.clone();
        prefs.language = Some("ja".to_owned());
        assert!(save_preferences_at(&path, &previous, &prefs).is_err());
        assert_eq!(fs::read(&path).unwrap(), original);
        fs::write(&path, b"[null,null,false]").unwrap();
        assert!(save_preferences_at(&path, &previous, &prefs).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"[null,null,false]");
        fs::write(&path, br#"{"auto_start_gateway_on_launch":false}"#).unwrap();
        save_preferences_at(&path, &previous, &prefs).unwrap();
        let restored: AppPreferences = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(restored, prefs);

        // 用户在窗口打开后从外部修改了代理，并留有当前版本不认识的设置。
        fs::write(&path, br#"{"auto_start_gateway_on_launch":false,"proxy_mode":"direct","future":{"keep":1}}"#).unwrap();
        save_preferences_at(&path, &previous, &prefs).unwrap();
        let merged: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(merged["language"], "ja");
        assert_eq!(merged["proxy_mode"], "direct");
        assert_eq!(merged["future"]["keep"], 1);
        let mut cleared = prefs.clone();
        cleared.language = None;
        save_preferences_at(&path, &prefs, &cleared).unwrap();
        let reset: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert!(reset["language"].is_null());
        assert_eq!(reset["proxy_mode"], "direct");

        // 其他版本写入的字段类型可能不同，局部编辑只依赖 JSON 对象结构。
        fs::write(&path, br#"{"proxy_mode":{"provider":"system"}}"#).unwrap();
        save_preferences_at(&path, &previous, &prefs).unwrap();
        let partial: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(partial["proxy_mode"]["provider"], "system");
        assert_eq!(partial["language"], "ja");
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn language_mode_preserves_script_and_old_preferences() {
        for (raw, expected) in [
            ("zh", "zh-CN"),
            ("zh_Hans_TW", "zh-CN"),
            ("zh-Hant-HK", "zh-Hant"),
            ("zh_TW", "zh-Hant"),
            ("zh-MO", "zh-Hant"),
            ("en_GB", "en"),
            ("pt_PT.UTF-8", "pt-BR"),
            ("iw-IL", "he"),
            ("in-ID", "id"),
            ("ar_SA", "ar"),
            ("zh-Hans-HK", "zh-CN"),
            ("system", "system"),
        ] {
            assert_eq!(normalize_language_mode(raw), Some(expected));
        }
        assert_eq!(normalize_language_mode("unsupported"), None);
    }

    #[test]
    fn verifies_runtime_bind_host_and_normalizes_relative_preferences() {
        let tmp = std::env::temp_dir().join(format!(
            "mgy-rt-test-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();

        let rt_json = serde_json::json!({
            "schema_version": 1,
            "gateway_id": "gw_abc",
            "listen_host": "127.0.0.1",
            "listen_port": 58900
        });
        fs::write(tmp.join("runtime.json"), rt_json.to_string()).unwrap();

        assert_eq!(
            read_verified_runtime_bind_host(&tmp, "gw_abc", 58900).as_deref(),
            Some("127.0.0.1")
        );
        // 网关 ID 或端口不匹配时必须拒绝采信
        assert!(read_verified_runtime_bind_host(&tmp, "gw_other", 58900).is_none());
        assert!(read_verified_runtime_bind_host(&tmp, "gw_abc", 59000).is_none());
        assert!(read_verified_runtime_bind_host(&tmp, "", 58900).is_none());

        let normalized = normalize_preferences(AppPreferences {
            mgy_path: Some("./tools/mgy".to_string()),
            custom_data_dir: Some("  ".to_string()),
            auto_start_gateway_on_launch: true,
            theme_mode: Some("dark".to_string()),
            language: Some("en".to_string()),
            proxy_mode: "custom".to_string(),
            custom_proxy_url: Some("127.0.0.1:7890".to_string()),
            github_mirror_url: Some("https://gh-proxy.com".to_string()),
        })
        .expect("normalize relative preferences");
        let mgy_p = PathBuf::from(normalized.mgy_path.expect("normalized mgy_path"));
        assert!(mgy_p.is_absolute());
        assert!(normalized.custom_data_dir.is_none());
        assert_eq!(normalized.theme_mode.as_deref(), Some("dark"));
        assert_eq!(normalized.proxy_mode, "custom");
        assert_eq!(
            normalized.custom_proxy_url.as_deref(),
            Some("http://127.0.0.1:7890")
        );
        assert_eq!(
            normalized.github_mirror_url.as_deref(),
            Some("https://gh-proxy.com/")
        );

        // 完整覆盖 IPv4 127.0.0.0/8 与 IPv6 ::1 回环段判断
        assert!(is_loopback_listen_host("127.0.0.1"));
        assert!(is_loopback_listen_host("127.0.0.2"));
        assert!(is_loopback_listen_host("127.255.255.254"));
        assert!(is_loopback_listen_host("[::1]"));
        assert!(is_loopback_listen_host("LOCALHOST"));
        assert!(!is_loopback_listen_host("192.168.1.50"));
        assert!(!is_loopback_listen_host("0.0.0.0"));

        // 验证 Windows 更新中断/崩溃后 .old 校验恢复与失败显式回报
        let bin_path = tmp.join("mgy.exe");
        let old_path = tmp.join("mgy.exe.old");
        fs::write(&bin_path, b"original-mgy-binary").unwrap();
        let orig_id = FileIdentity::of_concrete(&bin_path).expect("file identity");
        fs::rename(&bin_path, &old_path).unwrap();
        assert!(!bin_path.exists());
        assert_eq!(
            recover_interrupted_windows_binary(&bin_path, &orig_id),
            WindowsBinaryRecovery::Recovered
        );
        assert!(bin_path.exists());
        assert!(!old_path.exists());

        // 目标重新出现时绝不覆盖新目标，返回 TargetPresent
        fs::rename(&bin_path, &old_path).unwrap();
        fs::write(&bin_path, b"fresh-reappeared-binary").unwrap();
        assert_eq!(
            recover_interrupted_windows_binary(&bin_path, &orig_id),
            WindowsBinaryRecovery::TargetPresent
        );
        assert_eq!(fs::read(&bin_path).unwrap(), b"fresh-reappeared-binary");
        let _ = fs::remove_file(&old_path);

        // 备份缺失时必须返回显式失败，不再静默忽略
        fs::remove_file(&bin_path).unwrap();
        assert!(matches!(
            recover_interrupted_windows_binary(&bin_path, &orig_id),
            WindowsBinaryRecovery::Failed(_)
        ));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn rejects_stale_discard_generations_and_obsolete_document_saves() {
        let mgr = GatewayManager::new();
        let ws1 = mgr.open_window_session();

        let patch_newer = EnvSettingsPatch {
            port: Some(51001),
            ..Default::default()
        };
        mgr.stage_pending_env(ws1, 10, Some(patch_newer.clone()))
            .expect("stage gen 10");

        // 过期代际 9 放弃草稿必须整笔拒绝，绝不擦除代际 10 的草稿
        assert!(mgr.discard_staged_settings(ws1, 9, 0).is_err());
        let view = mgr.get_staged_settings();
        assert_eq!(view.env_patch.and_then(|p| p.port), Some(51001));

        // 合法代际 10 允许放弃
        mgr.discard_staged_settings(ws1, 10, 0)
            .expect("discard gen 10");
        assert!(!mgr.has_staged_settings());

        // 会话轮换后，旧会话的直接保存必须被拒绝
        let ws2 = mgr.open_window_session();
        assert_ne!(ws1, ws2);
        assert!(mgr
            .save_env_settings_checked(ws1, 1, &patch_newer)
            .is_err());
        assert!(mgr
            .save_env_settings_checked(ws2, 0, &patch_newer)
            .is_err());
    }
}
