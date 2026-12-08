use crate::env_config::{load_env_settings, resolve_data_dir, resolve_env_path};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::VecDeque;
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;
use tauri::{AppHandle, Emitter};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const MAX_LOG_LINES: usize = 2000;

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
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PairingSessionInfo {
    pub code: String,
    pub uri: String,
    pub expires_at: String,
    pub session_id: Option<String>,
    pub endpoints: Vec<EndpointInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PairedDeviceView {
    pub id: String,
    pub name: String,
    pub platform: String,
    pub created_at: String,
    pub last_seen_at: String,
    pub e2ee_ready: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateCheckView {
    pub current_version: String,
    pub latest_version: String,
    pub update_available: bool,
    pub install_source: String,
    pub release_url: String,
    pub message: String,
}

struct ManagedProcess {
    child: Child,
    pid: u32,
    #[cfg(windows)]
    _job: Option<WinJobGuard>,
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
    logs: Arc<Mutex<VecDeque<LogEntry>>>,
    next_log_seq: Arc<Mutex<u64>>,
}

impl GatewayManager {
    pub fn new() -> Self {
        let prefs = load_app_preferences();
        Self {
            prefs: Mutex::new(prefs),
            managed: Mutex::new(None),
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
            .map(|e| format!("{} [{}] {}", e.timestamp, e.level.to_uppercase(), sanitize_log_line(&e.message)))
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

    /// 探测 mgy.exe 版本与 v1 --json 能力列表
    fn probe_binary_meta(&self, mgy_bin: &Path) -> (String, String, Vec<String>) {
        // 优先走冻结的 v1 契约 `mgy version --json`
        if let Some(out) = run_hidden_command(mgy_bin, &["version", "--json"], None) {
            if let Ok(v) = serde_json::from_str::<Value>(out.trim()) {
                if v.get("ok").and_then(Value::as_bool) == Some(true) {
                    if let Some(data) = v.get("data") {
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
                }
            }
        }
        // 兼容尚未合入 PR #1 的正式版 `mgy version`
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
            None => (String::new(), false, String::new(), "unknown".to_string(), Vec::new()),
        };

        let mut overview = GatewayOverview {
            mgy_path: mgy_path_str,
            mgy_found,
            mgy_version,
            install_source,
            capabilities: capabilities.clone(),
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
            warnings: Vec::new(),
        };

        // 优先走官方 `mgy status --json` 契约（当 mgy 已具备 status.v1 能力时）
        if let Some(bin) = &mgy_bin {
            if capabilities.iter().any(|c| c == "status.v1") {
                let mut args = vec!["status", "--json"];
                if !check_service {
                    args.push("--no-service");
                }
                if let Some(raw) = run_hidden_command(bin, &args, Some(&data_dir)) {
                    if let Ok(v) = serde_json::from_str::<Value>(raw.trim()) {
                        if v.get("ok").and_then(Value::as_bool) == Some(true) {
                            if let Some(d) = v.get("data") {
                                apply_cli_status_json(&mut overview, d);
                                if overview.gateway_online && managed_pid.is_none() {
                                    overview.ownership = "running_external".to_string();
                                }
                                return overview;
                            }
                        }
                    }
                }
            }
        }

        // 开发期平滑回退：直接做无凭据身份校验后再查本机回环接口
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

        // /gateway/status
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

        // /api/v1/auth/endpoints
        let mut ep_req = agent.get(&format!("{base}/api/v1/auth/endpoints"));
        if let Some(ref h) = auth_header {
            ep_req = ep_req.set("Authorization", h);
        }
        if let Ok(resp) = ep_req.call() {
            if let Ok(ej) = resp.into_json::<Value>() {
                if let Some(arr) = ej.get("endpoints").and_then(Value::as_array) {
                    overview.endpoints = arr
                        .iter()
                        .filter_map(|item| {
                            Some(EndpointInfo {
                                endpoint_type: item.get("type")?.as_str()?.to_string(),
                                url: item.get("url")?.as_str()?.to_string(),
                            })
                        })
                        .collect();
                }
            }
        }

        // /api/v1/devices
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
            return Err("检测到本机已有外部 mgy 实例正在运行，请先点击「停止外部实例并切换托管」后再启动。".to_string());
        }

        let Some(mgy_bin) = self.resolve_mgy_binary() else {
            return Err("未找到 mgy.exe，请在「设置」页面指定官方 mgy.exe 路径。".to_string());
        };
        let data_dir = self.active_data_dir();

        let mut cmd = Command::new(&mgy_bin);
        cmd.arg("run")
            .arg("-qr=false")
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
            .map_err(|e| format!("启动 mgy.exe 失败: {e}"))?;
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

        // 后台线程实时读取 stdout / stderr 推送到日志页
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

        // 等待最多 6 秒直到本机 /healthz 就绪
        for _ in 0..20 {
            thread::sleep(Duration::from_millis(300));
            if self.poll_managed_pid().is_none() {
                return Err("mgy 进程启动后意外退出，请查看「实时日志」排查端口冲突或配置错误。".to_string());
            }
            let st = self.get_overview(false);
            if st.gateway_online {
                return Ok(st);
            }
        }

        Ok(self.get_overview(false))
    }

    /// 停止当前受管子进程（具备 stop.v1 时优先调用优雅 `mgy stop --json`，否则终止受管句柄）
    pub fn stop_managed(&self, app: Option<&AppHandle>) -> Result<(), String> {
        let data_dir = self.active_data_dir();
        if let Some(bin) = self.resolve_mgy_binary() {
            let (_, _, caps) = self.probe_binary_meta(&bin);
            if caps.iter().any(|c| c == "stop.v1") {
                let _ = run_hidden_command(&bin, &["stop", "--json"], Some(&data_dir));
            }
        }

        let mut guard = self.managed.lock().unwrap();
        if let Some(mut proc) = guard.take() {
            let pid = proc.pid;
            // 给优雅停机最多 2 秒缓冲
            let mut exited = false;
            for _ in 0..10 {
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

    /// 经用户明确确认后，一键停止外部冲突 mgy 实例（若存在后台 service 则一并停用），随后切回桌面端托管
    pub fn takeover_external_instance(&self, app: &AppHandle) -> Result<GatewayOverview, String> {
        let data_dir = self.active_data_dir();
        if let Some(bin) = self.resolve_mgy_binary() {
            let (_, _, caps) = self.probe_binary_meta(&bin);
            if caps.iter().any(|c| c == "stop.v1") {
                let _ = run_hidden_command(&bin, &["stop", "--json"], Some(&data_dir));
            } else {
                // 尝试优雅停止可能存在的后台服务
                let _ = run_hidden_command(&bin, &["service", "stop"], Some(&data_dir));
            }
        }

        // 若外部独立 mgy.exe 仍在占用端口，按用户确认清理外部 mgy 进程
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

        self.push_log(Some(app), "desktop", "已停止外部 mgy 实例，正在切换为桌面端托管...");
        thread::sleep(Duration::from_millis(700));
        self.start_managed(app)
    }

    /// 签发一次性配对二维码会话（仅驻内存，不写日志）
    pub fn create_pairing_session(&self) -> Result<PairingSessionInfo, String> {
        let overview = self.get_overview(false);
        if !overview.gateway_online {
            return Err("网关当前未运行，请先启动网关再生成配对二维码。".to_string());
        }
        let data_dir = self.active_data_dir();

        // 若支持 pair.v1 契约则优先走 CLI --json
        if let Some(bin) = self.resolve_mgy_binary() {
            if overview.capabilities.iter().any(|c| c == "pair.v1") {
                if let Some(raw) = run_hidden_command(&bin, &["pair", "--json"], Some(&data_dir)) {
                    if let Ok(v) = serde_json::from_str::<Value>(raw.trim()) {
                        if v.get("ok").and_then(Value::as_bool) == Some(true) {
                            if let Some(d) = v.get("data") {
                                return Ok(PairingSessionInfo {
                                    code: d.get("code").and_then(Value::as_str).unwrap_or("").to_string(),
                                    uri: d.get("uri").and_then(Value::as_str).unwrap_or("").to_string(),
                                    expires_at: d.get("expires_at").and_then(Value::as_str).unwrap_or("").to_string(),
                                    session_id: d.get("session_id").and_then(Value::as_str).map(String::from),
                                    endpoints: overview.endpoints,
                                });
                            }
                        } else if let Some(msg) = v.pointer("/error/message").and_then(Value::as_str) {
                            return Err(msg.to_string());
                        }
                    }
                }
            }
        }

        // 回退走本机回环 POST /api/v1/auth/session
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
                    code: v.get("code").and_then(Value::as_str).unwrap_or("").to_string(),
                    uri: v.get("uri").and_then(Value::as_str).unwrap_or("").to_string(),
                    expires_at: v.get("expires_at").and_then(Value::as_str).unwrap_or("").to_string(),
                    session_id: v.get("session_id").and_then(Value::as_str).map(String::from),
                    endpoints: overview.endpoints,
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

    pub fn list_devices(&self) -> Result<Vec<PairedDeviceView>, String> {
        let overview = self.get_overview(false);
        if !overview.gateway_online {
            return Err("网关当前未运行，请先启动网关查看在线已配对设备。".to_string());
        }
        let data_dir = self.active_data_dir();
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

        let devices = arr
            .into_iter()
            .map(|d| PairedDeviceView {
                id: d
                    .get("id")
                    .or_else(|| d.get("device_id"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                name: d
                    .get("name")
                    .or_else(|| d.get("device_name"))
                    .and_then(Value::as_str)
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
                e2ee_ready: d
                    .get("e2ee_ready")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            })
            .collect();
        Ok(devices)
    }

    pub fn revoke_device(&self, device_id: &str) -> Result<(), String> {
        let clean = device_id.trim();
        if clean.is_empty() {
            return Err("设备 ID 不能为空".to_string());
        }
        let overview = self.get_overview(false);
        if !overview.gateway_online {
            return Err("网关未运行，无法执行在线吊销。".to_string());
        }
        let data_dir = self.active_data_dir();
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

    pub fn check_mgy_update(&self) -> Result<UpdateCheckView, String> {
        let Some(bin) = self.resolve_mgy_binary() else {
            return Err("未找到 mgy.exe，无法检查更新。".to_string());
        };
        let (cur_ver, install_source, _) = self.probe_binary_meta(&bin);
        let data_dir = self.active_data_dir();
        let out = run_hidden_command(&bin, &["update", "--check"], Some(&data_dir))
            .unwrap_or_else(|| "未能获取更新信息，请检查网络连接。".to_string());

        let update_available = out.contains("发现新版本") || out.to_ascii_lowercase().contains("new version");
        Ok(UpdateCheckView {
            current_version: cur_ver,
            latest_version: String::new(),
            update_available,
            install_source,
            release_url: "https://github.com/GHSaiMo/antigravity-mobile/releases/latest".to_string(),
            message: out.trim().to_string(),
        })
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
            overview.workbench_url = format!("{}/", u.trim_end_matches('/'));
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
    if let Some(svc) = d.get("service") {
        overview.service_installed = svc.get("installed").and_then(Value::as_bool).unwrap_or(false);
        overview.service_running = svc.get("running").and_then(Value::as_bool).unwrap_or(false);
    }
    if let Some(arr) = d.get("endpoints").and_then(Value::as_array) {
        overview.endpoints = arr
            .iter()
            .filter_map(|item| {
                Some(EndpointInfo {
                    endpoint_type: item.get("type")?.as_str()?.to_string(),
                    url: item.get("url")?.as_str()?.to_string(),
                })
            })
            .collect();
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

    // 1. 优先检查应用同目录便携 mgy
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let local = dir.join(bin_name);
            if local.is_file() {
                return Some(local);
            }
        }
    }

    // 2. 检查 PATH 环境变量
    if let Ok(path_var) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join(bin_name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }

    // 3. 常见安装路径兜底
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
        fallbacks.push(PathBuf::from(r"E:\Tools\Multigravity\mgy.exe"));
    }
    fallbacks.into_iter().find(|p| p.is_file())
}

fn app_prefs_path() -> PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let portable = dir.join("multigravity-desktop.json");
            // 开发期 target/debug 不放便携文件，正式发布目录存在可写权限时优先便携存储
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
