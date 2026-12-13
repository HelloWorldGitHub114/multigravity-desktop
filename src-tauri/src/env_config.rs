use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static TMP_SEQ: AtomicU64 = AtomicU64::new(1);

/// 常用网关 .env 白名单配置视图（保留原文件注释与未知键）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EnvSettings {
    pub env_path: String,
    pub port: u16,
    pub host: String,
    pub enable_ipv6: bool,
    pub trust_lan: bool,
    pub log_level: String,
    pub quota_alert_enabled: bool,
    pub apns_enabled: bool,
    pub live_activity_push_enabled: bool,
}

/// 按需局部更新补丁：仅修改显式传入的字段，未传入的配置键保持原文件不变
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct EnvSettingsPatch {
    pub port: Option<u16>,
    pub host: Option<String>,
    pub enable_ipv6: Option<bool>,
    pub trust_lan: Option<bool>,
    pub log_level: Option<String>,
    pub quota_alert_enabled: Option<bool>,
    pub apns_enabled: Option<bool>,
    pub live_activity_push_enabled: Option<bool>,
}

/// 与上游 mgy 一致的实际生效启动配置（按进程环境变量 -> MULTIGRAVITY_ENV -> 可选 CWD .env -> data_dir/.env 优先级解析）
#[derive(Debug, Clone)]
pub struct EffectiveLaunchConfig {
    pub port: u16,
    pub host: String,
    pub trust_lan: bool,
}

/// 校验隔离 profile 名称，严格对齐上游 `config.ValidateProfileName` 规则
pub fn validate_profile_name(raw: &str) -> Option<String> {
    let name = raw.trim();
    if name.is_empty() || name.len() > 32 || name == "." || name == ".." || name.ends_with('.') {
        return None;
    }
    for (i, b) in name.bytes().enumerate() {
        let is_alnum = b.is_ascii_alphanumeric();
        let is_punct = i > 0 && matches!(b, b'-' | b'_' | b'.');
        if !is_alnum && !is_punct {
            return None;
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
        return None;
    }
    Some(name.to_string())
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

/// 将相对路径基于当前桌面进程工作目录固化为绝对路径，避免子进程切换工作目录导致解析分歧
pub fn absolutize_path(path: PathBuf) -> PathBuf {
    let joined = if path.is_absolute() {
        path
    } else if let Ok(cwd) = std::env::current_dir() {
        cwd.join(path)
    } else {
        path
    };
    let mut normalized = PathBuf::new();
    for comp in joined.components() {
        match comp {
            Component::CurDir => {}
            other => normalized.push(other.as_os_str()),
        }
    }
    if normalized.as_os_str().is_empty() {
        joined
    } else {
        normalized
    }
}

fn resolve_data_dir_with_env(
    custom_data_dir: Option<&str>,
    env_data_dir: Option<&str>,
    env_profile: Option<&str>,
    home_dir: Option<&Path>,
) -> PathBuf {
    if let Some(dir) = custom_data_dir.map(str::trim).filter(|s| !s.is_empty()) {
        return absolutize_path(PathBuf::from(dir));
    }
    if let Some(dir) = env_data_dir.map(str::trim).filter(|s| !s.is_empty()) {
        return absolutize_path(PathBuf::from(dir));
    }
    if let Some(profile) = env_profile.and_then(validate_profile_name) {
        let base = match home_dir {
            Some(home) => home.join(".multigravity"),
            None => PathBuf::from(".multigravity"),
        };
        return absolutize_path(base.join("profiles").join(profile));
    }
    match home_dir {
        Some(home) => absolutize_path(home.join(".multigravity")),
        None => absolutize_path(PathBuf::from(".multigravity")),
    }
}

pub fn resolve_data_dir(custom_data_dir: Option<&str>) -> PathBuf {
    let env_data_dir = std::env::var("MULTIGRAVITY_DATA_DIR").ok();
    let env_profile = std::env::var("MGY_PROFILE")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            std::env::var("MULTIGRAVITY_PROFILE")
                .ok()
                .filter(|s| !s.trim().is_empty())
        });
    let home = user_home_dir();
    resolve_data_dir_with_env(
        custom_data_dir,
        env_data_dir.as_deref(),
        env_profile.as_deref(),
        home.as_deref(),
    )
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

/// 若进程继承了显式 MULTIGRAVITY_ENV，返回固化后的绝对路径，确保子进程切换 cwd 后读取同一文件
pub fn resolve_explicit_env_override() -> Option<PathBuf> {
    std::env::var("MULTIGRAVITY_ENV")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(|s| absolutize_path(PathBuf::from(s)))
}

/// 按上游 `config.parseEnvFile` 语义解析：重复键保留首个非空值
fn parse_env_into_map(content: &str, map: &mut HashMap<String, String>) {
    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            let key = k.trim();
            let mut val = v.trim();
            if (val.starts_with('"') && val.ends_with('"') && val.len() >= 2)
                || (val.starts_with('\'') && val.ends_with('\'') && val.len() >= 2)
            {
                val = &val[1..val.len() - 1];
            }
            if !key.is_empty() && map.get(key).map(|cur| cur.is_empty()).unwrap_or(true) {
                map.insert(key.to_string(), val.to_string());
            }
        }
    }
}

