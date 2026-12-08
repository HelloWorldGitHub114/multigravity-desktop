use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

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

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EnvSettingsPatch {
    pub port: u16,
    pub host: String,
    pub enable_ipv6: bool,
    pub trust_lan: bool,
    pub log_level: String,
    pub quota_alert_enabled: bool,
    pub apns_enabled: bool,
    pub live_activity_push_enabled: bool,
}

pub fn resolve_data_dir(custom_data_dir: Option<&str>) -> PathBuf {
    if let Some(dir) = custom_data_dir {
        let trimmed = dir.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    if let Ok(env_dir) = std::env::var("MULTIGRAVITY_DATA_DIR") {
        let trimmed = env_dir.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    if let Ok(home) = std::env::var("USERPROFILE").or_else(|_| std::env::var("HOME")) {
        let trimmed = home.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed).join(".multigravity");
        }
    }
    PathBuf::from(".multigravity")
}

pub fn resolve_env_path(data_dir: &Path) -> PathBuf {
    if let Ok(custom) = std::env::var("MULTIGRAVITY_ENV") {
        let trimmed = custom.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    data_dir.join(".env")
}

fn parse_env_map(content: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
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
            if !key.is_empty() {
                map.insert(key.to_string(), val.to_string());
            }
        }
    }
    map
}

fn env_bool_default(map: &HashMap<String, String>, key: &str, default_val: bool) -> bool {
    match map.get(key).map(|s| s.trim().to_ascii_lowercase()) {
        Some(v) if matches!(v.as_str(), "1" | "true" | "yes" | "on") => true,
        Some(v) if matches!(v.as_str(), "0" | "false" | "no" | "off") => false,
        _ => default_val,
    }
}

pub fn load_env_settings(data_dir: &Path) -> EnvSettings {
    let env_path = resolve_env_path(data_dir);
    let content = fs::read_to_string(&env_path).unwrap_or_default();
    let map = parse_env_map(&content);

    let port = map
        .get("MULTIGRAVITY_PORT")
        .and_then(|v| v.trim().parse::<u16>().ok())
        .filter(|&p| p > 0)
        .unwrap_or(58900);

    let host = map.get("MULTIGRAVITY_HOST").cloned().unwrap_or_default();
    let enable_ipv6 = env_bool_default(&map, "MULTIGRAVITY_ENABLE_IPV6", false);
    let trust_lan = env_bool_default(&map, "MULTIGRAVITY_TRUST_LAN", false);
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

fn validate_env_value(key: &str, value: &str) -> Result<(), String> {
    if value.contains('\r') || value.contains('\n') || value.contains('\0') {
        return Err(format!("配置项 {key} 包含非法换行或空字符"));
    }
    Ok(())
}

/// 仅修改白名单配置键，完整保留用户原有注释、空行与其他自定义配置，并原子写回磁盘。
pub fn save_env_settings(data_dir: &Path, patch: &EnvSettingsPatch) -> Result<EnvSettings, String> {
    if patch.port == 0 {
        return Err("监听端口必须在 1 到 65535 之间".to_string());
    }
    let clean_host = patch.host.trim();
    validate_env_value("MULTIGRAVITY_HOST", clean_host)?;
    let clean_level = match patch.log_level.trim().to_ascii_lowercase().as_str() {
        "debug" => "debug",
        "warn" => "warn",
        "error" => "error",
        _ => "info",
    };

    let updates: Vec<(&str, String)> = vec![
        ("MULTIGRAVITY_PORT", patch.port.to_string()),
        ("MULTIGRAVITY_HOST", clean_host.to_string()),
        (
            "MULTIGRAVITY_ENABLE_IPV6",
            if patch.enable_ipv6 { "1" } else { "0" }.to_string(),
        ),
        (
            "MULTIGRAVITY_TRUST_LAN",
            if patch.trust_lan { "1" } else { "0" }.to_string(),
        ),
        ("MULTIGRAVITY_LOG_LEVEL", clean_level.to_string()),
        (
            "QUOTA_ALERT_ENABLED",
            if patch.quota_alert_enabled { "1" } else { "0" }.to_string(),
        ),
        (
            "APNS_ENABLED",
            if patch.apns_enabled { "1" } else { "0" }.to_string(),
        ),
        (
            "LIVE_ACTIVITY_PUSH_ENABLED",
            if patch.live_activity_push_enabled { "1" } else { "0" }.to_string(),
        ),
    ];

    let update_map: HashMap<&str, &str> = updates
        .iter()
        .map(|(k, v)| (*k, v.as_str()))
        .collect();

    let env_path = resolve_env_path(data_dir);
    if let Some(parent) = env_path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建配置目录失败: {e}"))?;
    }

    let existing = fs::read_to_string(&env_path).unwrap_or_default();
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

    let tmp_path = env_path.with_extension("env.tmp");
    fs::write(&tmp_path, body.as_bytes()).map_err(|e| format!("写入临时配置文件失败: {e}"))?;
    #[cfg(windows)]
    {
        if env_path.exists() {
            let _ = fs::remove_file(&env_path);
        }
    }
    fs::rename(&tmp_path, &env_path).map_err(|e| {
        let _ = fs::remove_file(&tmp_path);
        format!("替换配置文件失败: {e}")
    })?;

    Ok(load_env_settings(data_dir))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_preserves_comments_and_unknown_keys() {
        let dir = std::env::temp_dir().join(format!(
            "mgy-desktop-env-test-{}",
            std::process::id()
        ));
        let _ = fs::create_dir_all(&dir);
        let env_file = dir.join(".env");
        fs::write(
            &env_file,
            "# user comment\nCUSTOM_KEEP=hello\nMULTIGRAVITY_PORT=58900\n",
        )
        .unwrap();

        let saved = save_env_settings(
            &dir,
            &EnvSettingsPatch {
                port: 59001,
                host: "127.0.0.1".to_string(),
                enable_ipv6: true,
                trust_lan: false,
                log_level: "warn".to_string(),
                quota_alert_enabled: false,
                apns_enabled: false,
                live_activity_push_enabled: false,
            },
        )
        .unwrap();

        assert_eq!(saved.port, 59001);
        assert_eq!(saved.host, "127.0.0.1");
        assert!(saved.enable_ipv6);
        assert!(!saved.trust_lan);
        assert_eq!(saved.log_level, "warn");
        assert!(!saved.quota_alert_enabled);

        let raw = fs::read_to_string(&env_file).unwrap();
        assert!(raw.contains("# user comment"));
        assert!(raw.contains("CUSTOM_KEEP=hello"));
        assert!(raw.contains("MULTIGRAVITY_PORT=59001"));

        let _ = fs::remove_dir_all(&dir);
    }
}

