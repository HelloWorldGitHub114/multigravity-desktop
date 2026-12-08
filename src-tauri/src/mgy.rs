use crate::env_config::{load_env_settings, resolve_data_dir, resolve_env_path};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::VecDeque;
use std::fs;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;
use tauri::{AppHandle, Emitter};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const MAX_LOG_LINES: usize = 2000;

const REQUIRED_V1_CAPS: &[&str] = &[
    "envelope.v1",
    "version.v1",
    "status.v1",
    "stop.v1",
    "pair.v1",
    "devices.v1",
    "update.v1",
];

/// 应用持久化配置（存放在可执行文件同目录便携路径或数据目录，避免向 C 盘散落杂项）
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct AppPreferences {
    pub mgy_path: Option<String>,
    pub custom_data_dir: Option<String>,
    pub auto_start_gateway_on_launch: bool,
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
    pub running_version: String,
    pub gateway_id: String,
    pub gateway_name: String,
    pub e2ee_enabled: bool,
    pub listen_host: String,
    pub listen_port: u16,
    pub workbench_url: String,
    pub upstream_state: String,
    pub upstream_version: String,
    pub upstream_port: u16,
    pub upstream_reason: String,
    pub endpoints: Vec<EndpointInfo>,
    pub paired_device_count: Option<usize>,
    pub trust_lan: bool,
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
    pub message: String,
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

struct ManagedProcess {
    child: Child,
    pid: u32,
    #[cfg(windows)]
    _job: Option<WinJobGuard>,
}

struct ActivePairWait {
    gen: u64,
    child: Child,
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

/// 将受管子进程绑定到 Windows Job Object，保证桌面端异常崩溃时不会遗留孤儿 mgy.exe
#[cfg(windows)]
fn attach_kill_on_close_job(child: &Child) -> Option<WinJobGuard> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
        SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };

    unsafe {
        let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if job.is_null() {
            return None;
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
            CloseHandle(job);
            return None;
        }
        let proc_handle = child.as_raw_handle() as windows_sys::Win32::Foundation::HANDLE;
        if AssignProcessToJobObject(job, proc_handle) == 0 {
            CloseHandle(job);
            return None;
        }
        Some(WinJobGuard(job))
    }
}

pub struct GatewayManager {
    prefs: Mutex<AppPreferences>,
    managed: Mutex<Option<ManagedProcess>>,
    active_pair_wait: Mutex<Option<ActivePairWait>>,
    pair_wait_gen: AtomicU64,
    logs: Arc<Mutex<VecDeque<LogEntry>>>,
    next_log_seq: Arc<Mutex<u64>>,
}

impl GatewayManager {
    pub fn new() -> Self {
        let prefs = load_app_preferences();
        Self {
            prefs: Mutex::new(prefs),
            managed: Mutex::new(None),
            active_pair_wait: Mutex::new(None),
            pair_wait_gen: AtomicU64::new(1),
            logs: Arc::new(Mutex::new(VecDeque::with_capacity(MAX_LOG_LINES))),
            next_log_seq: Arc::new(Mutex::new(1)),
        }
    }

    pub fn get_preferences(&self) -> AppPreferences {
        self.prefs.lock().unwrap().clone()
    }

    pub fn update_preferences(&self, next: AppPreferences) -> Result<AppPreferences, String> {
        save_app_preferences(&next)?;
        let mut guard = self.prefs.lock().unwrap();
        *guard = next.clone();
        Ok(next)
    }

    pub fn active_data_dir(&self) -> PathBuf {
        let custom = self.prefs.lock().unwrap().custom_data_dir.clone();
        resolve_data_dir(custom.as_deref())
    }

    pub fn resolve_mgy_binary(&self) -> Option<PathBuf> {
        let configured = self.prefs.lock().unwrap().mgy_path.clone();
        if let Some(p) = configured {
            let pb = PathBuf::from(p.trim());
            if pb.is_file() {
                return Some(pb);
            }
        }
        discover_mgy_binary()
    }

    pub fn push_log(&self, app: Option<&AppHandle>, stream: &str, raw_line: &str) {
        let cleaned = raw_line.trim_end_matches(&['\r', '\n'][..]);
        if cleaned.is_empty() {
            return;
        }
        let level = infer_log_level(cleaned, stream);
        let seq = {
            let mut s = self.next_log_seq.lock().unwrap();
            let cur = *s;
            *s += 1;
            cur
        };
        let entry = LogEntry {
            seq,
            timestamp: Utc::now().format("%H:%M:%S").to_string(),
            stream: stream.to_string(),
            level,
            message: cleaned.to_string(),
        };
        {
            let mut ring = self.logs.lock().unwrap();
            if ring.len() >= MAX_LOG_LINES {
                ring.pop_front();
            }
            ring.push_back(entry.clone());
        }
        if let Some(handle) = app {
            let _ = handle.emit("mgy-log", &entry);
        }
    }

    pub fn list_logs(&self) -> Vec<LogEntry> {
        self.logs.lock().unwrap().iter().cloned().collect()
    }

    pub fn clear_logs(&self) {
        self.logs.lock().unwrap().clear();
    }

