use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static TMP_SEQ: AtomicU64 = AtomicU64::new(1);

const PROFILE_PORT_RANGE_START: u16 = 58901;
const PROFILE_PORT_RANGE_SPAN: u32 = 98;
const DEFAULT_TLS_PORT: u16 = 58943;

/// 常用网关 .env 白名单配置视图（保留原文件注释与未知键）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EnvSettings {
    pub env_path: String,
    pub port: u16,
    pub default_port: u16,
    pub port_is_explicit: bool,
    pub host: String,
    pub enable_ipv6: bool,
    pub trust_lan: bool,
    pub log_level: String,
    pub quota_alert_enabled: bool,
    pub apns_enabled: bool,
    pub live_activity_push_enabled: bool,
}

/// 按需局部更新补丁：仅修改显式传入的字段，未传入的配置键保持原文件不变（跳过 None 序列化，避免前端误读 null）
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct EnvSettingsPatch {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enable_ipv6: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trust_lan: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub log_level: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub quota_alert_enabled: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub apns_enabled: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub live_activity_push_enabled: Option<bool>,
}

impl EnvSettingsPatch {
    pub fn is_empty(&self) -> bool {
        self.port.is_none()
            && self.host.is_none()
            && self.enable_ipv6.is_none()
            && self.trust_lan.is_none()
            && self.log_level.is_none()
            && self.quota_alert_enabled.is_none()
            && self.apns_enabled.is_none()
            && self.live_activity_push_enabled.is_none()
    }

    pub fn merge_from(&mut self, newer: &EnvSettingsPatch) {
        if newer.port.is_some() {
            self.port = newer.port;
        }
        if newer.host.is_some() {
            self.host = newer.host.clone();
        }
        if newer.enable_ipv6.is_some() {
            self.enable_ipv6 = newer.enable_ipv6;
        }
        if newer.trust_lan.is_some() {
            self.trust_lan = newer.trust_lan;
        }
        if newer.log_level.is_some() {
            self.log_level = newer.log_level.clone();
        }
        if newer.quota_alert_enabled.is_some() {
            self.quota_alert_enabled = newer.quota_alert_enabled;
        }
        if newer.apns_enabled.is_some() {
            self.apns_enabled = newer.apns_enabled;
        }
        if newer.live_activity_push_enabled.is_some() {
            self.live_activity_push_enabled = newer.live_activity_push_enabled;
        }
    }

    /// 按字段精确确认已落盘的变更：仅清除值与已持久化补丁一致的暂存字段，绝不误清其他尚未落盘的字段
    pub fn clear_persisted(&mut self, saved: &EnvSettingsPatch) {
        if saved.port.is_some() && self.port == saved.port {
            self.port = None;
        }
        if saved.host.is_some() && self.host == saved.host {
            self.host = None;
        }
        if saved.enable_ipv6.is_some() && self.enable_ipv6 == saved.enable_ipv6 {
            self.enable_ipv6 = None;
        }
        if saved.trust_lan.is_some() && self.trust_lan == saved.trust_lan {
            self.trust_lan = None;
        }
        if saved.log_level.is_some() && self.log_level == saved.log_level {
            self.log_level = None;
        }
        if saved.quota_alert_enabled.is_some()
            && self.quota_alert_enabled == saved.quota_alert_enabled
        {
            self.quota_alert_enabled = None;
        }
        if saved.apns_enabled.is_some() && self.apns_enabled == saved.apns_enabled {
            self.apns_enabled = None;
        }
        if saved.live_activity_push_enabled.is_some()
            && self.live_activity_push_enabled == saved.live_activity_push_enabled
        {
            self.live_activity_push_enabled = None;
        }
    }
}

/// 与上游 mgy 一致的实际生效启动配置（按进程环境变量 -> MULTIGRAVITY_ENV -> 可选 CWD .env -> data_dir/.env 优先级解析）
#[derive(Debug, Clone)]
pub struct EffectiveLaunchConfig {
    pub port: u16,
    pub host: String,
    pub trust_lan: bool,
    pub log_level: Option<String>,
}

/// 校验隔离 profile 名称，严格对齐上游 `config.ValidateProfileName` 规则
pub fn validate_profile_name(raw: &str) -> Result<String, String> {
    let name = raw.trim();
    if name.is_empty() {
        return Err("MGY_PROFILE / MULTIGRAVITY_PROFILE 不能为空".to_string());
    }
    if name.len() > 32 {
        return Err(format!("profile 名称 {:?} 超过 32 个字符上限", name));
    }
    if name == "." || name == ".." || name.ends_with('.') {
        return Err(format!("profile 名称 {:?} 格式非法", name));
    }
    for (i, b) in name.bytes().enumerate() {
        let is_alnum = b.is_ascii_alphanumeric();
        let is_punct = i > 0 && matches!(b, b'-' | b'_' | b'.');
        if !is_alnum && !is_punct {
            return Err(format!(
                "profile 名称 {:?} 包含非法字符（仅允许字母、数字及非首字符的 '.', '_', '-'）",
                name
            ));
        }
    }
    let upper = name.to_ascii_uppercase();
    let stem = upper.split('.').next().unwrap_or(upper.as_str());
    if matches!(
        stem,
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    ) {
        return Err(format!(
            "profile 名称 {:?} 属于系统保留设备名，已被上游拒绝",
            name
        ));
    }
    Ok(name.to_string())
}