fn parse_env_map(content: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    parse_env_into_map(content, &mut map);
    map
}

fn env_bool_default(map: &HashMap<String, String>, key: &str, default_val: bool) -> bool {
    match map.get(key).map(|s| s.trim().to_ascii_lowercase()) {
        Some(v) if matches!(v.as_str(), "1" | "true" | "yes" | "on") => true,
        Some(v) if matches!(v.as_str(), "0" | "false" | "no" | "off") => false,
        _ => default_val,
    }
}

fn trust_lan_from_map(map: &HashMap<String, String>) -> bool {
    for key in ["MULTIGRAVITY_TRUST_LAN", "TRUST_LAN", "ALLOW_LAN"] {
        if let Some(raw) = map.get(key) {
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
    ];
    let mut effective: HashMap<String, String> = HashMap::new();
    for key in KEYS {
        if let Ok(val) = std::env::var(key) {
            if !val.is_empty() {
                effective.insert((*key).to_string(), val);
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

    let port = effective
        .get("MULTIGRAVITY_PORT")
        .and_then(|v| v.trim().parse::<u16>().ok())
        .filter(|&p| p > 0)
        .unwrap_or(58900);
    let host = effective
        .get("MULTIGRAVITY_HOST")
        .map(|s| s.trim().to_string())
        .unwrap_or_default();
    let trust_lan = trust_lan_from_map(&effective);

    EffectiveLaunchConfig {
        port,
        host,
        trust_lan,
    }
}

fn read_existing_env_text(env_path: &Path) -> Result<String, String> {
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

fn parse_env_settings_from_text(env_path: &Path, content: &str) -> EnvSettings {
    let map = parse_env_map(content);

    let port = map
        .get("MULTIGRAVITY_PORT")
        .and_then(|v| v.trim().parse::<u16>().ok())
        .filter(|&p| p > 0)
        .unwrap_or(58900);

    let host = map.get("MULTIGRAVITY_HOST").cloned().unwrap_or_default();
    let enable_ipv6 = env_bool_default(&map, "MULTIGRAVITY_ENABLE_IPV6", false);
    let trust_lan = trust_lan_from_map(&map);
    let log_level = map
        .get("MULTIGRAVITY_LOG_LEVEL")
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| matches!(s.as_str(), "debug" | "info" | "warn" | "error"))
        .unwrap_or_else(|| "info".to_string());

    let quota_alert_enabled = env_bool_default(&map, "QUOTA_ALERT_ENABLED", true);
    let apns_enabled = env_bool_default(&map, "APNS_ENABLED", true);
    let live_activity_push_enabled = env_bool_default(&map, "LIVE_ACTIVITY_PUSH_ENABLED", true);

    EnvSettings {
        env_path: env_path.to_string_lossy().to_string(),
        port,
        host,
        enable_ipv6,
        trust_lan,
        log_level,
        quota_alert_enabled,
        apns_enabled,
        live_activity_push_enabled,
    }
}

pub fn load_env_settings_at(env_path: &Path) -> Result<EnvSettings, String> {
    let content = read_existing_env_text(env_path)?;
    Ok(parse_env_settings_from_text(env_path, &content))
}

/// 严格读取 .env（用于设置页，仅文件不存在视为新配置；编码/权限异常必须阻断并提示）
pub fn load_env_settings_strict(data_dir: &Path) -> Result<EnvSettings, String> {
    let env_path = resolve_env_path(data_dir);
    load_env_settings_at(&env_path)
}

fn validate_env_value(key: &str, value: &str) -> Result<(), String> {
    if value.contains('\r') || value.contains('\n') || value.contains('\0') {
        return Err(format!("配置项 {key} 包含非法换行或空字符"));
    }
    Ok(())
}

/// 仅修改指定路径下补丁中显式出现的白名单配置键，完整保留原有注释、空行、未改动键与其他自定义配置，并独占临时文件原子替换。
pub fn save_env_settings_at(
    env_path: &Path,
    patch: &EnvSettingsPatch,
) -> Result<EnvSettings, String> {
    let mut updates: Vec<(&str, String)> = Vec::new();
    if let Some(port) = patch.port {
        if port == 0 {
            return Err("监听端口必须在 1 到 65535 之间".to_string());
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
        return load_env_settings_at(env_path);
    }

    let update_map: HashMap<&str, &str> = updates
        .iter()
        .map(|(k, v)| (*k, v.as_str()))
        .collect();

    if let Some(parent) = env_path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建配置目录失败: {e}"))?;
    }

    // 严格读取原文件：仅 NotFound 允许按新文件创建；非 UTF-8 或权限错误必须立即中止，绝不覆盖清空原配置
    let existing = read_existing_env_text(env_path)?;
    let existing_perms = fs::metadata(env_path).ok().map(|m| m.permissions());

    let mut handled: HashMap<&str, bool> = HashMap::new();
    let mut out_lines: Vec<String> = Vec::new();

    for line in existing.lines() {
        let trimmed = line.trim();
        if !trimmed.starts_with('#') {
            if let Some((raw_k, _)) = trimmed.split_once('=') {
                let k = raw_k.trim();
                if let Some(&new_val) = update_map.get(k) {
                    if !handled.contains_key(k) {
                        out_lines.push(format!("{k}={new_val}"));
                        handled.insert(k, true);
                    }
                    continue;
                }
            }
        }
        out_lines.push(line.to_string());
    }

    for (k, v) in &updates {
        if !handled.contains_key(*k) {
            out_lines.push(format!("{k}={v}"));
        }
    }

    let mut body = out_lines.join("\n");
    if !body.ends_with('\n') {
        body.push('\n');
    }

    let parent_dir = env_path.parent().unwrap_or_else(|| Path::new("."));
    let file_stem = env_path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(".env");
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_path = parent_dir.join(format!(".{file_stem}.{}.{seq}.tmp", std::process::id()));

    let mut tmp_file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp_path)
        .map_err(|e| format!("创建临时配置文件失败: {e}"))?;

    if let Err(e) = tmp_file
        .write_all(body.as_bytes())
        .and_then(|_| tmp_file.sync_all())
    {
        drop(tmp_file);
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("写入临时配置文件失败: {e}"));
    }
    drop(tmp_file);

    if let Some(perms) = existing_perms {
        let _ = fs::set_permissions(&tmp_path, perms);
    }

    // 直接覆盖式原子重命名（Rust 标准库在 Windows 与 Unix 上均支持目标文件替换，避免先删原文件造成丢失窗口）
    fs::rename(&tmp_path, env_path).map_err(|e| {
        let _ = fs::remove_file(&tmp_path);
        format!("替换配置文件失败: {e}")
    })?;

    load_env_settings_at(env_path)
}

/// 生产入口：解析环境变量后原子写回 .env
pub fn save_env_settings(data_dir: &Path, patch: &EnvSettingsPatch) -> Result<EnvSettings, String> {
    let env_path = resolve_env_path(data_dir);
    save_env_settings_at(&env_path, patch)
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

        let saved = save_env_settings_at(&env_file, &patch).unwrap();
        assert_eq!(saved.port, 59001);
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

        // 与上游一致：重复键保留首个非空值，修改其他字段时不应改写未编辑键
        let original = "\
MULTIGRAVITY_PORT=
MULTIGRAVITY_PORT=58901
MULTIGRAVITY_PORT=59999
TRUST_LAN=1
MULTIGRAVITY_LOG_LEVEL=info
";
        fs::write(&env_file, original).unwrap();

        let loaded = load_env_settings_at(&env_file).unwrap();
        assert_eq!(loaded.port, 58901);
        assert!(loaded.trust_lan);

        let saved = save_env_settings_at(
            &env_file,
            &EnvSettingsPatch {
                log_level: Some("warn".to_string()),
                ..Default::default()
            },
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

        assert!(load_env_settings_at(&env_file).is_err());
        let patch = EnvSettingsPatch {
            port: Some(58900),
            ..Default::default()
        };
        assert!(save_env_settings_at(&env_file, &patch).is_err());
        assert_eq!(fs::read(&env_file).unwrap(), gbk_bytes);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn resolves_profile_data_dir_and_validates_names() {
        assert_eq!(validate_profile_name("work-01.dev"), Some("work-01.dev".to_string()));
        assert_eq!(validate_profile_name(".."), None);
        assert_eq!(validate_profile_name("CON.txt"), None);
        assert_eq!(validate_profile_name("bad."), None);
        assert_eq!(validate_profile_name("-leading"), None);

        let home = std::env::temp_dir().join("mgy-home-sim");
        let resolved = resolve_data_dir_with_env(None, None, Some("work"), Some(&home));
        assert_eq!(resolved, home.join(".multigravity").join("profiles").join("work"));

        let explicit = resolve_data_dir_with_env(None, Some("rel-dir"), Some("work"), Some(&home));
        assert!(explicit.is_absolute());
        assert!(explicit.ends_with("rel-dir"));
    }
}