    /// 导出脱敏日志文本，剥离可能出现的 Bearer Token 与配对密钥参数
    pub fn export_sanitized_logs(&self) -> String {
        let ring = self.logs.lock().unwrap();
        ring.iter()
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
    fn poll_managed_pid(&self) -> Option<u32> {
        let mut guard = self.managed.lock().unwrap();
        if let Some(proc) = guard.as_mut() {
            match proc.child.try_wait() {
                Ok(Some(_)) => {
                    *guard = None;
                    return None;
                }
                Ok(None) => return Some(proc.pid),
                Err(_) => {
                    *guard = None;
                    return None;
                }
            }
        }
        None
    }

    /// 取消当前正在后台阻塞等待扫码的 `mgy pair --wait-session` 子进程
    pub fn cancel_pair_wait(&self) {
        let mut guard = self.active_pair_wait.lock().unwrap();
        if let Some(mut active) = guard.take() {
            let _ = active.child.kill();
            let _ = active.child.wait();
        }
    }

    /// 探测 mgy 版本、安装来源与官方 v1 --json 能力列表
    fn probe_binary_meta(&self, mgy_bin: &Path) -> (String, String, Vec<String>) {
        if let Ok(data) = run_mgy_json(mgy_bin, &["version"], None) {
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
            return (ver, src, caps);
        }
        // 兼容尚未升级至 v1 --json 契约的旧版 mgy
        let ver = run_hidden_command(mgy_bin, &["version"], None)
            .map(|s| {
                s.trim()
                    .strip_prefix("Multigravity (mgy) ")
                    .unwrap_or(s.trim())
                    .to_string()
            })
            .unwrap_or_default();
        let src = detect_install_source_from_path(mgy_bin);
        (ver, src, Vec::new())
    }

    pub fn get_overview(&self, check_service: bool) -> GatewayOverview {
        let data_dir = self.active_data_dir();
        let env_cfg = load_env_settings(&data_dir);
        let env_path = resolve_env_path(&data_dir).to_string_lossy().to_string();
        let mgy_bin = self.resolve_mgy_binary();
        let managed_pid = self.poll_managed_pid();

        let (mgy_path_str, mgy_found, mgy_version, install_source, capabilities) = match &mgy_bin {
            Some(bin) => {
                let (ver, src, caps) = self.probe_binary_meta(bin);
                (bin.to_string_lossy().to_string(), true, ver, src, caps)
            }
            None => (
                String::new(),
                false,
                String::new(),
                "unknown".to_string(),
                Vec::new(),
            ),
        };

        let v1_ready = REQUIRED_V1_CAPS
            .iter()
            .all(|req| capabilities.iter().any(|c| c == req));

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
            running_version: String::new(),
            gateway_id: String::new(),
            gateway_name: String::new(),
            e2ee_enabled: false,
            listen_host: "127.0.0.1".to_string(),
            listen_port: env_cfg.port,
            workbench_url: format!("http://127.0.0.1:{}/", env_cfg.port),
            upstream_state: "unknown".to_string(),
            upstream_version: String::new(),
            upstream_port: 0,
            upstream_reason: String::new(),
            endpoints: Vec::new(),
            paired_device_count: None,
            trust_lan: env_cfg.trust_lan,
            data_dir: data_dir.to_string_lossy().to_string(),
            env_path,
            service_installed: false,
            service_running: false,
            service_backend: String::new(),
            service_name: String::new(),
            warnings: Vec::new(),
        };

        // 优先走官方 `mgy status --json`（高频轮询自动附加 --no-service）
        if let Some(bin) = &mgy_bin {
            if has_cap(&capabilities, "status.v1") {
                let mut args = vec!["status"];
                if !check_service {
                    args.push("--no-service");
                }
                if let Ok(d) = run_mgy_json(bin, &args, Some(&data_dir)) {
                    apply_cli_status_json(&mut overview, &d);
                    if overview.gateway_online && managed_pid.is_none() {
                        overview.ownership = "running_external".to_string();
                    }
                    return overview;
                }
            }
        }

        // 旧版 mgy 兼容回退：做无凭据身份校验后再查本机回环接口
        self.populate_overview_via_loopback(&mut overview, &data_dir);
        if overview.gateway_online && managed_pid.is_none() {
            overview.ownership = "running_external".to_string();
        }
        overview
    }