/// 按上游 `main.go:profileDefaultPort` 精确计算隔离 profile 的确定性 FNV-1a 默认端口（58901..58999，避开 58943）
pub fn profile_default_port(profile: &str) -> u16 {
    let mut hash: u32 = 2166136261;
    for &b in profile.trim().as_bytes() {
        hash ^= b as u32;
        hash = hash.wrapping_mul(16777619);
    }
    let mut port = PROFILE_PORT_RANGE_START + (hash % PROFILE_PORT_RANGE_SPAN) as u16;
    if port >= DEFAULT_TLS_PORT {
        port += 1;
    }
    port
}

fn read_persisted_profile_port(data_dir: &Path) -> Option<u16> {
    let raw = fs::read_to_string(data_dir.join("profile_port")).ok()?;
    let port = raw.trim().parse::<u16>().ok()?;
    if port == 0 || port == 58900 || port == DEFAULT_TLS_PORT {
        return None;
    }
    Some(port)
}

pub fn default_port_for_data_dir(data_dir: &Path, active_profile: Option<&str>) -> u16 {
    if let Some(profile) = active_profile {
        if let Some(persisted) = read_persisted_profile_port(data_dir) {
            return persisted;
        }
        return profile_default_port(profile);
    }
    58900
}

fn user_home_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    let raw = std::env::var("USERPROFILE").or_else(|_| std::env::var("HOME"));
    #[cfg(not(windows))]
    let raw = std::env::var("HOME");

    raw.ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
}

/// 按 Go `filepath.Clean` 语义做词法归一化：折叠 `.` 与可回退的 `..`，不穿透符号链接
pub fn lexical_clean_path(path: PathBuf) -> PathBuf {
    let mut out = PathBuf::new();
    let mut normal_depth: usize = 0;
    let mut has_root = false;

    for comp in path.components() {
        match comp {
            Component::Prefix(p) => {
                out.push(p.as_os_str());
            }
            Component::RootDir => {
                out.push(comp.as_os_str());
                has_root = true;
            }
            Component::CurDir => {}
            Component::ParentDir => {
                if normal_depth > 0 {
                    out.pop();
                    normal_depth -= 1;
                } else if !has_root {
                    out.push(comp.as_os_str());
                }
            }
            Component::Normal(s) => {
                out.push(s);
                normal_depth += 1;
            }
        }
    }
    if out.as_os_str().is_empty() {
        PathBuf::from(".")
    } else {
        out
    }
}

/// 将相对路径（含 Windows 盘符相对路径如 `E:tools\mgy.exe`）按词法固化为绝对路径，避免子进程或切换工作目录后解析分歧
pub fn absolutize_path(path: PathBuf) -> PathBuf {
    let abs = std::path::absolute(&path).unwrap_or_else(|_| {
        if path.is_absolute() {
            path
        } else if let Ok(cwd) = std::env::current_dir() {
            cwd.join(path)
        } else {
            path
        }
    });
    lexical_clean_path(abs)
}

/// 严格固化为绝对路径并校验结果确实为绝对路径（防止 Windows 盘符相对路径等漏网）
pub fn absolutize_path_strict(path: PathBuf) -> Result<PathBuf, String> {
    let abs = std::path::absolute(&path)
        .map(lexical_clean_path)
        .map_err(|e| format!("无法解析绝对路径 {}: {e}", path.display()))?;
    if !abs.is_absolute() {
        return Err(format!("路径未能归一化为绝对路径：{}", path.display()));
    }
    Ok(abs)
}

/// 返回不含 profile 的基础默认数据目录（`~/.multigravity`），用于历史版本偏好迁移
pub fn resolve_default_unprofiled_data_dir() -> PathBuf {
    match user_home_dir() {
        Some(home) => absolutize_path(home.join(".multigravity")),
        None => absolutize_path(PathBuf::from(".multigravity")),
    }
}

fn raw_profile_env() -> Option<String> {
    std::env::var("MGY_PROFILE")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            std::env::var("MULTIGRAVITY_PROFILE")
                .ok()
                .filter(|s| !s.trim().is_empty())
        })
}

/// 严格解析当前激活的隔离 profile；当环境变量值非法时返回明确错误（与上游 `cli_json.go` 保持一致）
pub fn resolve_active_profile_strict() -> Result<Option<String>, String> {
    match raw_profile_env() {
        Some(raw) => validate_profile_name(&raw).map(Some),
        None => Ok(None),
    }
}

