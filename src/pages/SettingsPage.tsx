import { useEffect, useState } from "react";
import { Check, Download, RefreshCw, Save } from "lucide-react";
import { desktopApi } from "../lib/api";
import type {
  AppPreferences,
  EnvSettings,
  GatewayOverview,
  UpdateCheckView,
} from "../lib/types";

interface Props {
  overview: GatewayOverview | null;
  onSaved: () => void;
  onRestart: () => void;
}

export function SettingsPage({ overview, onSaved, onRestart }: Props) {
  const [env, setEnv] = useState<EnvSettings | null>(null);
  const [prefs, setPrefs] = useState<AppPreferences | null>(null);
  const [autostart, setAutostart] = useState(false);
  const [saving, setSaving] = useState(false);
  const [savedNotice, setSavedNotice] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [checkingUpdate, setCheckingUpdate] = useState(false);
  const [updateInfo, setUpdateInfo] = useState<UpdateCheckView | null>(null);

  useEffect(() => {
    void Promise.all([
      desktopApi.getEnvSettings(),
      desktopApi.getAppPreferences(),
      desktopApi.getAutostartEnabled(),
    ]).then(([e, p, auto]) => {
      setEnv(e);
      setPrefs(p);
      setAutostart(auto);
    });
  }, []);

  const handleToggleAutostart = async (next: boolean) => {
    setError(null);
    try {
      const actual = await desktopApi.setAutostartEnabled(next);
      setAutostart(actual);
    } catch (e) {
      setError(String(e));
    }
  };

  const handleSavePrefs = async (next: AppPreferences) => {
    setError(null);
    try {
      const saved = await desktopApi.saveAppPreferences(next);
      setPrefs(saved);
      onSaved();
    } catch (e) {
      setError(String(e));
    }
  };

  const handleSaveEnv = async () => {
    if (!env) return;
    setSaving(true);
    setError(null);
    setSavedNotice(null);
    try {
      const updated = await desktopApi.saveEnvSettings({
        port: Number(env.port) || 58900,
        host: env.host,
        enable_ipv6: env.enable_ipv6,
        trust_lan: env.trust_lan,
        log_level: env.log_level,
        quota_alert_enabled: env.quota_alert_enabled,
        apns_enabled: env.apns_enabled,
        live_activity_push_enabled: env.live_activity_push_enabled,
      });
      setEnv(updated);
      setSavedNotice("配置已原子写入 .env（保留原有注释与其他自定义项），重启网关后生效。");
      onSaved();
    } catch (e) {
      setError(String(e));
    } finally {
      setSaving(false);
    }
  };

  const handleCheckUpdate = async () => {
    setCheckingUpdate(true);
    setError(null);
    try {
      const res = await desktopApi.checkMgyUpdate();
      setUpdateInfo(res);
    } catch (e) {
      setError(String(e));
    } finally {
      setCheckingUpdate(false);
    }
  };

  if (!env || !prefs) {
    return <div className="empty-state">正在读取配置...</div>;
  }

  return (
    <div>
      {error && (
        <div className="banner banner-danger">
          <div className="banner-body">
            <div>
              <div className="banner-title">操作失败</div>
              <div className="banner-desc">{error}</div>
            </div>
          </div>
        </div>
      )}

      {savedNotice && (
        <div className="banner banner-ok">
          <div className="banner-body">
            <Check size={16} style={{ color: "var(--ok)", flexShrink: 0, marginTop: 2 }} />
            <div>
              <div className="banner-title">已保存</div>
              <div className="banner-desc">{savedNotice}</div>
            </div>
          </div>
          {overview?.ownership === "running_managed" && (
            <button className="btn btn-sm" onClick={onRestart}>
              <RefreshCw size={13} />
              立即重启生效
            </button>
          )}
        </div>
      )}

      <div className="section">
        <div className="section-header">
          <h2 className="section-title">桌面端与 mgy 托管</h2>
        </div>
        <div className="panel">
          <div className="form-row">
            <div>
              <div className="form-label">开机自动启动并隐藏到托盘</div>
              <div className="form-desc">仅写入当前用户登录项，无需管理员权限</div>
            </div>
            <div>
              <label className="toggle">
                <input
                  type="checkbox"
                  checked={autostart}
                  onChange={(e) => void handleToggleAutostart(e.target.checked)}
                />
                <span className="toggle-track" />
              </label>
            </div>
          </div>

          <div className="form-row">
            <div>
              <div className="form-label">启动桌面端时自动拉起网关</div>
              <div className="form-desc">打开本软件后自动以无黑框模式启动受管 mgy</div>
            </div>
            <div>
              <label className="toggle">
                <input
                  type="checkbox"
                  checked={prefs.auto_start_gateway_on_launch}
                  onChange={(e) =>
                    void handleSavePrefs({
                      ...prefs,
                      auto_start_gateway_on_launch: e.target.checked,
                    })
                  }
                />
                <span className="toggle-track" />
              </label>
            </div>
          </div>

          <div className="form-row">
            <div>
              <div className="form-label">官方 mgy.exe 路径</div>
              <div className="form-desc">留空则自动探测同目录、PATH 与常见安装路径</div>
            </div>
            <div style={{ display: "flex", gap: 8 }}>
              <input
                className="input mono"
                style={{ flex: 1 }}
                placeholder={overview?.mgy_path || "例如 E:\\Tools\\Multigravity\\mgy.exe"}
                value={prefs.mgy_path ?? ""}
                onChange={(e) =>
                  setPrefs({ ...prefs, mgy_path: e.target.value || null })
                }
              />
              <button
                className="btn btn-sm"
                onClick={() => void handleSavePrefs(prefs)}
              >
                应用
              </button>
            </div>
          </div>

          <div className="form-row">
            <div>
              <div className="form-label">检查官方 mgy 更新</div>
              <div className="form-desc">
                当前版本：{overview?.mgy_version || "未知"} · 安装来源：{overview?.install_source || "unknown"}
              </div>
            </div>
            <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
              <button
                className="btn btn-sm"
                disabled={checkingUpdate || !overview?.mgy_found}
                onClick={() => void handleCheckUpdate()}
              >
                <Download size={13} />
                {checkingUpdate ? "正在检查..." : "检查新版本"}
              </button>
              {updateInfo && (
                <button
                  className="btn btn-sm btn-ghost"
                  onClick={() => desktopApi.openExternalUrl(updateInfo.release_url)}
                >
                  前往 Releases
                </button>
              )}
            </div>
          </div>
          {updateInfo && (
            <div className="kv-row" style={{ background: "var(--bg-subtle)" }}>
              <pre
                className="mono"
                style={{
                  margin: 0,
                  fontSize: 12,
                  whiteSpace: "pre-wrap",
                  color: "var(--text-secondary)",
                }}
              >
                {updateInfo.message}
              </pre>
            </div>
          )}
        </div>
      </div>

      <div className="section">
        <div className="section-header">
          <h2 className="section-title">网关常用配置（.env）</h2>
          <span className="section-hint mono">{env.env_path}</span>
        </div>
        <div className="panel">
          <div className="form-row">
            <div>
              <div className="form-label">监听端口</div>
              <div className="form-desc">MULTIGRAVITY_PORT（默认 58900）</div>
            </div>
            <input
              type="number"
              min={1}
              max={65535}
              className="input mono"
              style={{ width: 140 }}
              value={env.port}
              onChange={(e) =>
                setEnv({ ...env, port: Number(e.target.value) || 58900 })
              }
            />
          </div>

          <div className="form-row">
            <div>
              <div className="form-label">监听地址</div>
              <div className="form-desc">MULTIGRAVITY_HOST（留空监听全网卡，127.0.0.1 仅本机）</div>
            </div>
            <input
              className="input mono"
              style={{ width: 220 }}
              placeholder="留空为全网卡"
              value={env.host}
              onChange={(e) => setEnv({ ...env, host: e.target.value })}
            />
          </div>

          <div className="form-row">
            <div>
              <div className="form-label">启用 IPv4 / IPv6 双栈监听</div>
              <div className="form-desc">MULTIGRAVITY_ENABLE_IPV6</div>
            </div>
            <label className="toggle">
              <input
                type="checkbox"
                checked={env.enable_ipv6}
                onChange={(e) => setEnv({ ...env, enable_ipv6: e.target.checked })}
              />
              <span className="toggle-track" />
            </label>
          </div>

          <div className="form-row">
            <div>
              <div className="form-label">信任局域网免配对访问</div>
              <div className="form-desc">MULTIGRAVITY_TRUST_LAN（建议保持关闭以确保安全）</div>
            </div>
            <label className="toggle">
              <input
                type="checkbox"
                checked={env.trust_lan}
                onChange={(e) => setEnv({ ...env, trust_lan: e.target.checked })}
              />
              <span className="toggle-track" />
            </label>
          </div>

          <div className="form-row">
            <div>
              <div className="form-label">日志级别</div>
              <div className="form-desc">MULTIGRAVITY_LOG_LEVEL</div>
            </div>
            <select
              className="input"
              style={{ width: 140 }}
              value={env.log_level}
              onChange={(e) => setEnv({ ...env, log_level: e.target.value })}
            >
              <option value="debug">debug</option>
              <option value="info">info</option>
              <option value="warn">warn</option>
              <option value="error">error</option>
            </select>
          </div>

          <div className="form-row">
            <div>
              <div className="form-label">后台配额告警轮询</div>
              <div className="form-desc">QUOTA_ALERT_ENABLED</div>
            </div>
            <label className="toggle">
              <input
                type="checkbox"
                checked={env.quota_alert_enabled}
                onChange={(e) =>
                  setEnv({ ...env, quota_alert_enabled: e.target.checked })
                }
              />
              <span className="toggle-track" />
            </label>
          </div>

          <div className="form-row">
            <div>
              <div className="form-label">APNs 远程推送 / 灵动岛更新</div>
              <div className="form-desc">APNS_ENABLED 与 LIVE_ACTIVITY_PUSH_ENABLED</div>
            </div>
            <div style={{ display: "flex", alignItems: "center", gap: 18 }}>
              <label style={{ display: "inline-flex", alignItems: "center", gap: 8 }}>
                <span className="toggle">
                  <input
                    type="checkbox"
                    checked={env.apns_enabled}
                    onChange={(e) =>
                      setEnv({ ...env, apns_enabled: e.target.checked })
                    }
                  />
                  <span className="toggle-track" />
                </span>
                <span style={{ fontSize: 13 }}>APNs</span>
              </label>
              <label style={{ display: "inline-flex", alignItems: "center", gap: 8 }}>
                <span className="toggle">
                  <input
                    type="checkbox"
                    checked={env.live_activity_push_enabled}
                    onChange={(e) =>
                      setEnv({
                        ...env,
                        live_activity_push_enabled: e.target.checked,
                      })
                    }
                  />
                  <span className="toggle-track" />
                </span>
                <span style={{ fontSize: 13 }}>灵动岛</span>
              </label>
            </div>
          </div>

          <div className="kv-row" style={{ background: "var(--bg-subtle)" }}>
            <span className="section-hint">
              保存时仅更新以上常用项，原文件中的注释与其他配置将原样保留。
            </span>
            <button
              className="btn btn-primary btn-sm"
              disabled={saving}
              onClick={() => void handleSaveEnv()}
            >
              <Save size={13} />
              {saving ? "保存中..." : "保存配置"}
            </button>
          </div>
        </div>
      </div>
    </div>
  );
}