    fn populate_overview_via_loopback(&self, overview: &mut GatewayOverview, data_dir: &Path) {
        let port = overview.listen_port;
        let candidates = ["127.0.0.1", "[::1]"];
        let agent = ureq::AgentBuilder::new()
            .timeout(Duration::from_millis(1800))
            .build();

        let mut verified_base: Option<String> = None;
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
                        verified_base = Some(base);
                        break;
                    }
                }
            }
        }

        let Some(base) = verified_base else {
            return;
        };

        let token = read_admin_token(data_dir);
        let auth_header = token.as_deref().map(|t| format!("Bearer {t}"));

        let mut req = agent.get(&format!("{base}/gateway/status"));
        if let Some(ref h) = auth_header {
            req = req.set("Authorization", h);
        }
        if let Ok(resp) = req.call() {
            if let Ok(sj) = resp.into_json::<Value>() {
                overview.gateway_id = sj
                    .get("gateway_id")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                overview.gateway_name = sj
                    .get("gateway_name")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                overview.upstream_state = sj
                    .get("status")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown")
                    .to_string();
                overview.upstream_reason = sj
                    .get("upstream_reason")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                if let Some(up) = sj.get("upstream") {
                    overview.upstream_port =
                        up.get("port").and_then(Value::as_u64).unwrap_or(0) as u16;
                    overview.upstream_version = up
                        .get("version")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                }
            }
        }

        let mut ep_req = agent.get(&format!("{base}/api/v1/auth/endpoints"));
        if let Some(ref h) = auth_header {
            ep_req = ep_req.set("Authorization", h);
        }
        if let Ok(resp) = ep_req.call() {
            if let Ok(ej) = resp.into_json::<Value>() {
                if let Some(arr) = ej.get("endpoints").and_then(Value::as_array) {
                    overview.endpoints = parse_endpoints(arr);
                }
            }
        }

        let mut dev_req = agent.get(&format!("{base}/api/v1/devices"));
        if let Some(ref h) = auth_header {
            dev_req = dev_req.set("Authorization", h);
        }
        if let Ok(resp) = dev_req.call() {
            if let Ok(dj) = resp.into_json::<Value>() {
                if let Some(arr) = dj.as_array() {
                    overview.paired_device_count = Some(arr.len());
                }
            }
        }
    }

    /// 以无黑框受管子进程拉起官方 `mgy run -qr=false`
    pub fn start_managed(&self, app: &AppHandle) -> Result<GatewayOverview, String> {
        if self.poll_managed_pid().is_some() {
            return Ok(self.get_overview(false));
        }

        let current = self.get_overview(true);
        if current.ownership == "running_external" {
            return Err(
                "检测到本机已有外部 mgy 实例正在运行，请先点击「停止外部实例并托管」后再启动。"
                    .to_string(),
            );
        }

        let Some(mgy_bin) = self.resolve_mgy_binary() else {
            return Err("未找到官方 mgy 程序，请在「设置」页面指定路径。".to_string());
        };
        let data_dir = self.active_data_dir();

        let mut cmd = Command::new(&mgy_bin);
        cmd.arg("run")
            .arg("-qr=false")
            .arg("--data-dir")
            .arg(&data_dir)
            .env("MULTIGRAVITY_DATA_DIR", &data_dir)
            .env("MGY_DISABLE_REMOTE_UPDATE", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        if let Some(parent) = mgy_bin.parent() {
            cmd.current_dir(parent);
        }
        #[cfg(windows)]
        {
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        let mut child = cmd
            .spawn()
            .map_err(|e| format!("启动 mgy 失败: {e}"))?;
        let pid = child.id();

        #[cfg(windows)]
        let job = attach_kill_on_close_job(&child);

        let stdout = child.stdout.take();
        let stderr = child.stderr.take();

        {
            let mut guard = self.managed.lock().unwrap();
            *guard = Some(ManagedProcess {
                child,
                pid,
                #[cfg(windows)]
                _job: job,
            });
        }

        self.push_log(
            Some(app),
            "desktop",
            &format!("已启动受管 mgy 进程 (PID {pid})，路径: {}", mgy_bin.display()),
        );

        if let Some(out) = stdout {
            let logs = Arc::clone(&self.logs);
            let seq = Arc::clone(&self.next_log_seq);
            let handle = app.clone();
            thread::spawn(move || pump_pipe(out, "stdout", logs, seq, handle));
        }
        if let Some(err) = stderr {
            let logs = Arc::clone(&self.logs);
            let seq = Arc::clone(&self.next_log_seq);
            let handle = app.clone();
            thread::spawn(move || pump_pipe(err, "stderr", logs, seq, handle));
        }

        for _ in 0..20 {
            thread::sleep(Duration::from_millis(300));
            if self.poll_managed_pid().is_none() {
                return Err(
                    "mgy 进程启动后意外退出，请查看「实时日志」排查端口冲突或配置错误。"
                        .to_string(),
                );
            }
            let st = self.get_overview(false);
            if st.gateway_online {
                return Ok(st);
            }
        }

        Ok(self.get_overview(false))
    }

    /// 优雅停止当前受管子进程（具备 stop.v1 时通过 `mgy stop --no-service --json` 走四重校验停机）
    pub fn stop_managed(&self, app: Option<&AppHandle>) -> Result<(), String> {
        self.cancel_pair_wait();

        let data_dir = self.active_data_dir();
        if let Some(bin) = self.resolve_mgy_binary() {
            let (_, _, caps) = self.probe_binary_meta(&bin);
            if has_cap(&caps, "stop.v1") {
                if let Err(err) = run_mgy_json(&bin, &["stop", "--no-service"], Some(&data_dir)) {
                    // 若仍持有受管句柄，下面会回退回收；记录一条提示便于排查
                    self.push_log(
                        app,
                        "desktop",
                        &format!("优雅停机返回提示 ({}): {}", err.code, err.message),
                    );
                }
            }
        }

        let mut guard = self.managed.lock().unwrap();
        if let Some(mut proc) = guard.take() {
            let pid = proc.pid;
            let mut exited = false;
            for _ in 0..15 {
                if let Ok(Some(_)) = proc.child.try_wait() {
                    exited = true;
                    break;
                }
                thread::sleep(Duration::from_millis(200));
            }
            if !exited {
                let _ = proc.child.kill();
                let _ = proc.child.wait();
            }
            self.push_log(app, "desktop", &format!("已停止受管 mgy 进程 (PID {pid})"));
        }
        Ok(())
    }

    pub fn restart_managed(&self, app: &AppHandle) -> Result<GatewayOverview, String> {
        self.stop_managed(Some(app))?;
        thread::sleep(Duration::from_millis(300));
        self.start_managed(app)
    }

    /// 经用户确认后，使用官方 `mgy stop --json` 优雅停止外部实例（含自动防后台服务拉复活），再切回桌面端托管
    pub fn takeover_external_instance(&self, app: &AppHandle) -> Result<GatewayOverview, String> {
        self.cancel_pair_wait();
        let data_dir = self.active_data_dir();
        let Some(bin) = self.resolve_mgy_binary() else {
            return Err("未找到官方 mgy 程序，无法停止外部实例。".to_string());
        };
        let (_, _, caps) = self.probe_binary_meta(&bin);

        if has_cap(&caps, "stop.v1") {
            match run_mgy_json(&bin, &["stop"], Some(&data_dir)) {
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
                    return self.start_managed(app);
                }
                Err(err) => {
                    return Err(format_cli_error_message("停止外部实例", &err));
                }
            }
        }

        // 旧版 mgy 兼容回退
        let _ = run_hidden_command(&bin, &["service", "stop"], Some(&data_dir));
        #[cfg(windows)]
        {
            let _ = Command::new("taskkill")
                .args(["/IM", "mgy.exe", "/T", "/F"])
                .creation_flags(CREATE_NO_WINDOW)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
        #[cfg(not(windows))]
        {
            let _ = Command::new("pkill")
                .args(["-TERM", "-x", "mgy"])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }

        self.push_log(
            Some(app),
            "desktop",
            "已停止外部 mgy 实例，正在切换为桌面端托管...",
        );
        thread::sleep(Duration::from_millis(700));
        self.start_managed(app)
    }

    /// 通过官方 `mgy service uninstall --json` 停止并移除系统后台服务
    pub fn uninstall_os_service(&self, app: &AppHandle) -> Result<ServiceUninstallView, String> {
        let Some(bin) = self.resolve_mgy_binary() else {
            return Err("未找到官方 mgy 程序。".to_string());
        };
        let (_, _, caps) = self.probe_binary_meta(&bin);
        if !has_cap(&caps, "stop.v1") {
            return Err("当前 mgy 版本不支持 `mgy service uninstall --json`，请先升级 mgy。".to_string());
        }
        let data_dir = self.active_data_dir();
        let data = run_mgy_json(&bin, &["service", "uninstall"], Some(&data_dir))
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
        if view.removed {
            self.push_log(
                Some(app),
                "desktop",
                &format!("已卸载系统后台服务 {} ({})", view.name, view.backend),
            );
        }
        Ok(view)
    }

    /// 签发一次性配对二维码会话（pair.v1 模式下自动向网关请求静默模式，零日志泄露）
    pub fn create_pairing_session(&self) -> Result<PairingSessionInfo, String> {
        self.cancel_pair_wait();

        let overview = self.get_overview(false);
        if !overview.gateway_online {
            return Err("网关当前未运行，请先启动网关再生成配对二维码。".to_string());
        }
        let data_dir = self.active_data_dir();

        if let Some(bin) = self.resolve_mgy_binary() {
            if has_cap(&overview.capabilities, "pair.v1") {
                let d = run_mgy_json(&bin, &["pair"], Some(&data_dir))
                    .map_err(|e| format_cli_error_message("生成配对码", &e))?;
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
                return Ok(PairingSessionInfo {
                    code: d
                        .get("code")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                    uri: d
                        .get("uri")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                    expires_at: d
                        .get("expires_at")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                    expires_in_seconds: expires_in,
                    supports_wait: session_id.is_some(),
                    session_id,
                    endpoints,
                });
            }
        }

        // 旧版 mgy 回退走本机回环 POST /api/v1/auth/session
        let base = format!("http://{}:{}", overview.listen_host, overview.listen_port);
        let token = read_admin_token(&data_dir);
        let agent = ureq::AgentBuilder::new()
            .timeout(Duration::from_secs(4))
            .build();
        let mut req = agent.post(&format!("{base}/api/v1/auth/session"));
        if let Some(ref t) = token {
            req = req.set("Authorization", &format!("Bearer {t}"));
        }
        match req.call() {
            Ok(resp) => {
                let v = resp
                    .into_json::<Value>()
                    .map_err(|e| format!("解析配对响应失败: {e}"))?;
                Ok(PairingSessionInfo {
                    code: v
                        .get("code")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                    uri: v
                        .get("uri")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                    expires_at: v
                        .get("expires_at")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                    expires_in_seconds: 300,
                    session_id: v
                        .get("session_id")
                        .and_then(Value::as_str)
                        .map(String::from),
                    endpoints: overview.endpoints,
                    supports_wait: false,
                })
            }
            Err(ureq::Error::Status(429, _)) => {
                Err("生成配对码过于频繁（每分钟最多 5 次），请稍候 60 秒后重试。".to_string())
            }
            Err(ureq::Error::Status(401, _)) => {
                Err("管理员令牌校验未通过，请检查数据目录中的 admin_token。".to_string())
            }
            Err(e) => Err(format!("向本地网关申请配对码失败: {e}")),
        }
    }

    /// 两步式配对第二步：后台阻塞等待 `mgy pair --wait-session <id> --timeout <sec> --json`
    /// 可随时被 `cancel_pair_wait`、刷新二维码或退出程序秒级中止，不留孤儿进程。
    pub fn wait_pairing_session(
        &self,
        session_id: &str,
        timeout_sec: u32,
    ) -> Result<PairWaitResult, String> {
        let sid = session_id.trim();
        if sid.is_empty() {
            return Err("缺少配对会话 ID".to_string());
        }
        let Some(bin) = self.resolve_mgy_binary() else {
            return Err("未找到官方 mgy 程序".to_string());
        };
        let clamped_timeout = timeout_sec.clamp(1, 300);
        let data_dir = self.active_data_dir();

        // 先停止旧的等待子进程
        self.cancel_pair_wait();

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
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        let mut child = cmd
            .spawn()
            .map_err(|e| format!("启动配对等待进程失败: {e}"))?;
        let mut stdout = child
            .stdout
            .take()
            .ok_or_else(|| "无法读取配对等待输出流".to_string())?;

        let my_gen = self.pair_wait_gen.fetch_add(1, Ordering::SeqCst);
        {
            let mut guard = self.active_pair_wait.lock().unwrap();
            *guard = Some(ActivePairWait { gen: my_gen, child });
        }

        // 不持锁阻塞读取直到子进程输出完毕或被 cancel_pair_wait 终止
        let mut raw = String::new();
        let _ = stdout.read_to_string(&mut raw);

        // 回收子进程并判断是否被外部取消
        let was_cancelled = {
            let mut guard = self.active_pair_wait.lock().unwrap();
            match guard.as_mut() {
                Some(active) if active.gen == my_gen => {
                    let mut owned = guard.take().unwrap();
                    let _ = owned.child.wait();
                    false
                }
                _ => true,
            }
        };

        if raw.trim().is_empty() {
            if was_cancelled {
                return Ok(PairWaitResult {
                    status: "cancelled".to_string(),
                    device: None,
                    message: String::new(),
                });
            }
            return Ok(PairWaitResult {
                status: "gateway_offline".to_string(),
                device: None,
                message: "等待扫码连接已断开".to_string(),
            });
        }

        match parse_cli_json_envelope(&raw) {
            Ok(data) => {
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

    /// 列出已配对设备（支持 devices.v1 在线与离线双模式，脱敏字段）
    pub fn list_devices(&self) -> Result<DevicesListView, String> {
        let data_dir = self.active_data_dir();

        if let Some(bin) = self.resolve_mgy_binary() {
            let (_, _, caps) = self.probe_binary_meta(&bin);
            if has_cap(&caps, "devices.v1") {
                let d = run_mgy_json(&bin, &["list"], Some(&data_dir))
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
                return Ok(DevicesListView {
                    source,
                    devices,
                    warnings,
                });
            }
        }

        // 旧版 mgy 兼容回退
        let overview = self.get_overview(false);
        if !overview.gateway_online {
            return Err("网关当前未运行，请先启动网关查看在线已配对设备。".to_string());
        }
        let base = format!("http://{}:{}", overview.listen_host, overview.listen_port);
        let token = read_admin_token(&data_dir);
        let agent = ureq::AgentBuilder::new()
            .timeout(Duration::from_secs(3))
            .build();
        let mut req = agent.get(&format!("{base}/api/v1/devices"));
        if let Some(ref t) = token {
            req = req.set("Authorization", &format!("Bearer {t}"));
        }
        let resp = req.call().map_err(|e| format!("获取设备列表失败: {e}"))?;
        let arr = resp
            .into_json::<Vec<Value>>()
            .map_err(|e| format!("解析设备列表失败: {e}"))?;

        Ok(DevicesListView {
            source: "online".to_string(),
            devices: parse_paired_devices(&arr),
            warnings: Vec::new(),
        })
    }

    /// 吊销单台设备授权（支持 devices.v1 在线与离线安全持锁吊销）
    pub fn revoke_device(&self, device_id: &str) -> Result<(), String> {
        let clean = device_id.trim();
        if clean.is_empty() {
            return Err("设备 ID 不能为空".to_string());
        }
        let data_dir = self.active_data_dir();

        if let Some(bin) = self.resolve_mgy_binary() {
            let (_, _, caps) = self.probe_binary_meta(&bin);
            if has_cap(&caps, "devices.v1") {
                run_mgy_json(&bin, &["clear", clean], Some(&data_dir))
                    .map_err(|e| format_cli_error_message("吊销设备授权", &e))?;
                return Ok(());
            }
        }

        // 旧版 mgy 兼容回退
        let overview = self.get_overview(false);
        if !overview.gateway_online {
            return Err("网关未运行，无法执行在线吊销。".to_string());
        }
        let base = format!("http://{}:{}", overview.listen_host, overview.listen_port);
        let token = read_admin_token(&data_dir);
        let agent = ureq::AgentBuilder::new()
            .timeout(Duration::from_secs(3))
            .build();
        let mut req = agent.delete(&format!("{base}/api/v1/devices/{clean}"));
        if let Some(ref t) = token {
            req = req.set("Authorization", &format!("Bearer {t}"));
        }
        req.call().map_err(|e| format!("吊销设备失败: {e}"))?;
        Ok(())
    }

    /// 清空全部已配对设备授权（通过官方 `mgy clear --all --yes --json`）
    pub fn revoke_all_devices(&self) -> Result<usize, String> {
        let data_dir = self.active_data_dir();
        let Some(bin) = self.resolve_mgy_binary() else {
            return Err("未找到官方 mgy 程序。".to_string());
        };
        let (_, _, caps) = self.probe_binary_meta(&bin);
        if !has_cap(&caps, "devices.v1") {
            return Err("当前 mgy 版本不支持批量 JSON 吊销，请先升级 mgy。".to_string());
        }
        let d = run_mgy_json(&bin, &["clear", "--all", "--yes"], Some(&data_dir))
            .map_err(|e| format_cli_error_message("清空全部设备授权", &e))?;
        Ok(d.get("cleared_count")
            .and_then(Value::as_u64)
            .unwrap_or(0) as usize)
    }

    /// 检查官方 mgy 更新（update.v1 模式下走纯结构化 `mgy update --check --json`）
    pub fn check_mgy_update(&self) -> Result<UpdateCheckView, String> {
        let Some(bin) = self.resolve_mgy_binary() else {
            return Err("未找到官方 mgy 程序，无法检查更新。".to_string());
        };
        let (cur_ver, fallback_source, caps) = self.probe_binary_meta(&bin);
        let data_dir = self.active_data_dir();

        if has_cap(&caps, "update.v1") {
            let d = run_mgy_json(&bin, &["update", "--check"], Some(&data_dir))
                .map_err(|e| format_cli_error_message("检查更新", &e))?;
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
            let up_to_date = d
                .get("up_to_date")
                .and_then(Value::as_bool)
                .unwrap_or(true);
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

            let message = if up_to_date {
                format!("当前已是最新版本 v{current_version}")
            } else if install_source == "winget" || install_source == "homebrew" {
                format!(
                    "发现新版本 v{latest_version}（当前 v{current_version}）。当前由 {install_source} 管理，建议执行 `{upgrade_command}` 升级。"
                )
            } else {
                format!("发现新版本 v{latest_version}（当前 v{current_version}），可直接点击下方按钮一键更新。")
            };

            return Ok(UpdateCheckView {
                current_version,
                latest_version,
                tag,
                release_tag,
                channel,
                up_to_date,
                update_available: !up_to_date,
                install_source,
                upgrade_command,
                release_url: "https://github.com/GHSaiMo/antigravity-mobile/releases/latest"
                    .to_string(),
                message,
            });
        }

        // 旧版 mgy 兼容回退
        let out = run_hidden_command(&bin, &["update", "--check"], Some(&data_dir))
            .unwrap_or_else(|| "未能获取更新信息，请检查网络连接。".to_string());
        let update_available =
            out.contains("发现新版本") || out.to_ascii_lowercase().contains("new version");
        Ok(UpdateCheckView {
            current_version: cur_ver,
            latest_version: String::new(),
            tag: String::new(),
            release_tag: String::new(),
            channel: "stable".to_string(),
            up_to_date: !update_available,
            update_available,
            install_source: fallback_source,
            upgrade_command: "mgy update".to_string(),
            release_url: "https://github.com/GHSaiMo/antigravity-mobile/releases/latest"
                .to_string(),
            message: out.trim().to_string(),
        })
    }

    /// 通过官方 `mgy update --json` 执行静默更新，清晰反馈 package_managed / binary_locked / restart_required
    pub fn apply_mgy_update(&self, app: &AppHandle) -> Result<UpdateApplyView, String> {
        let Some(bin) = self.resolve_mgy_binary() else {
            return Err("未找到官方 mgy 程序，无法执行更新。".to_string());
        };
        let (cur_ver, fallback_source, caps) = self.probe_binary_meta(&bin);
        if !has_cap(&caps, "update.v1") {
            return Err("当前 mgy 版本不支持 `--json` 一键更新，请先手动升级一次 mgy。".to_string());
        }
        let data_dir = self.active_data_dir();

        match run_mgy_json(&bin, &["update"], Some(&data_dir)) {
            Ok(d) => {
                let updated = d.get("updated").and_then(Value::as_bool).unwrap_or(false);
                let up_to_date = d
                    .get("up_to_date")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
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
                let checksum_verified = d
                    .get("checksum_verified")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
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

                if updated {
                    self.push_log(
                        Some(app),
                        "desktop",
                        &format!("mgy 已更新: v{current_version} -> v{latest_version}"),
                    );
                }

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
                    error_code: None,
                    message,
                })
            }
            Err(err) => {
                let install_source = err
                    .details
                    .as_ref()
                    .and_then(|d| d.get("install_source"))
                    .and_then(Value::as_str)
                    .unwrap_or(&fallback_source)
                    .to_string();
                let upgrade_command = err
                    .details
                    .as_ref()
                    .and_then(|d| d.get("upgrade_command"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let message = format_cli_error_message("更新 mgy", &err);
                Ok(UpdateApplyView {
                    updated: false,
                    up_to_date: false,
                    current_version: cur_ver,
                    latest_version: String::new(),
                    checksum_verified: false,
                    install_source,
                    upgrade_command,
                    gateway_running: false,
                    running_version: String::new(),
                    service_installed: false,
                    restart_required: false,
                    error_code: Some(err.code),
                    message,
                })
            }
        }
    }
}

fn has_cap(caps: &[String], target: &str) -> bool {
    caps.iter().any(|c| c == target)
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

/// 调用官方 `mgy <args...> [--data-dir <dir>] --json` 并按 v1 信封解析结果
fn run_mgy_json(
    bin: &Path,
    args: &[&str],
    data_dir: Option<&Path>,
) -> Result<Value, CliJsonError> {
    let mut cmd = Command::new(bin);
    cmd.args(args);
    if let Some(dir) = data_dir {
        cmd.arg("--data-dir")
            .arg(dir)
            .env("MULTIGRAVITY_DATA_DIR", dir);
    }
    cmd.arg("--json").stdin(Stdio::null());
    #[cfg(windows)]
    {
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let output = cmd.output().map_err(|e| CliJsonError {
        code: "internal_error".to_string(),
        message: format!("无法启动 mgy 进程: {e}"),
        retry_after_seconds: None,
        details: None,
    })?;

    let raw = String::from_utf8_lossy(&output.stdout).to_string();
    if raw.trim().is_empty() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(CliJsonError {
            code: "internal_error".to_string(),
            message: if stderr.is_empty() {
                "mgy 未返回有效的 JSON 输出".to_string()
            } else {
                stderr
            },
            retry_after_seconds: None,
            details: None,
        });
    }
    parse_cli_json_envelope(&raw)
}

fn parse_cli_json_envelope(raw: &str) -> Result<Value, CliJsonError> {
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

    if v.get("ok").and_then(Value::as_bool) == Some(true) {
        return Ok(v.get("data").cloned().unwrap_or(Value::Null));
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
            "目标 mgy.exe 正在被运行中的旧进程占用，请先点击「停止」关闭网关后再更新。".to_string()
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

fn pump_pipe<R: std::io::Read>(
    reader: R,
    stream: &str,
    logs: Arc<Mutex<VecDeque<LogEntry>>>,
    next_seq: Arc<Mutex<u64>>,
    app: AppHandle,
) {
    let buf = BufReader::new(reader);
    for line in buf.lines().map_while(Result::ok) {
        let cleaned = line.trim_end_matches(&['\r', '\n'][..]);
        if cleaned.is_empty() {
            continue;
        }
        let seq = {
            let mut s = next_seq.lock().unwrap();
            let cur = *s;
            *s += 1;
            cur
        };
        let entry = LogEntry {
            seq,
            timestamp: Utc::now().format("%H:%M:%S").to_string(),
            stream: stream.to_string(),
            level: infer_log_level(cleaned, stream),
            message: cleaned.to_string(),
        };
        {
            let mut ring = logs.lock().unwrap();
            if ring.len() >= MAX_LOG_LINES {
                ring.pop_front();
            }
            ring.push_back(entry.clone());
        }
        let _ = app.emit("mgy-log", &entry);
    }
}

fn infer_log_level(msg: &str, stream: &str) -> String {
    let lower = msg.to_ascii_lowercase();
    if lower.contains("[error]") || lower.contains("panic:") || msg.contains("❌") {
        "error".to_string()
    } else if lower.contains("[warn]") || lower.contains("warning") || msg.contains("⚠️") {
        "warn".to_string()
    } else if stream == "stderr" && (lower.contains("err=") || lower.contains("failed")) {
        "warn".to_string()
    } else {
        "info".to_string()
    }
}

fn sanitize_log_line(line: &str) -> String {
    let mut s = line.to_string();
    for marker in ["Bearer ", "token=", "code=", "pk=", "admin_token="] {
        if let Some(idx) = s.find(marker) {
            let start = idx + marker.len();
            let end = s[start..]
                .find(|c: char| c.is_whitespace() || c == '&' || c == '"' || c == '\'')
                .map(|off| start + off)
                .unwrap_or(s.len());
            s.replace_range(start..end, "<redacted>");
        }
    }
    s
}

fn apply_cli_status_json(overview: &mut GatewayOverview, d: &Value) {
    overview.gateway_online = d.get("state").and_then(Value::as_str) == Some("online");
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
        }
        if let Some(p) = listen.get("port").and_then(Value::as_u64) {
            overview.listen_port = p as u16;
        }
        if let Some(u) = listen.get("probe_url").and_then(Value::as_str) {
            if !u.trim().is_empty() {
                overview.workbench_url = format!("{}/", u.trim_end_matches('/'));
            }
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
    }
    if let Some(arr) = d.get("warnings").and_then(Value::as_array) {
        overview.warnings = arr
            .iter()
            .filter_map(Value::as_str)
            .map(String::from)
            .collect();
    }
}

fn run_hidden_command(bin: &Path, args: &[&str], data_dir: Option<&Path>) -> Option<String> {
    let mut cmd = Command::new(bin);
    cmd.args(args).stdin(Stdio::null());
    if let Some(dir) = data_dir {
        cmd.env("MULTIGRAVITY_DATA_DIR", dir);
    }
    #[cfg(windows)]
    {
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let output = cmd.output().ok()?;
    let text = String::from_utf8_lossy(&output.stdout).to_string();
    if !text.trim().is_empty() {
        Some(text)
    } else {
        let err_text = String::from_utf8_lossy(&output.stderr).to_string();
        if !err_text.trim().is_empty() {
            Some(err_text)
        } else {
            None
        }
    }
}

fn read_admin_token(data_dir: &Path) -> Option<String> {
    if let Ok(tok) = std::env::var("MULTIGRAVITY_ADMIN_TOKEN") {
        let t = tok.trim();
        if !t.is_empty() {
            return Some(t.to_string());
        }
    }
    let content = fs::read_to_string(data_dir.join("admin_token")).ok()?;
    let trimmed = content.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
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

pub fn discover_mgy_binary() -> Option<PathBuf> {
    let bin_name = if cfg!(windows) { "mgy.exe" } else { "mgy" };

    // 1. 环境变量显式指定
    if let Ok(env_bin) = std::env::var("MULTIGRAVITY_MGY_PATH") {
        let pb = PathBuf::from(env_bin.trim());
        if pb.is_file() {
            return Some(pb);
        }
    }

    // 2. 应用同目录便携 mgy
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let local = dir.join(bin_name);
            if local.is_file() {
                return Some(local);
            }
        }
    }

    // 3. 系统 PATH
    if let Ok(path_var) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join(bin_name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }

    // 4. 跨平台通用默认安装路径
    let mut fallbacks: Vec<PathBuf> = Vec::new();
    if let Ok(home) = std::env::var("USERPROFILE").or_else(|_| std::env::var("HOME")) {
        let h = PathBuf::from(home);
        fallbacks.push(h.join(".local").join("bin").join(bin_name));
    }
    #[cfg(windows)]
    {
        if let Ok(local_app) = std::env::var("LOCALAPPDATA") {
            fallbacks.push(
                PathBuf::from(local_app)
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
    fallbacks.into_iter().find(|p| p.is_file())
}

fn app_prefs_path() -> PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let portable = dir.join("multigravity-desktop.json");
            // 开发期 target/debug 或 target/release 下统一读写数据目录，独立发布目录优先便携存储
            if !dir.to_string_lossy().contains("target") {
                return portable;
            }
        }
    }
    resolve_data_dir(None).join("desktop-companion.json")
}

fn load_app_preferences() -> AppPreferences {
    let path = app_prefs_path();
    fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn save_app_preferences(prefs: &AppPreferences) -> Result<(), String> {
    let path = app_prefs_path();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建配置目录失败: {e}"))?;
    }
    let body = serde_json::to_string_pretty(prefs).map_err(|e| e.to_string())?;
    fs::write(&path, body).map_err(|e| format!("保存应用设置失败: {e}"))
}

/// Windows 原生 HKCU Run 键管理开机自启（零管理员权限、卸载可一键清除）
#[cfg(windows)]
pub fn get_windows_autostart() -> bool {
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY_CURRENT_USER, KEY_READ,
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
        let mut data_len: u32 = 0;
        let rc = RegQueryValueExW(
            hkey,
            val_name.as_ptr(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut data_len,
        );
        RegCloseKey(hkey);
        rc == 0 && data_len > 0
    }
}

#[cfg(not(windows))]
pub fn get_windows_autostart() -> bool {
    false
}

#[cfg(windows)]
pub fn set_windows_autostart(enabled: bool) -> Result<bool, String> {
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
        let exe = std::env::current_exe().map_err(|e| format!("无法获取当前程序路径: {e}"))?;
        let cmd_val = format!("\"{}\" --minimized\0", exe.display());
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

#[cfg(not(windows))]
pub fn set_windows_autostart(_enabled: bool) -> Result<bool, String> {
    Err("当前平台暂未接入系统登录项管理".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_v1_ok_and_error_envelopes() {
        let ok_raw = r#"{"schema_version":1,"command":"version","ok":true,"data":{"version":"1.3.4","capabilities":["envelope.v1"]}}"#;
        let data = parse_cli_json_envelope(ok_raw).expect("ok envelope");
        assert_eq!(data.get("version").and_then(Value::as_str), Some("1.3.4"));

        let rl_raw = r#"{"schema_version":1,"command":"pair","ok":false,"error":{"code":"rate_limited","message":"too many","retry_after_seconds":45}}"#;
        let err = parse_cli_json_envelope(rl_raw).expect_err("rate_limited");
        assert_eq!(err.code, "rate_limited");
        assert_eq!(err.retry_after_seconds, Some(45));
        assert!(format_cli_error_message("生成配对码", &err).contains("45 秒"));

        let pm_raw = r#"{"schema_version":1,"command":"update","ok":false,"error":{"code":"package_managed","message":"winget","retry_after_seconds":null,"details":{"install_source":"winget","upgrade_command":"winget upgrade GHSaiMo.Multigravity"}}}"#;
        let pm_err = parse_cli_json_envelope(pm_raw).expect_err("package_managed");
        let msg = format_cli_error_message("更新 mgy", &pm_err);
        assert!(msg.contains("winget upgrade GHSaiMo.Multigravity"));
    }

    #[test]
    fn redacts_sensitive_log_markers() {
        let line = "GET /api/v1/auth?code=secret123&pk=pub456 Authorization: Bearer tok_xyz";
        let sanitized = sanitize_log_line(line);
        assert!(!sanitized.contains("secret123"));
        assert!(!sanitized.contains("pub456"));
        assert!(!sanitized.contains("tok_xyz"));
    }
}