fn effective_profile_from_map(map: &HashMap<String, String>) -> Result<Option<String>, String> {
    for key in ["MGY_PROFILE", "MULTIGRAVITY_PROFILE"] {
        let canon = canonical_env_key(key);
        if let Some(raw) = map.get(&canon) {
            if !raw.trim().is_empty() {
                return validate_profile_name(raw).map(Some);
            }
        }
    }
    Ok(None)
}

fn resolve_data_dir_with_env(
    custom_data_dir: Option<&str>,
    env_data_dir: Option<&str>,
    env_profile: Option<&str>,
    home_dir: Option<&Path>,
) -> Result<PathBuf, String> {
    // 严格对齐上游 `applyGlobalProfileOverride`：若设置了非法 profile 立即报错，不静默回退默认目录
    let validated_profile = match env_profile.map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => Some(validate_profile_name(raw)?),
        None => None,
    };

    if let Some(dir) = custom_data_dir.map(str::trim).filter(|s| !s.is_empty()) {
        return Ok(absolutize_path(PathBuf::from(dir)));
    }
    if let Some(dir) = env_data_dir.map(str::trim).filter(|s| !s.is_empty()) {
        return Ok(absolutize_path(PathBuf::from(dir)));
    }
    if let Some(profile) = validated_profile {
        let base = match home_dir {
            Some(home) => home.join(".multigravity"),
            None => PathBuf::from(".multigravity"),
        };
        return Ok(absolutize_path(base.join("profiles").join(profile)));
    }
    Ok(match home_dir {
        Some(home) => absolutize_path(home.join(".multigravity")),
        None => absolutize_path(PathBuf::from(".multigravity")),
    })
}

/// 严格解析数据目录：非法 `MGY_PROFILE` / `MULTIGRAVITY_PROFILE` 直接报错，防止误写默认目录配置
pub fn resolve_data_dir_strict(custom_data_dir: Option<&str>) -> Result<PathBuf, String> {
    let env_data_dir = std::env::var("MULTIGRAVITY_DATA_DIR").ok();
    let env_profile = raw_profile_env();
    let home = user_home_dir();
    resolve_data_dir_with_env(
        custom_data_dir,
        env_data_dir.as_deref(),
        env_profile.as_deref(),
        home.as_deref(),
    )
}

/// 宽松解析数据目录（仅用于只读兜底路径定位；遇到非法 profile 时回退默认目录）
pub fn resolve_data_dir(custom_data_dir: Option<&str>) -> PathBuf {
    resolve_data_dir_strict(custom_data_dir).unwrap_or_else(|_| resolve_default_unprofiled_data_dir())
}

pub fn resolve_env_path(data_dir: &Path) -> PathBuf {
    if let Ok(custom) = std::env::var("MULTIGRAVITY_ENV") {
        let trimmed = custom.trim();
        if !trimmed.is_empty() {
            return absolutize_path(PathBuf::from(trimmed));
        }
    }
    absolutize_path(data_dir.join(".env"))
}

/// 若进程继承了显式 MULTIGRAVITY_ENV，返回固化后的绝对路径，确保子进程读取同一文件
pub fn resolve_explicit_env_override() -> Option<PathBuf> {
    std::env::var("MULTIGRAVITY_ENV")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(|s| absolutize_path(PathBuf::from(s)))
}

/// Windows 环境变量键名大小写不敏感，与上游 `os.Getenv` 保持一致；Unix 保持大小写敏感
fn canonical_env_key(raw: &str) -> String {
    #[cfg(windows)]
    {
        raw.trim().to_ascii_uppercase()
    }
    #[cfg(not(windows))]
    {
        raw.trim().to_string()
    }
}

/// 按上游 `config.parseEnvFile` 语义解析：重复键保留首个非空值
fn parse_env_into_map(content: &str, map: &mut HashMap<String, String>) {
    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            let key = canonical_env_key(k);
            let mut val = v.trim();
            if (val.starts_with('"') && val.ends_with('"') && val.len() >= 2)
                || (val.starts_with('\'') && val.ends_with('\'') && val.len() >= 2)
            {
                val = &val[1..val.len() - 1];
            }
            if !key.is_empty() && map.get(&key).map(|cur| cur.is_empty()).unwrap_or(true) {
                map.insert(key, val.to_string());
            }
        }
    }
}

fn parse_env_map(content: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    parse_env_into_map(content, &mut map);
    map
}

fn env_bool_any_default(map: &HashMap<String, String>, keys: &[&str], default_val: bool) -> bool {
    for key in keys {
        let canon = canonical_env_key(key);
        if let Some(raw) = map.get(&canon) {
            let v = raw.trim().to_ascii_lowercase();
            if v.is_empty() {
                continue;
            }
            return matches!(v.as_str(), "1" | "true" | "yes" | "on");
        }
    }
    default_val
}

