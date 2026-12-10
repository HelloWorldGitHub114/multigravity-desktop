import { useCallback, useEffect, useRef, useState } from "react";
import { Check, Copy, Download, RefreshCw, ShieldCheck, Square } from "lucide-react";
import { desktopApi } from "../lib/api";
import type {
  AppPreferences,
  EnvSettings,
  GatewayOverview,
  UpdateApplyView,
  UpdateCheckView,
} from "../lib/types";

interface Props {
  overview: GatewayOverview | null;
  busy: boolean;
  onSaved: () => void;
  onRestart: () => void;
  onStopGateway: () => void;
}

type SaveState = "idle" | "saving" | "saved";

export function SettingsPage({ overview, busy, onSaved, onRestart, onStopGateway }: Props) {
  const [env, setEnv] = useState<EnvSettings | null>(null);
  const [portInput, setPortInput] = useState<string>("58900");
  const [prefs, setPrefs] = useState<AppPreferences | null>(null);
  const [autostart, setAutostart] = useState(false);
  const [envSaveState, setEnvSaveState] = useState<SaveState>("idle");
  const [envDirtyRestart, setEnvDirtyRestart] = useState(false);
  const [prefsSaveState, setPrefsSaveState] = useState<SaveState>("idle");
  const [error, setError] = useState<string | null>(null);
  const [checkingUpdate, setCheckingUpdate] = useState(false);
  const [applyingUpdate, setApplyingUpdate] = useState(false);
  const [updateInfo, setUpdateInfo] = useState<UpdateCheckView | null>(null);
  const [applyResult, setApplyResult] = useState<UpdateApplyView | null>(null);
  const [copiedCmd, setCopiedCmd] = useState(false);

  // 串行写入队列，防止连续切换多个开关时发生并发覆盖
  const envSavingRef = useRef(false);
  const pendingEnvRef = useRef<EnvSettings | null>(null);
  const envTimerRef = useRef<number | null>(null);
  const prefsTimerRef = useRef<number | null>(null);
  const envLatestRef = useRef<EnvSettings | null>(null);
  const prefsLatestRef = useRef<AppPreferences | null>(null);

  useEffect(() => {
    void Promise.all([
      desktopApi.getEnvSettings(),
      desktopApi.getAppPreferences(),
      desktopApi.getAutostartEnabled(),
    ]).then(([e, p, auto]) => {
      setEnv(e);
      envLatestRef.current = e;
      setPortInput(String(e.port));
      setPrefs(p);
      prefsLatestRef.current = p;
      setAutostart(auto);
    });

    return () => {
      if (envTimerRef.current !== null) {
        window.clearTimeout(envTimerRef.current);
        envTimerRef.current = null;
        if (envLatestRef.current) {
          const cur = envLatestRef.current;
          void desktopApi
            .saveEnvSettings({
              port: cur.port,
              host: cur.host,
              enable_ipv6: cur.enable_ipv6,
              trust_lan: cur.trust_lan,
              log_level: cur.log_level,
              quota_alert_enabled: cur.quota_alert_enabled,
              apns_enabled: cur.apns_enabled,
              live_activity_push_enabled: cur.live_activity_push_enabled,
            })
            .catch(() => {});
        }
      }
      if (prefsTimerRef.current !== null) {
        window.clearTimeout(prefsTimerRef.current);
        prefsTimerRef.current = null;
        if (prefsLatestRef.current) {
          void desktopApi.saveAppPreferences(prefsLatestRef.current).catch(() => {});
        }
      }
    };
  }, []);

  // 切换 mgy 路径后清空旧检查/更新结果，防止拿 A 的检查结果更新 B
  useEffect(() => {
    setUpdateInfo(null);
    setApplyResult(null);
  }, [overview?.mgy_path, prefs?.mgy_path]);

  const flushEnvSave = useCallback(
    async (target: EnvSettings) => {
      pendingEnvRef.current = target;
      if (envSavingRef.current) return;

      envSavingRef.current = true;
      setEnvSaveState("saving");
      setError(null);
      try {
        while (pendingEnvRef.current) {
          const current = pendingEnvRef.current;
          pendingEnvRef.current = null;
          await desktopApi.saveEnvSettings({
            port: current.port,
            host: current.host,
            enable_ipv6: current.enable_ipv6,
            trust_lan: current.trust_lan,
            log_level: current.log_level,
            quota_alert_enabled: current.quota_alert_enabled,
            apns_enabled: current.apns_enabled,
            live_activity_push_enabled: current.live_activity_push_enabled,
          });
        }
        setEnvSaveState("saved");
        setEnvDirtyRestart(true);
        onSaved();
      } catch (e) {
        setError(String(e));
        setEnvSaveState("idle");
      } finally {
        envSavingRef.current = false;
      }
    },
    [onSaved],
  );

  const commitEnv = useCallback(
    (next: EnvSettings, debounceMs = 0) => {
      setEnv(next);
      envLatestRef.current = next;
      if (envTimerRef.current !== null) {
        window.clearTimeout(envTimerRef.current);
        envTimerRef.current = null;
      }
      if (debounceMs > 0) {
        envTimerRef.current = window.setTimeout(() => {
          envTimerRef.current = null;
          if (envLatestRef.current) {
            void flushEnvSave(envLatestRef.current);
          }
        }, debounceMs);
      } else {
        void flushEnvSave(next);
      }
    },
    [flushEnvSave],
  );

  const savePrefsNow = useCallback(
    async (next: AppPreferences) => {
      setPrefsSaveState("saving");
      setError(null);
      try {
        const saved = await desktopApi.saveAppPreferences(next);
        setPrefs(saved);
        prefsLatestRef.current = saved;
        setPrefsSaveState("saved");
        onSaved();
      } catch (e) {
        setError(String(e));
        setPrefsSaveState("idle");
      }
    },
    [onSaved],
  );

  const commitPrefs = useCallback(
    (next: AppPreferences, debounceMs = 0) => {
      setPrefs(next);
      prefsLatestRef.current = next;
      if (prefsTimerRef.current !== null) {
        window.clearTimeout(prefsTimerRef.current);
        prefsTimerRef.current = null;
      }
      if (debounceMs > 0) {
        prefsTimerRef.current = window.setTimeout(() => {
          prefsTimerRef.current = null;
          if (prefsLatestRef.current) {
            void savePrefsNow(prefsLatestRef.current);
          }
        }, debounceMs);
      } else {
        void savePrefsNow(next);
      }
    },
    [savePrefsNow],
  );

  const handleToggleAutostart = async (next: boolean) => {
    setError(null);
    try {
      const actual = await desktopApi.setAutostartEnabled(next);
      setAutostart(actual);
    } catch (e) {
      setError(String(e));
    }
  };

  const handlePortChange = (raw: string) => {
    setPortInput(raw);
    if (!env) return;
    const parsed = Number(raw);
    if (Number.isInteger(parsed) && parsed >= 1 && parsed <= 65535) {
      commitEnv({ ...env, port: parsed }, 450);
    }
  };

  const handlePortBlur = () => {
    if (!env) return;
    const parsed = Number(portInput);
    if (Number.isInteger(parsed) && parsed >= 1 && parsed <= 65535) {
      if (parsed !== env.port || envTimerRef.current !== null) {
        commitEnv({ ...env, port: parsed }, 0);
      }
    } else {
      // 非法输入回退为当前生效端口
      setPortInput(String(env.port));
    }
  };

  const handleCheckUpdate = async () => {
    setCheckingUpdate(true);
    setError(null);
    setApplyResult(null);
    try {
      const res = await desktopApi.checkMgyUpdate();
      setUpdateInfo(res);
    } catch (e) {
      setError(String(e));
    } finally {
      setCheckingUpdate(false);
    }
  };

  const handleApplyUpdate = async () => {
    setApplyingUpdate(true);
    setError(null);
    try {
      const res = await desktopApi.applyMgyUpdate();
      setApplyResult(res);
      if (res.updated || res.up_to_date) {
        setUpdateInfo(null);
        onSaved();
      }
    } catch (e) {
      setError(String(e));
    } finally {
      setApplyingUpdate(false);
    }
  };

  const copyCommand = async (cmd: string) => {
    try {
      await navigator.clipboard.writeText(cmd);
      setCopiedCmd(true);
      window.setTimeout(() => setCopiedCmd(false), 1600);
    } catch {
      // Ignore clipboard failure
    }
  };

  if (!env || !prefs) {
    return <div className="empty-state">正在读取配置...</div>;
  }

  const supportsUpdateV1 = Boolean(overview?.capabilities.includes("update.v1"));
  const canDirectUpdate = Boolean(
    supportsUpdateV1 &&
      updateInfo?.update_available &&
      updateInfo.install_source === "standalone",
  );
  const upgradeCmd =
    applyResult?.upgrade_command || updateInfo?.upgrade_command || "";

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

      <div className="section">
        <div className="section-header">
          <h2 className="section-title">桌面端与 mgy 托管</h2>
          {prefsSaveState !== "idle" && (
            <span className="section-hint" style={{ display: "inline-flex", alignItems: "center", gap: 4 }}>
              {prefsSaveState === "saving" ? (
                "正在自动保存..."
              ) : (
                <>
                  <Check size={13} style={{ color: "var(--ok)" }} />
                  已自动保存
                </>
              )}
            </span>
          )}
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
                    commitPrefs({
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
              <div className="form-label">官方 mgy 可执行文件路径</div>
              <div className="form-desc">留空则自动探测同目录、PATH 与常见安装路径（修改后自动保存）</div>
            </div>
            <input
              className="input mono"
              style={{ width: "100%" }}
              placeholder={overview?.mgy_path || "例如 C:\\Users\\...\\.local\\bin\\mgy.exe"}
              value={prefs.mgy_path ?? ""}
              onChange={(e) =>
                commitPrefs({ ...prefs, mgy_path: e.target.value || null }, 500)
              }
              onBlur={() => {
                if (prefsTimerRef.current !== null && prefsLatestRef.current) {
                  commitPrefs(prefsLatestRef.current, 0);
                }
              }}
            />
          </div>

          <div className="form-row">
            <div>
              <div className="form-label">检查与升级官方 mgy</div>
              <div className="form-desc">
                当前版本：{overview?.mgy_version || "未知"} · 安装来源：{overview?.install_source || "unknown"}
              </div>
            </div>
            <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
              <button
                className="btn btn-sm"
                disabled={checkingUpdate || applyingUpdate || !overview?.mgy_found}
                onClick={() => void handleCheckUpdate()}
              >
                <Download size={13} />
                {checkingUpdate ? "正在检查..." : "检查新版本"}
              </button>
              {canDirectUpdate && (
                <button
                  className="btn btn-sm btn-primary"
                  disabled={applyingUpdate || checkingUpdate}
                  onClick={() => void handleApplyUpdate()}
                >
                  <Download size={13} />
                  {applyingUpdate ? "正在下载校验..." : `一键更新至 v${updateInfo?.latest_version}`}
                </button>
              )}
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

          {updateInfo && !applyResult && (
            <div className="kv-row" style={{ background: "var(--bg-subtle)", flexWrap: "wrap" }}>
              <div style={{ flex: 1, minWidth: 200 }}>
                <div style={{ fontSize: 13, fontWeight: 500 }}>{updateInfo.message}</div>
                {upgradeCmd && (
                  <div
                    className="mono"
                    style={{
                      marginTop: 6,
                      fontSize: 12,
                      color: "var(--text-secondary)",
                      wordBreak: "break-all",
                    }}
                  >
                    升级命令：{upgradeCmd}
                  </div>
                )}
              </div>
              {upgradeCmd && (
                <button
                  className="btn btn-sm"
                  style={{ flexShrink: 0 }}
                  onClick={() => void copyCommand(upgradeCmd)}
                >
                  {copiedCmd ? <Check size={13} /> : <Copy size={13} />}
                  {copiedCmd ? "已复制命令" : "复制升级命令"}
                </button>
              )}
            </div>
          )}

          {applyResult && (
            <div
              className="kv-row"
              style={{
                background: applyResult.updated || applyResult.up_to_date
                  ? "var(--ok-bg)"
                  : applyResult.error_code === "binary_locked" || applyResult.error_code === "package_managed"
                    ? "var(--warn-bg)"
                    : "var(--danger-bg)",
                flexWrap: "wrap",
              }}
            >
              <div style={{ flex: 1, minWidth: 200 }}>
                <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap", fontSize: 13, fontWeight: 500 }}>
                  <span>{applyResult.message}</span>
                  {applyResult.updated && applyResult.checksum_verified && (
                    <span className="pill pill-ok" style={{ textTransform: "none" }}>
                      <ShieldCheck size={11} />
                      SHA-256 已校验
                    </span>
                  )}
                </div>
                {applyResult.upgrade_command && (
                  <div className="mono" style={{ marginTop: 6, fontSize: 12, color: "var(--text-secondary)" }}>
                    升级命令：{applyResult.upgrade_command}
                  </div>
                )}
              </div>
              <div style={{ display: "flex", gap: 8, flexShrink: 0, flexWrap: "wrap" }}>
                {applyResult.upgrade_command && (
                  <button
                    className="btn btn-sm"
                    onClick={() => void copyCommand(applyResult.upgrade_command)}
                  >
                    {copiedCmd ? <Check size={13} /> : <Copy size={13} />}
                    {copiedCmd ? "已复制命令" : "复制升级命令"}
                  </button>
                )}
                {applyResult.error_code === "binary_locked" &&
                  overview?.ownership === "running_managed" && (
                    <button
                      className="btn btn-sm btn-danger"
                      disabled={busy}
                      onClick={onStopGateway}
                    >
                      <Square size={12} />
                      先停止网关
                    </button>
                  )}
                {applyResult.updated &&
                  applyResult.restart_required &&
                  overview?.ownership === "running_managed" && (
                    <button
                      className="btn btn-sm btn-primary"
                      disabled={busy}
                      onClick={() => {
                        setApplyResult((prev) =>
                          prev ? { ...prev, restart_required: false } : prev,
                        );
                        onRestart();
                      }}
                    >
                      <RefreshCw size={13} />
                      立即重启网关生效
                    </button>
                  )}
                {applyResult.updated &&
                  applyResult.restart_required &&
                  overview?.ownership === "running_external" && (
                    <span className="section-hint">
                      当前网关为外部实例，请在「运行总览」接管或手动重启外部 mgy 后生效。
                    </span>
                  )}
              </div>
            </div>
          )}
        </div>
      </div>

      <div className="section">
        <div className="section-header">
          <h2 className="section-title">网关常用配置（.env）</h2>
          <div style={{ display: "flex", alignItems: "center", gap: 10, flexWrap: "wrap" }}>
            {envSaveState !== "idle" && (
              <span className="section-hint" style={{ display: "inline-flex", alignItems: "center", gap: 4 }}>
                {envSaveState === "saving" ? (
                  "正在自动保存..."
                ) : (
                  <>
                    <Check size={13} style={{ color: "var(--ok)" }} />
                    已自动保存，重启网关后生效
                  </>
                )}
              </span>
            )}
            {envDirtyRestart && overview?.ownership === "running_managed" && (
              <button
                className="btn btn-sm"
                disabled={busy}
                onClick={() => {
                  setEnvDirtyRestart(false);
                  onRestart();
                }}
              >
                <RefreshCw size={13} />
                重启网关生效
              </button>
            )}
            <span className="section-hint mono">{env.env_path}</span>
          </div>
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
              value={portInput}
              onChange={(e) => handlePortChange(e.target.value)}
              onBlur={handlePortBlur}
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
              onChange={(e) => commitEnv({ ...env, host: e.target.value }, 450)}
              onBlur={() => {
                if (envTimerRef.current !== null && envLatestRef.current) {
                  commitEnv(envLatestRef.current, 0);
                }
              }}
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
                onChange={(e) => commitEnv({ ...env, enable_ipv6: e.target.checked })}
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
                onChange={(e) => commitEnv({ ...env, trust_lan: e.target.checked })}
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
              onChange={(e) => commitEnv({ ...env, log_level: e.target.value })}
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
                  commitEnv({ ...env, quota_alert_enabled: e.target.checked })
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
                      commitEnv({ ...env, apns_enabled: e.target.checked })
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
                      commitEnv({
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
              所有修改均会自动原子写入 .env，并保留原文件中的注释与其他自定义项。
            </span>
          </div>
        </div>
      </div>
    </div>
  );
}
