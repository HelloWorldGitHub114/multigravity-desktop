import { useCallback, useEffect, useRef, useState } from "react";
import { Check, Copy, Download, Loader2, RefreshCw } from "lucide-react";
import { desktopApi } from "../lib/api";
import type {
  AppPreferences,
  EnvSettings,
  EnvSettingsPatch,
  GatewayOverview,
  UpdateApplyView,
  UpdateCheckView,
} from "../lib/types";

interface Props {
  overview: GatewayOverview | null;
  busy: boolean;
  updateCheck: UpdateCheckView | null;
  updateCheckedAt: number;
  checkingUpdate: boolean;
  updateCheckError: string | null;
  autoCheckNonce: number;
  pendingRestart: boolean;
  onCheckUpdate: (force: boolean) => void;
  onApplyUpdate: (withStopRestart: boolean) => Promise<UpdateApplyView>;
  onEnvDirty: () => void;
  onClearUpdateCache: () => void;
  onRegisterBeforeCloseFlush: (fn: (() => Promise<void>) | null) => void;
  onSaved: () => void;
  onRestart: () => void;
}

type SaveState = "idle" | "saving" | "saved";

const LOG_LEVELS = ["debug", "info", "warn", "error"] as const;

function formatInstallSourceLabel(src: string): string {
  switch (src.toLowerCase()) {
    case "standalone":
      return "独立安装";
    case "winget":
      return "Winget";
    case "homebrew":
      return "Homebrew";
    default:
      return src || "未知";
  }
}