fn env_bool_default(map: &HashMap<String, String>, key: &str, default_val: bool) -> bool {
    env_bool_any_default(map, &[key], default_val)
}

fn trust_lan_from_map(map: &HashMap<String, String>) -> bool {
    for key in ["MULTIGRAVITY_TRUST_LAN", "TRUST_LAN", "ALLOW_LAN"] {
        let canon = canonical_env_key(key);
        if let Some(raw) = map.get(&canon) {
            let v = raw.trim().to_ascii_lowercase();
            if !v.is_empty() {
                return matches!(v.as_str(), "1" | "true" | "yes");
            }
        }
    }
    false
}

fn read_regular_non_symlink_text(path: &Path) -> Option<String> {
    let meta = fs::symlink_metadata(path).ok()?;
    if meta.is_dir() || meta.file_type().is_symlink() {
        return None;
    }
    fs::read_to_string(path).ok()
}

/// 按上游 `config.LoadDotEnv` + `defaultHost` + `defaultPort` + `GetTrustLAN` 规则计算实际生效启动参数
pub fn load_effective_launch_config(data_dir: &Path) -> EffectiveLaunchConfig {
    const KEYS: &[&str] = &[
        "MULTIGRAVITY_PORT",
        "MULTIGRAVITY_HOST",
        "MULTIGRAVITY_TRUST_LAN",
        "TRUST_LAN",
        "ALLOW_LAN",
        "MGY_PROFILE",
        "MULTIGRAVITY_PROFILE",
        "MULTIGRAVITY_LOG_LEVEL",
    ];
    let mut effective: HashMap<String, String> = HashMap::new();
    for key in KEYS {
        if let Ok(val) = std::env::var(key) {
            if !val.is_empty() {
                effective.insert(canonical_env_key(key), val);
            }
        }
    }

    let mut search_paths: Vec<PathBuf> = Vec::new();
    if let Some(explicit) = resolve_explicit_env_override() {
        search_paths.push(explicit);
    }
    if let Ok(opt_in) = std::env::var("MULTIGRAVITY_LOAD_CWD_ENV") {
        let lower = opt_in.trim().to_ascii_lowercase();
        if lower == "1" || lower == "true" {
            search_paths.push(absolutize_path(PathBuf::from(".env")));
        }
    }
    search_paths.push(absolutize_path(data_dir.join(".env")));

    for path in search_paths {
        if let Some(content) = read_regular_non_symlink_text(&path) {
            parse_env_into_map(&content, &mut effective);
        }
    }

    let active_profile = effective_profile_from_map(&effective).ok().flatten();
    let fallback_port = default_port_for_data_dir(data_dir, active_profile.as_deref());

    let port = effective
        .get(&canonical_env_key("MULTIGRAVITY_PORT"))
        .and_then(|v| v.trim().parse::<u16>().ok())
        .filter(|&p| p > 0)
        .unwrap_or(fallback_port);
    let host = effective
        .get(&canonical_env_key("MULTIGRAVITY_HOST"))
        .map(|s| s.trim().to_string())
        .unwrap_or_default();
    let trust_lan = trust_lan_from_map(&effective);
    let log_level = effective
        .get(&canonical_env_key("MULTIGRAVITY_LOG_LEVEL"))
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    EffectiveLaunchConfig {
        port,
        host,
        trust_lan,
        log_level,
    }
}

fn read_existing_env_text(env_path: &Path) -> Result<String, String> {
    // 严格拒绝符号链接与目录（对齐上游 `config.go` 跳过 symlink 语义，同时防止原子重命名覆盖符号链接本身）
    match fs::symlink_metadata(env_path) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err(format!(
                    "配置文件 {} 是符号链接；官方 mgy 会跳过符号链接 .env，为防止替换链接已禁止编辑，请改用普通文件。",
                    env_path.display()
                ));
            }
            if meta.is_dir() {
                return Err(format!("配置路径 {} 是目录而非普通文件。", env_path.display()));
            }
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(String::new()),
        Err(err) => {
            return Err(format!(
                "读取配置文件 {} 失败：{err}",
                env_path.display()
            ));
        }
    }

    match fs::read_to_string(env_path) {
        Ok(text) => Ok(text),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(err) if err.kind() == std::io::ErrorKind::InvalidData => Err(format!(
            "配置文件 {} 不是有效的 UTF-8 编码，请先转换为 UTF-8 后再在界面修改，避免原配置丢失。",
            env_path.display()
        )),
        Err(err) => Err(format!(
            "读取配置文件 {} 失败：{err}",
            env_path.display()
        )),
    }
}

fn resolve_effective_profile_with_content(
    shell_profile: Option<String>,
    content: &str,
) -> Result<Option<String>, String> {
    if shell_profile.is_some() {
        return Ok(shell_profile);
    }
    let map = parse_env_map(content);
    effective_profile_from_map(&map)
}

fn parse_env_settings_from_text(
    env_path: &Path,
    content: &str,
    default_port: u16,
) -> EnvSettings {
    let map = parse_env_map(content);

    let explicit_port = map
        .get(&canonical_env_key("MULTIGRAVITY_PORT"))
        .and_then(|v| v.trim().parse::<u16>().ok())
        .filter(|&p| p > 0);
    let port_is_explicit = explicit_port.is_some();
    let port = explicit_port.unwrap_or(default_port);

    let host = map
        .get(&canonical_env_key("MULTIGRAVITY_HOST"))
        .cloned()
        .unwrap_or_default();
    // 对齐上游 config.go:981 / 526 / 534 别名与开关联动语义
    let enable_ipv6 =
        env_bool_any_default(&map, &["MULTIGRAVITY_ENABLE_IPV6", "MGY_ENABLE_IPV6"], false);
    let trust_lan = trust_lan_from_map(&map);
    let log_level = map
        .get(&canonical_env_key("MULTIGRAVITY_LOG_LEVEL"))
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| matches!(s.as_str(), "debug" | "info" | "warn" | "error"))
        .unwrap_or_else(|| "info".to_string());

    let quota_alert_enabled = env_bool_default(&map, "QUOTA_ALERT_ENABLED", true);
    let apns_enabled = env_bool_any_default(&map, &["APNS_ENABLED", "APNS_ENABLE"], true);
    let live_activity_push_enabled =
        apns_enabled && env_bool_default(&map, "LIVE_ACTIVITY_PUSH_ENABLED", true);

    EnvSettings {
        env_path: env_path.to_string_lossy().to_string(),
        port,
        default_port,
        port_is_explicit,
        host,
        enable_ipv6,
        trust_lan,
        log_level,
        quota_alert_enabled,
        apns_enabled,
        live_activity_push_enabled,
    }
}

pub fn load_env_settings_at_with_default_port(
    env_path: &Path,
    default_port: u16,
) -> Result<EnvSettings, String> {
    let content = read_existing_env_text(env_path)?;
    Ok(parse_env_settings_from_text(env_path, &content, default_port))
}

/// 严格读取 .env（用于设置页，仅文件不存在视为新配置；非法 shell/.env profile、符号链接、编码或权限异常必须阻断并提示）
pub fn load_env_settings_strict(data_dir: &Path) -> Result<EnvSettings, String> {
    let shell_profile = resolve_active_profile_strict()?;
    let env_path = resolve_env_path(data_dir);
    let content = read_existing_env_text(&env_path)?;
    let active_profile = resolve_effective_profile_with_content(shell_profile, &content)?;
    let default_port = default_port_for_data_dir(data_dir, active_profile.as_deref());
    Ok(parse_env_settings_from_text(&env_path, &content, default_port))
}

fn validate_env_value(key: &str, value: &str) -> Result<(), String> {
    if value.contains('\r') || value.contains('\n') || value.contains('\0') {
        return Err(format!("配置项 {key} 包含非法换行或空字符"));
    }
    Ok(())
}

/// 同目录独占 0600 临时文件 + fsync + 原子替换（拒绝覆盖符号链接，失败时自动清理临时文件）
pub fn atomic_write_file(target_path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(parent) = target_path.parent() {
        fs::create_dir_all(parent).map_err(|e| crate::ui_error::file_error("创建配置目录失败", &e))?;
    }

    let existing_perms = match fs::symlink_metadata(target_path) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err(format!(
                    "拒绝覆盖符号链接文件，请先检查目标路径：{}",
                    target_path.display()
                ));
            }
            Some(meta.permissions())
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(crate::ui_error::file_error("读取目标文件状态失败", &e)),
    };

    let parent_dir = target_path.parent().unwrap_or_else(|| Path::new("."));
    let file_stem = target_path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("config");
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_path = parent_dir.join(format!(".{file_stem}.{}.{seq}.tmp", std::process::id()));

    // Unix 下临时文件自创建即限定为 0600，防止写入至重命名窗口内向同机其他用户暴露私密配置
    let mut open_opts = fs::OpenOptions::new();
    open_opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        open_opts.mode(0o600);
    }

    let mut tmp_file = open_opts
        .open(&tmp_path)
        .map_err(|e| crate::ui_error::file_error("创建临时配置文件失败", &e))?;

    if let Err(e) = tmp_file.write_all(bytes).and_then(|_| tmp_file.sync_all()) {
        drop(tmp_file);
        let _ = fs::remove_file(&tmp_path);
        return Err(crate::ui_error::file_error("写入临时配置文件失败", &e));
    }
    drop(tmp_file);

    if let Some(perms) = existing_perms {
        if let Err(e) = fs::set_permissions(&tmp_path, perms) {
            let _ = fs::remove_file(&tmp_path);
            return Err(crate::ui_error::file_error("恢复配置文件权限失败", &e));
        }
    }

    // 直接覆盖式原子重命名（Rust 标准库在 Windows 与 Unix 上均支持目标文件替换，避免先删原文件造成丢失窗口）
    fs::rename(&tmp_path, target_path).map_err(|e| {
        let _ = fs::remove_file(&tmp_path);
        crate::ui_error::file_error("替换配置文件失败", &e)
    })
}