export function SettingsPage({
  overview,
  busy,
  updateCheck,
  updateCheckedAt,
  checkingUpdate,
  updateCheckError,
  autoCheckNonce,
  pendingRestart,
  onCheckUpdate,
  onApplyUpdate,
  onEnvDirty,
  onClearUpdateCache,
  onRegisterBeforeCloseFlush,
  onSaved,
  onRestart,
}: Props) {
  const [env, setEnv] = useState<EnvSettings | null>(null);
  const [envLoadError, setEnvLoadError] = useState<string | null>(null);
  const [portInput, setPortInput] = useState<string>("58900");
  const [prefs, setPrefs] = useState<AppPreferences | null>(null);
  const [prefsLoaded, setPrefsLoaded] = useState(false);
  const [autostart, setAutostart] = useState(false);
  const [envSaveState, setEnvSaveState] = useState<SaveState>("idle");
  const [prefsSaveState, setPrefsSaveState] = useState<SaveState>("idle");
  const [error, setError] = useState<string | null>(null);
  const [applyingUpdate, setApplyingUpdate] = useState(false);
  const [applyResult, setApplyResult] = useState<UpdateApplyView | null>(null);
  const [copiedCmd, setCopiedCmd] = useState(false);

  const envSavingRef = useRef(false);
  const envFlushPromiseRef = useRef<Promise<void>>(Promise.resolve());
  const pendingEnvPatchRef = useRef<EnvSettingsPatch | null>(null);
  const debouncedEnvPatchRef = useRef<EnvSettingsPatch>({});
  const debouncedPortRef = useRef<number | null>(null);
  const envTimerRef = useRef<number | null>(null);
  const portTimerRef = useRef<number | null>(null);

  const prefsSavingRef = useRef(false);
  const prefsFlushPromiseRef = useRef<Promise<void>>(Promise.resolve());
  const pendingPrefsRef = useRef<AppPreferences | null>(null);
  const prefsDraftSeqRef = useRef(0);
  const prefsTimerRef = useRef<number | null>(null);
  const envLatestRef = useRef<EnvSettings | null>(null);
  const lastSavedPortRef = useRef<number>(58900);
  const prefsLatestRef = useRef<AppPreferences | null>(null);
  const prevCustomPathRef = useRef<string | null>(null);
  const overviewPathRef = useRef<string>("");
  const onCheckUpdateRef = useRef(onCheckUpdate);
  onCheckUpdateRef.current = onCheckUpdate;
  overviewPathRef.current = overview?.mgy_path ?? "";

  const reloadEnv = useCallback(async () => {
    setEnvLoadError(null);
    try {
      const e = await desktopApi.getEnvSettings();
      setEnv(e);
      envLatestRef.current = e;
      lastSavedPortRef.current = e.port;
      setPortInput(String(e.port));
    } catch (err) {
      setEnv(null);
      envLatestRef.current = null;
      setEnvLoadError(String(err));
    }
  }, []);

  useEffect(() => {
    let active = true;
    void Promise.allSettled([
      desktopApi.getEnvSettings(),
      desktopApi.getAppPreferences(),
      desktopApi.getAutostartEnabled(),
    ]).then(([envRes, prefsRes, autoRes]) => {
      if (!active) return;
      if (envRes.status === "fulfilled") {
        setEnv(envRes.value);
        envLatestRef.current = envRes.value;
        lastSavedPortRef.current = envRes.value.port;
        setPortInput(String(envRes.value.port));
        setEnvLoadError(null);
      } else {
        setEnvLoadError(String(envRes.reason));
      }
      if (prefsRes.status === "fulfilled") {
        setPrefs(prefsRes.value);
        prefsLatestRef.current = prefsRes.value;
      } else {
        setError(String(prefsRes.reason));
      }
      if (autoRes.status === "fulfilled") {
        setAutostart(autoRes.value);
      }
      setPrefsLoaded(true);
    });

    return () => {
      active = false;
      const patchToFlush: EnvSettingsPatch = { ...debouncedEnvPatchRef.current };
      debouncedEnvPatchRef.current = {};
      if (debouncedPortRef.current !== null) {
        patchToFlush.port = debouncedPortRef.current;
        debouncedPortRef.current = null;
      }
      if (envTimerRef.current !== null) {
        window.clearTimeout(envTimerRef.current);
        envTimerRef.current = null;
      }
      if (portTimerRef.current !== null) {
        window.clearTimeout(portTimerRef.current);
        portTimerRef.current = null;
      }
      if (Object.keys(patchToFlush).length > 0) {
        void desktopApi.saveEnvSettings(patchToFlush).catch(() => {});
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

  const supportsUpdateV1 = Boolean(
    overview?.mgy_found && overview?.capabilities.includes("update.v1"),
  );

  useEffect(() => {
    if (supportsUpdateV1) {
      onCheckUpdateRef.current(autoCheckNonce > 0);
    }
  }, [supportsUpdateV1, autoCheckNonce]);

  useEffect(() => {
    if (!prefsLoaded) return;
    const customPath = prefs?.mgy_path ?? "";
    if (prevCustomPathRef.current !== null && prevCustomPathRef.current !== customPath) {
      setApplyResult(null);
      onClearUpdateCache();
    }
    prevCustomPathRef.current = customPath;
  }, [prefsLoaded, prefs?.mgy_path, onClearUpdateCache]);

  const flushEnvPatch = useCallback(
    async (patch: EnvSettingsPatch) => {
      if (Object.keys(patch).length === 0) return envFlushPromiseRef.current;
      pendingEnvPatchRef.current = {
        ...(pendingEnvPatchRef.current ?? {}),
        ...patch,
      };
      if (envSavingRef.current) return envFlushPromiseRef.current;

      envSavingRef.current = true;
      setEnvSaveState("saving");
      setError(null);

      const work = (async () => {
        try {
          while (pendingEnvPatchRef.current) {
            const current = pendingEnvPatchRef.current;
            pendingEnvPatchRef.current = null;
            const saved = await desktopApi.saveEnvSettings(current);
            if (current.port !== undefined) {
              lastSavedPortRef.current = saved.port;
            }
          }
          setEnvSaveState("saved");
          onEnvDirty();
          onSaved();
        } catch (e) {
          setError(String(e));
          setEnvSaveState("idle");
        } finally {
          envSavingRef.current = false;
        }
      })();
      envFlushPromiseRef.current = work;
      return work;
    },
    [onSaved, onEnvDirty],
  );

  const commitEnvPatch = useCallback(
    (patch: EnvSettingsPatch, debounceMs = 0) => {
      if (!envLatestRef.current) return;
      const next: EnvSettings = { ...envLatestRef.current, ...patch };
      setEnv(next);
      envLatestRef.current = next;
      if (debounceMs > 0) {
        debouncedEnvPatchRef.current = { ...debouncedEnvPatchRef.current, ...patch };
        if (envTimerRef.current !== null) {
          window.clearTimeout(envTimerRef.current);
        }
        envTimerRef.current = window.setTimeout(() => {
          envTimerRef.current = null;
          const queued = debouncedEnvPatchRef.current;
          debouncedEnvPatchRef.current = {};
          void flushEnvPatch(queued);
        }, debounceMs);
      } else {
        const merged = { ...debouncedEnvPatchRef.current, ...patch };
        debouncedEnvPatchRef.current = {};
        if (envTimerRef.current !== null) {
          window.clearTimeout(envTimerRef.current);
          envTimerRef.current = null;
        }
        void flushEnvPatch(merged);
      }
    },
    [flushEnvPatch],
  );

  const flushPrefsSave = useCallback(
    async (target: AppPreferences) => {
      pendingPrefsRef.current = target;
      if (prefsSavingRef.current) return prefsFlushPromiseRef.current;

      prefsSavingRef.current = true;
      setPrefsSaveState("saving");
      setError(null);

      const work = (async () => {
        try {
          while (pendingPrefsRef.current) {
            const current = pendingPrefsRef.current;
            pendingPrefsRef.current = null;
            const reqSeq = prefsDraftSeqRef.current;
            const saved = await desktopApi.saveAppPreferences(current);
            // 仅当期间无更新输入草稿时才回写服务端结果，防止晚到响应覆盖新输入
            if (prefsDraftSeqRef.current === reqSeq && pendingPrefsRef.current === null) {
              setPrefs(saved);
              prefsLatestRef.current = saved;
            }
          }
          setPrefsSaveState("saved");
          onSaved();
        } catch (e) {
          setError(String(e));
          setPrefsSaveState("idle");
        } finally {
          prefsSavingRef.current = false;
        }
      })();
      prefsFlushPromiseRef.current = work;
      return work;
    },
    [onSaved],
  );

  const commitPrefs = useCallback(
    (next: AppPreferences, debounceMs = 0) => {
      prefsDraftSeqRef.current += 1;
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
            void flushPrefsSave(prefsLatestRef.current);
          }
        }, debounceMs);
      } else {
        void flushPrefsSave(next);
      }
    },
    [flushPrefsSave],
  );

  useEffect(() => {
    const drainAll = async () => {
      const pendingPatch: EnvSettingsPatch = { ...debouncedEnvPatchRef.current };
      debouncedEnvPatchRef.current = {};
      if (envTimerRef.current !== null) {
        window.clearTimeout(envTimerRef.current);
        envTimerRef.current = null;
      }
      if (portTimerRef.current !== null) {
        window.clearTimeout(portTimerRef.current);
        portTimerRef.current = null;
      }
      if (debouncedPortRef.current !== null) {
        pendingPatch.port = debouncedPortRef.current;
        debouncedPortRef.current = null;
      }
      const envPromise =
        Object.keys(pendingPatch).length > 0
          ? flushEnvPatch(pendingPatch)
          : envFlushPromiseRef.current;

      let prefsPromise = prefsFlushPromiseRef.current;
      if (prefsTimerRef.current !== null) {
        window.clearTimeout(prefsTimerRef.current);
        prefsTimerRef.current = null;
        if (prefsLatestRef.current) {
          prefsPromise = flushPrefsSave(prefsLatestRef.current);
        }
      }
      await Promise.allSettled([envPromise, prefsPromise]);
    };
    onRegisterBeforeCloseFlush(drainAll);
    return () => onRegisterBeforeCloseFlush(null);
  }, [onRegisterBeforeCloseFlush, flushEnvPatch, flushPrefsSave]);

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
    if (portTimerRef.current !== null) {
      window.clearTimeout(portTimerRef.current);
      portTimerRef.current = null;
    }
    const trimmed = raw.trim();
    const parsed = Number(trimmed);
    if (trimmed !== "" && Number.isInteger(parsed) && parsed >= 1 && parsed <= 65535) {
      debouncedPortRef.current = parsed;
      const next = { ...(envLatestRef.current ?? env), port: parsed };
      setEnv(next);
      envLatestRef.current = next;
      portTimerRef.current = window.setTimeout(() => {
        portTimerRef.current = null;
        const p = debouncedPortRef.current;
        debouncedPortRef.current = null;
        if (p !== null) {
          void flushEnvPatch({ port: p });
        }
      }, 450);
    } else {
      // 非法端口草稿不进入待保存状态，保持最后一次成功保存的端口值
      debouncedPortRef.current = null;
      const reverted = { ...(envLatestRef.current ?? env), port: lastSavedPortRef.current };
      setEnv(reverted);
      envLatestRef.current = reverted;
    }
  };

  const handlePortBlur = () => {
    if (!env) return;
    const hadPortTimer = portTimerRef.current !== null;
    if (portTimerRef.current !== null) {
      window.clearTimeout(portTimerRef.current);
      portTimerRef.current = null;
    }
    debouncedPortRef.current = null;
    const trimmed = portInput.trim();
    const parsed = Number(trimmed);
    if (trimmed !== "" && Number.isInteger(parsed) && parsed >= 1 && parsed <= 65535) {
      if (parsed !== lastSavedPortRef.current || hadPortTimer) {
        const next = { ...(envLatestRef.current ?? env), port: parsed };
        setEnv(next);
        envLatestRef.current = next;
        void flushEnvPatch({ port: parsed });
      }
    } else {
      const safePort = lastSavedPortRef.current;
      const reverted = { ...(envLatestRef.current ?? env), port: safePort };
      setEnv(reverted);
      envLatestRef.current = reverted;
      setPortInput(String(safePort));
    }
  };

  const handleRunUpdate = async (withStopRestart: boolean) => {
    const startPath = overviewPathRef.current;
    setApplyingUpdate(true);
    setError(null);
    try {
      const res = await onApplyUpdate(withStopRestart);
      if (overviewPathRef.current === startPath) {
        setApplyResult(res);
      }
    } catch (e) {
      if (overviewPathRef.current === startPath) {
        setError(String(e));
      }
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
      // Ignore
    }
  };

  if (!prefsLoaded || (!prefs && !error)) {
    return (
      <div className="list-card">
        <div className="empty-state">
          <div className="empty-title">正在读取配置…</div>
        </div>
      </div>
    );
  }

  const renderUpdateRow = () => {
    const releaseUrl =
      updateCheck?.release_url ||
      "https://github.com/GHSaiMo/antigravity-mobile/releases/latest";
    const installSource =
      applyResult?.install_source ||
      updateCheck?.install_source ||
      overview?.install_source ||
      "standalone";
    const isPackageManaged =
      installSource === "winget" || installSource === "homebrew";
    const pkgCommand =
      applyResult?.upgrade_command || updateCheck?.upgrade_command || "";

    if (!overview?.mgy_found) {
      return (
        <div className="form-row">
          <div className="form-row-copy">
            <div className="form-label">官方 mgy 版本</div>
            <div className="form-desc">请先指定有效的 mgy 程序路径</div>
          </div>
          <button
            className="btn-link"
            onClick={() => desktopApi.openExternalUrl(releaseUrl)}
          >
            下载最新版
          </button>
        </div>
      );
    }

    if (!supportsUpdateV1) {
      return (
        <div className="form-row">
          <div className="form-row-copy">
            <div className="form-label">官方 mgy 版本</div>
            <div className="form-desc">当前 mgy 版本不支持应用内更新</div>
          </div>
          <button
            className="btn-link"
            onClick={() => desktopApi.openExternalUrl(releaseUrl)}
          >
            下载最新版
          </button>
        </div>
      );
    }

    if (applyingUpdate) {
      return (
        <div className="form-row">
          <div style={{ display: "flex", alignItems: "center", gap: 8, fontSize: 12.5 }}>
            <Loader2 size={14} className="spin" style={{ color: "var(--accent)" }} />
            <span>正在下载并校验更新…</span>
          </div>
        </div>
      );
    }

    if (applyResult?.error_code === "binary_locked") {
      return (
        <div className="form-row" style={{ background: "var(--warn-soft)", flexWrap: "wrap" }}>
          <div className="form-row-copy">
            <div className="form-label">网关正在运行，需要先停止才能替换程序</div>
            <div className="form-desc">
              {overview.ownership === "running_managed"
                ? "点击右侧按钮将自动停止网关、完成更新并重新启动。"
                : "当前为外部实例占用，请先停止外部 mgy 进程后再重试。"}
            </div>
          </div>
          {overview.ownership === "running_managed" && (
            <button
              className="btn btn-sm btn-primary"
              disabled={busy || prefsSaveState === "saving"}
              onClick={() => void handleRunUpdate(true)}
            >
              停止网关并更新
            </button>
          )}
        </div>
      );
    }

    if (applyResult?.updated) {
      return (
        <div className="form-row" style={{ background: "var(--ok-soft)" }}>
          <div style={{ display: "flex", alignItems: "center", gap: 7, fontSize: 12.5 }}>
            <Check size={14} style={{ color: "var(--ok)", flexShrink: 0 }} />
            <span>{applyResult.message}</span>
          </div>
        </div>
      );
    }

    if (applyResult && !applyResult.up_to_date && applyResult.error_code !== "package_managed") {
      return (
        <div className="form-row" style={{ background: "var(--danger-soft)", flexWrap: "wrap" }}>
          <span style={{ fontSize: 12.5, flex: 1 }}>{applyResult.message}</span>
          <button
            className="btn btn-sm"
            disabled={busy || prefsSaveState === "saving"}
            onClick={() => void handleRunUpdate(overview.ownership === "running_managed")}
          >
            重试
          </button>
        </div>
      );
    }

    if (checkingUpdate) {
      return (
        <div className="form-row">
          <div
            style={{
              display: "flex",
              alignItems: "center",
              gap: 8,
              fontSize: 12.5,
              color: "var(--text-secondary)",
            }}
          >
            <Loader2 size={13} className="spin" />
            <span>正在检查官方 mgy 更新…</span>
          </div>
        </div>
      );
    }

    if (updateCheckError) {
      return (
        <div className="form-row" style={{ background: "var(--danger-soft)", flexWrap: "wrap" }}>
          <span style={{ fontSize: 12.5, flex: 1 }}>检查更新失败：{updateCheckError}</span>
          <button className="btn btn-sm" onClick={() => onCheckUpdate(true)}>
            重试
          </button>
        </div>
      );
    }

    if (updateCheck?.update_available) {
      if (isPackageManaged || applyResult?.error_code === "package_managed") {
        return (
          <div className="kv-row" style={{ display: "block" }}>
            <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
              <span style={{ fontSize: 12.5, fontWeight: 500 }}>
                发现新版本 v{updateCheck.latest_version}，请通过 {formatInstallSourceLabel(installSource)} 更新
              </span>
              <button
                className="btn-link"
                onClick={() => desktopApi.openExternalUrl(releaseUrl)}
              >
                更新说明
              </button>
            </div>
            {pkgCommand && (
              <div className="code-box mono">
                <code>{pkgCommand}</code>
                <button
                  className="btn btn-sm btn-ghost btn-icon"
                  title={copiedCmd ? "已复制" : "复制升级命令"}
                  onClick={() => void copyCommand(pkgCommand)}
                >
                  {copiedCmd ? (
                    <Check size={13} style={{ color: "var(--ok)" }} />
                  ) : (
                    <Copy size={13} />
                  )}
                </button>
              </div>
            )}
          </div>
        );
      }

      return (
        <div className="form-row" style={{ flexWrap: "wrap" }}>
          <div className="form-row-copy">
            <div className="form-label">发现 mgy 新版本 v{updateCheck.latest_version}</div>
            <div className="form-desc">当前版本 v{updateCheck.current_version}</div>
          </div>
          <div style={{ display: "flex", alignItems: "center", gap: 10 }}>
            <button
              className="btn-link"
              onClick={() => desktopApi.openExternalUrl(releaseUrl)}
            >
              更新说明
            </button>
            <button
              className="btn btn-sm btn-primary"
              disabled={busy || prefsSaveState === "saving"}
              onClick={() => void handleRunUpdate(overview.ownership === "running_managed")}
            >
              <Download size={13} />
              更新到 v{updateCheck.latest_version}
            </button>
          </div>
        </div>
      );
    }

    if (updateCheck?.up_to_date) {
      const timeLabel = updateCheckedAt
        ? new Date(updateCheckedAt).toLocaleTimeString("zh-CN", {
            hour: "2-digit",
            minute: "2-digit",
            hour12: false,
          })
        : "";
      return (
        <div className="form-row">
          <div className="form-row-copy">
            <div className="form-label">官方 mgy 版本</div>
            <div className="form-desc">
              已是最新版本 v{updateCheck.current_version} · {formatInstallSourceLabel(installSource)}
              {timeLabel ? ` · ${timeLabel} 检查` : ""}
            </div>
          </div>
          <button
            className="btn btn-sm"
            disabled={checkingUpdate}
            onClick={() => onCheckUpdate(true)}
          >
            重新检查
          </button>
        </div>
      );
    }

    return (
      <div className="form-row">
        <div className="form-row-copy">
          <div className="form-label">官方 mgy 版本</div>
          <div className="form-desc">
            当前版本 v{overview.mgy_version || "未知"} · {formatInstallSourceLabel(installSource)}
          </div>
        </div>
        <button className="btn btn-sm" onClick={() => onCheckUpdate(true)}>
          检查更新
        </button>
      </div>
    );
  };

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

      {pendingRestart &&
        (overview?.gateway_online || overview?.control_endpoint_unavailable) && (
        <div className="banner banner-warn">
          <div className="banner-body">
            <div>
              <div className="banner-title">有尚未生效的修改</div>
              <div className="banner-desc">
                {overview.ownership === "running_managed"
                  ? "重启本地网关后，新版本或新配置会立即生效。"
                  : "当前网关由外部进程运行，请接管或手动重启外部 mgy 后生效。"}
              </div>
            </div>
          </div>
          {overview.ownership === "running_managed" && (
            <button
              className="btn btn-sm btn-primary"
              disabled={busy}
              onClick={onRestart}
            >
              <RefreshCw size={13} />
              重启网关
            </button>
          )}
        </div>
      )}

      <div className="section">
        <div className="section-header">
          <h2 className="section-title">桌面端与 mgy 程序</h2>
          {prefsSaveState !== "idle" && (
            <span
              className="section-hint"
              style={{ display: "inline-flex", alignItems: "center", gap: 4 }}
            >
              {prefsSaveState === "saving" ? (
                "正在保存…"
              ) : (
                <>
                  <Check size={13} style={{ color: "var(--ok)" }} />
                  已保存
                </>
              )}
            </span>
          )}
        </div>
        <div className="list-card">
          <div className="form-row">
            <div className="form-row-copy">
              <div className="form-label">开机自动启动并隐藏到托盘</div>
              <div className="form-desc">仅写入当前用户登录项，无需管理员权限</div>
            </div>
            <label className="toggle">
              <input
                type="checkbox"
                checked={autostart}
                onChange={(e) => void handleToggleAutostart(e.target.checked)}
              />
              <span className="toggle-track" />
            </label>
          </div>

          {prefs && (
            <>
              <div className="form-row">
                <div className="form-row-copy">
                  <div className="form-label">启动桌面端时自动拉起网关</div>
                  <div className="form-desc">打开软件后自动在后台启动受管网关</div>
                </div>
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

              <div className="form-row">
                <div className="form-row-copy">
                  <div className="form-label">mgy 程序路径</div>
                  <div className="form-desc">留空则自动探测同目录、PATH 与常见安装路径</div>
                </div>
                <input
                  className="input mono"
                  style={{ width: 270 }}
                  disabled={busy || applyingUpdate}
                  placeholder={overview?.mgy_path || "留空自动探测"}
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
            </>
          )}

          {renderUpdateRow()}
        </div>
      </div>

      <div className="section">
        <div className="section-header">
          <h2 className="section-title">网关常用配置（.env）</h2>
          {envSaveState !== "idle" && (
            <span
              className="section-hint"
              style={{ display: "inline-flex", alignItems: "center", gap: 4 }}
            >
              {envSaveState === "saving" ? (
                "正在保存…"
              ) : (
                <>
                  <Check size={13} style={{ color: "var(--ok)" }} />
                  已保存
                </>
              )}
            </span>
          )}
        </div>
        <div className="list-card">
          {!env ? (
            <div className="form-row" style={{ background: "var(--danger-soft)", flexWrap: "wrap" }}>
              <div className="form-row-copy">
                <div className="form-label">无法读取 .env 配置文件</div>
                <div className="form-desc">
                  {envLoadError || "配置文件编码或读取异常，为防止覆盖原有内容，已阻止编辑保存。"}
                </div>
              </div>
              <button className="btn btn-sm" onClick={() => void reloadEnv()}>
                重新读取
              </button>
            </div>
          ) : (
            <>
              <div className="form-row">
                <div className="form-row-copy" title="环境变量：MULTIGRAVITY_PORT">
                  <div className="form-label">监听端口</div>
                  <div className="form-desc">默认 58900</div>
                </div>
                <input
                  type="number"
                  min={1}
                  max={65535}
                  className="input mono"
                  style={{ width: 116, textAlign: "right" }}
                  value={portInput}
                  onChange={(e) => handlePortChange(e.target.value)}
                  onBlur={handlePortBlur}
                />
              </div>

          <div className="form-row">
            <div className="form-row-copy" title="环境变量：MULTIGRAVITY_HOST">
              <div className="form-label">监听地址</div>
              <div className="form-desc">留空监听全网卡，127.0.0.1 仅允许本机访问</div>
            </div>
            <input
              className="input mono"
              style={{ width: 200 }}
              placeholder="留空为全网卡"
              value={env.host}
              onChange={(e) => commitEnvPatch({ host: e.target.value }, 450)}
              onBlur={() => {
                if (envTimerRef.current !== null) {
                  commitEnvPatch({ host: envLatestRef.current?.host ?? env.host }, 0);
                }
              }}
            />
          </div>

          <div className="form-row">
            <div className="form-row-copy" title="环境变量：MULTIGRAVITY_ENABLE_IPV6">
              <div className="form-label">启用 IPv4 / IPv6 双栈监听</div>
              <div className="form-desc">同时接受 IPv4 与 IPv6 局域网连接</div>
            </div>
            <label className="toggle">
              <input
                type="checkbox"
                checked={env.enable_ipv6}
                onChange={(e) => commitEnvPatch({ enable_ipv6: e.target.checked })}
              />
              <span className="toggle-track" />
            </label>
          </div>

          <div className="form-row">
            <div className="form-row-copy" title="环境变量：MULTIGRAVITY_TRUST_LAN">
              <div className="form-label">信任局域网免配对访问</div>
              <div className="form-desc">建议保持关闭以确保连接安全</div>
            </div>
            <label className="toggle">
              <input
                type="checkbox"
                checked={env.trust_lan}
                onChange={(e) => commitEnvPatch({ trust_lan: e.target.checked })}
              />
              <span className="toggle-track" />
            </label>
          </div>

          <div className="form-row">
            <div className="form-row-copy" title="环境变量：MULTIGRAVITY_LOG_LEVEL">
              <div className="form-label">日志级别</div>
              <div className="form-desc">控制网关输出日志的详细程度</div>
            </div>
            <div className="seg-ctrl" role="group" aria-label="日志级别">
              {LOG_LEVELS.map((lv) => (
                <button
                  key={lv}
                  type="button"
                  className={`seg-opt ${env.log_level === lv ? "active" : ""}`}
                  onClick={() => commitEnvPatch({ log_level: lv })}
                >
                  {lv}
                </button>
              ))}
            </div>
          </div>

          <div className="form-row">
            <div className="form-row-copy" title="环境变量：QUOTA_ALERT_ENABLED">
              <div className="form-label">后台配额告警轮询</div>
              <div className="form-desc">配额将耗尽时向已配对设备推送提醒</div>
            </div>
            <label className="toggle">
              <input
                type="checkbox"
                checked={env.quota_alert_enabled}
                onChange={(e) =>
                  commitEnvPatch({ quota_alert_enabled: e.target.checked })
                }
              />
              <span className="toggle-track" />
            </label>
          </div>

          <div className="form-row">
            <div className="form-row-copy" title="环境变量：APNS_ENABLED / LIVE_ACTIVITY_PUSH_ENABLED">
              <div className="form-label">iOS 推送与灵动岛</div>
              <div className="form-desc">开启远程通知及锁屏实时进度更新</div>
            </div>
            <div style={{ display: "flex", alignItems: "center", gap: 18 }}>
              <label style={{ display: "inline-flex", alignItems: "center", gap: 8 }}>
                <span className="toggle">
                  <input
                    type="checkbox"
                    checked={env.apns_enabled}
                    onChange={(e) =>
                      commitEnvPatch({ apns_enabled: e.target.checked })
                    }
                  />
                  <span className="toggle-track" />
                </span>
                <span style={{ fontSize: 12.5 }}>APNs</span>
              </label>
              <label style={{ display: "inline-flex", alignItems: "center", gap: 8 }}>
                <span className="toggle">
                  <input
                    type="checkbox"
                    checked={env.live_activity_push_enabled}
                    onChange={(e) =>
                      commitEnvPatch({
                        live_activity_push_enabled: e.target.checked,
                      })
                    }
                  />
                  <span className="toggle-track" />
                </span>
                <span style={{ fontSize: 12.5 }}>灵动岛</span>
              </label>
            </div>
          </div>
            </>
          )}
        </div>
      </div>
    </div>
  );
}