/// 仅修改指定路径下补丁中显式出现的白名单配置键，完整保留原有注释、空行、未改动键与其他自定义配置，并独占 0600 临时文件原子替换。
pub fn save_env_settings_at_with_default_port(
    env_path: &Path,
    patch: &EnvSettingsPatch,
    default_port: u16,
) -> Result<EnvSettings, String> {
    let mut updates: Vec<(&str, String)> = Vec::new();
    if let Some(port) = patch.port {
        if port == 0 {
            return Err("[desktop:invalid_port] 监听端口必须在 1 到 65535 之间".to_string());
        }
        updates.push(("MULTIGRAVITY_PORT", port.to_string()));
    }
    if let Some(ref host) = patch.host {
        let clean_host = host.trim();
        validate_env_value("MULTIGRAVITY_HOST", clean_host)?;
        updates.push(("MULTIGRAVITY_HOST", clean_host.to_string()));
    }
    if let Some(enable_ipv6) = patch.enable_ipv6 {
        updates.push((
            "MULTIGRAVITY_ENABLE_IPV6",
            if enable_ipv6 { "1" } else { "0" }.to_string(),
        ));
    }
    if let Some(trust_lan) = patch.trust_lan {
        updates.push((
            "MULTIGRAVITY_TRUST_LAN",
            if trust_lan { "1" } else { "0" }.to_string(),
        ));
    }
    if let Some(ref log_level) = patch.log_level {
        let clean_level = match log_level.trim().to_ascii_lowercase().as_str() {
            "debug" => "debug",
            "warn" => "warn",
            "error" => "error",
            _ => "info",
        };
        updates.push(("MULTIGRAVITY_LOG_LEVEL", clean_level.to_string()));
    }
    if let Some(quota_alert_enabled) = patch.quota_alert_enabled {
        updates.push((
            "QUOTA_ALERT_ENABLED",
            if quota_alert_enabled { "1" } else { "0" }.to_string(),
        ));
    }
    if let Some(apns_enabled) = patch.apns_enabled {
        updates.push((
            "APNS_ENABLED",
            if apns_enabled { "1" } else { "0" }.to_string(),
        ));
    }
    if let Some(live_activity_push_enabled) = patch.live_activity_push_enabled {
        updates.push((
            "LIVE_ACTIVITY_PUSH_ENABLED",
            if live_activity_push_enabled { "1" } else { "0" }.to_string(),
        ));
    }

    if updates.is_empty() {
        return load_env_settings_at_with_default_port(env_path, default_port);
    }

    let update_map: HashMap<String, (&str, &str)> = updates
        .iter()
        .map(|(k, v)| (canonical_env_key(k), (*k, v.as_str())))
        .collect();

    // 严格读取原文件：仅 NotFound 允许按新文件创建；符号链接、非 UTF-8 或权限错误必须立即中止，绝不覆盖清空原配置
    let existing = read_existing_env_text(env_path)?;

    let mut handled: HashMap<String, bool> = HashMap::new();
    let mut out_lines: Vec<String> = Vec::new();

    for line in existing.lines() {
        let trimmed = line.trim();
        if !trimmed.starts_with('#') {
            if let Some((raw_k, _)) = trimmed.split_once('=') {
                let canon_k = canonical_env_key(raw_k);
                if let Some(&(canonical_name, new_val)) = update_map.get(&canon_k) {
                    if !handled.contains_key(&canon_k) {
                        out_lines.push(format!("{canonical_name}={new_val}"));
                        handled.insert(canon_k, true);
                    }
                    continue;
                }
            }
        }
        out_lines.push(line.to_string());
    }

    for (k, v) in &updates {
        let canon_k = canonical_env_key(k);
        if !handled.contains_key(&canon_k) {
            out_lines.push(format!("{k}={v}"));
        }
    }

    let mut body = out_lines.join("\n");
    if !body.ends_with('\n') {
        body.push('\n');
    }

    atomic_write_file(env_path, body.as_bytes())?;

    load_env_settings_at_with_default_port(env_path, default_port)
}

/// 生产入口：校验 shell 与 .env 内声明的 profile 及目标路径后原子写回 .env
pub fn save_env_settings(data_dir: &Path, patch: &EnvSettingsPatch) -> Result<EnvSettings, String> {
    let shell_profile = resolve_active_profile_strict()?;
    let env_path = resolve_env_path(data_dir);
    let existing = read_existing_env_text(&env_path)?;
    let active_profile = resolve_effective_profile_with_content(shell_profile, &existing)?;
    let default_port = default_port_for_data_dir(data_dir, active_profile.as_deref());
    save_env_settings_at_with_default_port(&env_path, patch, default_port)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_preserves_comments_and_unknown_keys() {
        let dir = std::env::temp_dir().join(format!(
            "mgy-desktop-env-test-{}-{}",
            std::process::id(),
            TMP_SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::create_dir_all(&dir);
        let env_file = dir.join(".env");

        let original = "\
# 用户自定义注释
CUSTOM_WEBHOOK=https://example.com/hook
MULTIGRAVITY_PORT=58900
MULTIGRAVITY_LOG_LEVEL=info
";
        fs::write(&env_file, original).unwrap();

        let patch = EnvSettingsPatch {
            port: Some(59001),
            host: Some("127.0.0.1".to_string()),
            enable_ipv6: Some(true),
            trust_lan: Some(false),
            log_level: Some("debug".to_string()),
            quota_alert_enabled: Some(false),
            apns_enabled: Some(true),
            live_activity_push_enabled: Some(false),
        };

        let saved = save_env_settings_at_with_default_port(&env_file, &patch, 58900).unwrap();
        assert_eq!(saved.port, 59001);
        assert!(saved.port_is_explicit);
        assert_eq!(saved.host, "127.0.0.1");
        assert!(saved.enable_ipv6);
        assert_eq!(saved.log_level, "debug");
        assert!(!saved.quota_alert_enabled);
        assert!(!saved.live_activity_push_enabled);

        let content = fs::read_to_string(&env_file).unwrap();
        assert!(content.contains("# 用户自定义注释"));
        assert!(content.contains("CUSTOM_WEBHOOK=https://example.com/hook"));
        assert!(content.contains("MULTIGRAVITY_PORT=59001"));
        assert!(content.contains("MULTIGRAVITY_LOG_LEVEL=debug"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn partial_patch_respects_first_nonempty_and_leaves_unedited_keys_untouched() {
        let dir = std::env::temp_dir().join(format!(
            "mgy-desktop-env-partial-{}-{}",
            std::process::id(),
            TMP_SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::create_dir_all(&dir);
        let env_file = dir.join(".env");

        let original = "\
MULTIGRAVITY_PORT=
MULTIGRAVITY_PORT=58901
MULTIGRAVITY_PORT=59999
TRUST_LAN=1
MGY_ENABLE_IPV6=1
APNS_ENABLE=0
LIVE_ACTIVITY_PUSH_ENABLED=1
MULTIGRAVITY_LOG_LEVEL=info
";
        fs::write(&env_file, original).unwrap();

        let loaded = load_env_settings_at_with_default_port(&env_file, 58900).unwrap();
        assert_eq!(loaded.port, 58901);
        assert!(loaded.port_is_explicit);
        assert!(loaded.trust_lan);
        assert!(loaded.enable_ipv6);
        assert!(!loaded.apns_enabled);
        // 上游将 Live Activity 联动受限于 APNs 开关
        assert!(!loaded.live_activity_push_enabled);

        let saved = save_env_settings_at_with_default_port(
            &env_file,
            &EnvSettingsPatch {
                log_level: Some("warn".to_string()),
                ..Default::default()
            },
            58900,
        )
        .unwrap();
        assert_eq!(saved.port, 58901);
        assert_eq!(saved.log_level, "warn");
        assert!(saved.trust_lan);

        let content = fs::read_to_string(&env_file).unwrap();
        assert!(content.contains("MULTIGRAVITY_PORT=58901"));
        assert!(content.contains("MULTIGRAVITY_PORT=59999"));
        assert!(content.contains("TRUST_LAN=1"));
        assert!(content.contains("MULTIGRAVITY_LOG_LEVEL=warn"));
        assert!(!content.contains("MULTIGRAVITY_HOST="));

        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(windows)]
    #[test]
    fn windows_env_matching_is_case_insensitive() {
        let dir = std::env::temp_dir().join(format!(
            "mgy-desktop-env-win-case-{}-{}",
            std::process::id(),
            TMP_SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::create_dir_all(&dir);
        let env_file = dir.join(".env");

        fs::write(&env_file, "multigravity_port=59001\n").unwrap();
        let loaded = load_env_settings_at_with_default_port(&env_file, 58900).unwrap();
        assert_eq!(loaded.port, 59001);

        let saved = save_env_settings_at_with_default_port(
            &env_file,
            &EnvSettingsPatch {
                port: Some(59002),
                ..Default::default()
            },
            58900,
        )
        .unwrap();
        assert_eq!(saved.port, 59002);
        let content = fs::read_to_string(&env_file).unwrap();
        assert!(!content.contains("59001"));
        assert!(content.contains("MULTIGRAVITY_PORT=59002"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn refuses_to_overwrite_non_utf8_env_file() {
        let dir = std::env::temp_dir().join(format!(
            "mgy-desktop-env-gbk-{}-{}",
            std::process::id(),
            TMP_SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::create_dir_all(&dir);
        let env_file = dir.join(".env");

        let gbk_bytes: &[u8] = &[
            b'#', b' ', 0xD6, 0xD0, 0xCE, 0xC4, b'\n', b'S', b'E', b'C', b'R', b'E', b'T', b'=',
            b'k', b'e', b'e', b'p', b'\n',
        ];
        fs::write(&env_file, gbk_bytes).unwrap();

        assert!(load_env_settings_at_with_default_port(&env_file, 58900).is_err());
        let patch = EnvSettingsPatch {
            port: Some(58900),
            ..Default::default()
        };
        assert!(save_env_settings_at_with_default_port(&env_file, &patch, 58900).is_err());
        assert_eq!(fs::read(&env_file).unwrap(), gbk_bytes);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn resolves_profile_data_dir_validates_names_and_computes_profile_port() {
        assert_eq!(
            validate_profile_name("work-01.dev").ok(),
            Some("work-01.dev".to_string())
        );
        assert!(validate_profile_name("..").is_err());
        assert!(validate_profile_name("CON.txt").is_err());
        assert!(validate_profile_name("bad.").is_err());
        assert!(validate_profile_name("-leading").is_err());

        // 对齐上游 main.go:profileDefaultPort("dev") == 58915
        assert_eq!(profile_default_port("dev"), 58915);

        // .env 内声明 profile 时须参与校验与默认端口计算
        let prof = resolve_effective_profile_with_content(None, "MGY_PROFILE=work\n").unwrap();
        assert_eq!(prof.as_deref(), Some("work"));
        assert!(resolve_effective_profile_with_content(None, "MGY_PROFILE=CON\n").is_err());

        let home = std::env::temp_dir().join("mgy-home-sim");
        let resolved = resolve_data_dir_with_env(None, None, Some("work"), Some(&home)).unwrap();
        assert_eq!(resolved, home.join(".multigravity").join("profiles").join("work"));

        assert!(resolve_data_dir_with_env(None, None, Some("CON"), Some(&home)).is_err());

        let explicit =
            resolve_data_dir_with_env(None, Some("rel-dir"), Some("work"), Some(&home)).unwrap();
        assert!(explicit.is_absolute());
        assert!(explicit.ends_with("rel-dir"));
    }

    #[test]
    fn env_patch_clears_only_persisted_fields() {
        let mut staged = EnvSettingsPatch {
            port: Some(59001),
            trust_lan: Some(true),
            ..Default::default()
        };
        let persisted = EnvSettingsPatch {
            trust_lan: Some(true),
            ..Default::default()
        };
        staged.clear_persisted(&persisted);
        assert_eq!(staged.port, Some(59001));
        assert_eq!(staged.trust_lan, None);

        // 未设置字段在 JSON 序列化时必须省略，不得输出 null 覆盖前端其他字段
        let json = serde_json::to_value(&staged).unwrap();
        let obj = json.as_object().unwrap();
        assert_eq!(obj.len(), 1);
        assert_eq!(obj.get("port").and_then(|v| v.as_u64()), Some(59001));
        assert!(!obj.contains_key("host"));
        assert!(!obj.contains_key("trust_lan"));
    }

    #[test]
    fn lexical_clean_and_strict_absolutize_normalize_parent_and_drive_relative_paths() {
        let cleaned = lexical_clean_path(PathBuf::from("/tmp/a/link/../gateway/./"));
        assert_eq!(cleaned, PathBuf::from("/tmp/a/gateway"));

        #[cfg(windows)]
        {
            let cwd = std::env::current_dir().unwrap();
            let drive = cwd
                .components()
                .next()
                .map(|c| c.as_os_str().to_string_lossy().to_string())
                .unwrap_or_else(|| "C:".to_string());
            let drive_rel = PathBuf::from(format!("{drive}tools\\mgy.exe"));
            let abs = absolutize_path_strict(drive_rel).expect("drive-relative should absolutize");
            assert!(abs.is_absolute(), "expected absolute path, got {abs:?}");
            assert!(abs.ends_with(Path::new("tools").join("mgy.exe")));
        }
    }

    #[test]
    fn load_effective_launch_config_reads_log_level_from_dotenv() {
        let dir = std::env::temp_dir().join(format!(
            "mgy-launch-cfg-test-{}-{}",
            std::process::id(),
            TMP_SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join(".env"),
            "MULTIGRAVITY_PORT=58912\nMULTIGRAVITY_LOG_LEVEL=error\n",
        )
        .unwrap();

        let cfg = load_effective_launch_config(&dir);
        assert_eq!(cfg.port, 58912);
        if std::env::var("MULTIGRAVITY_LOG_LEVEL")
            .ok()
            .filter(|v| !v.is_empty())
            .is_none()
        {
            assert_eq!(cfg.log_level.as_deref(), Some("error"));
        }

        let _ = fs::remove_dir_all(&dir);
    }
}
