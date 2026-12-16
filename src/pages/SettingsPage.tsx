import { useCallback, useEffect, useRef, useState } from "react";
import { Check, Copy, Download, Loader2, RefreshCw } from "lucide-react";
import { desktopApi } from "../lib/api";
import type { SettingsQueueSnapshot, SettingsSaveQueue } from "../lib/settingsQueue";
import type {
  AppPreferences,
  DesktopUpdateApplyView,
  DesktopUpdateCheckView,
  DownloadProgressPayload,
  EnvSettings,
  EnvSettingsPatch,
  GatewayOverview,
  MgyInstallView,
  ProxyMode,
  UpdateApplyView,
  UpdateCheckView,
} from "../lib/types";

interface Props {
  overview: GatewayOverview | null;
  busy: boolean;
  installingMgy: boolean;
  updatingMgy: boolean;
  applyingDesktopUpdate: boolean;
  mgyDownloadProgress: DownloadProgressPayload | null;
  desktopDownloadProgress: DownloadProgressPayload | null;
  settingsQueue: SettingsSaveQueue;
  appVersion: string;
  desktopUpdate: DesktopUpdateCheckView | null;
  checkingDesktopUpdate: boolean;
  desktopUpdateError: string | null;
  desktopUpdateApply: DesktopUpdateApplyView | null;
  updateCheck: UpdateCheckView | null;
  updateCheckedAt: number;
  checkingUpdate: boolean;
  updateCheckError: string | null;
  autoCheckNonce: number;
  pendingRestart: boolean;
  onCheckDesktopUpdate: (force: boolean) => void;
  onApplyDesktopUpdate: () => Promise<DesktopUpdateApplyView>;
  onInstallMgy: () => Promise<MgyInstallView>;
  onCheckUpdate: (force: boolean) => void;
  onApplyUpdate: () => Promise<UpdateApplyView>;
  onClearUpdateCache: () => void;
  onRegisterEnvSync: (cb: ((saved: EnvSettings) => void) | null) => void;
  onRegisterPrefsSync: (cb: ((saved: AppPreferences, isLatest: boolean) => void) | null) => void;
  onRestart: () => void;
}

const LOG_LEVELS = ["debug", "info", "warn", "error"] as const;
const PROXY_MODES: ReadonlyArray<{ value: ProxyMode; label: string }> = [
  { value: "direct", label: "直连" },
  { value: "system", label: "系统代理" },
  { value: "custom", label: "自定义代理" },
];

function applyEnvOverlay(
  base: EnvSettings,
  patch: EnvSettingsPatch | null,
): EnvSettings {
  if (!patch) return base;
  const merged: EnvSettings = { ...base };
  if (patch.port != null) merged.port = patch.port;
  if (patch.host != null) merged.host = patch.host;
  if (patch.enable_ipv6 != null) merged.enable_ipv6 = patch.enable_ipv6;
  if (patch.trust_lan != null) merged.trust_lan = patch.trust_lan;
  if (patch.log_level != null) merged.log_level = patch.log_level;
  if (patch.quota_alert_enabled != null) {
    merged.quota_alert_enabled = patch.quota_alert_enabled;
  }
  if (patch.apns_enabled != null) {
    merged.apns_enabled = patch.apns_enabled;
  }
  if (patch.live_activity_push_enabled != null) {
    merged.live_activity_push_enabled = patch.live_activity_push_enabled;
  }
  if (!merged.apns_enabled) {
    merged.live_activity_push_enabled = false;
  }
  return merged;
}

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

function formatDesktopInstallModeLabel(mode: string): string {
  switch (mode) {
    case "windows_installer":
      return "Windows 安装版";
    case "windows_portable":
      return "Windows 便携版";
    case "macos_bundle":
      return "macOS";
    case "linux_source":
      return "Linux";
    case "dev":
      return "开发构建";
    default:
      return mode || "未知";
  }
}

function formatDownloadStatusLine(
  progress: DownloadProgressPayload | null,
  subject: string,
): string {
  if (!progress) return `正在下载并校验${subject}…`;
  if (progress.phase === "fetching_meta") return `正在查询${subject}最新版本信息…`;
  if (progress.phase === "verifying") return `正在校验${subject} SHA-256…`;
  if (progress.phase === "extracting") return `正在解压并验证${subject}…`;
  const mb = (progress.downloaded_bytes / (1024 * 1024)).toFixed(1);
  if (progress.total_bytes && progress.total_bytes > 0) {
    const totalMb = (progress.total_bytes / (1024 * 1024)).toFixed(1);
    const pct = Math.min(100, Math.round((progress.downloaded_bytes / progress.total_bytes) * 100));
    return `正在下载${subject}（${mb} / ${totalMb} MB · ${pct}%）…`;
  }
  return `正在下载${subject}（${mb} MB）…`;
}

export function SettingsPage({
  overview,
  busy,
  installingMgy,
  updatingMgy,
  applyingDesktopUpdate,
  mgyDownloadProgress,
  desktopDownloadProgress,
  settingsQueue,
  appVersion,
  desktopUpdate,
  checkingDesktopUpdate,
  desktopUpdateError,
  desktopUpdateApply,
  updateCheck,
  updateCheckedAt,
  checkingUpdate,
  updateCheckError,
  autoCheckNonce,
  pendingRestart,
  onCheckDesktopUpdate,
  onApplyDesktopUpdate,
  onInstallMgy,
  onCheckUpdate,
  onApplyUpdate,
  onClearUpdateCache,
  onRegisterEnvSync,
  onRegisterPrefsSync,
  onRestart,
}: Props) {
  const [env, setEnv] = useState<EnvSettings | null>(null);
  const [envLoadError, setEnvLoadError] = useState<string | null>(null);
  const [prefsLoadError, setPrefsLoadError] = useState<string | null>(null);
  const [stagedHydrated, setStagedHydrated] = useState(false);
  const [hydrateError, setHydrateError] = useState<string | null>(null);
  const [reloadingAfterDiscard, setReloadingAfterDiscard] = useState(false);
  const [portInput, setPortInput] = useState<string>("58900");
  const [prefs, setPrefs] = useState<AppPreferences | null>(null);
  const [prefsLoaded, setPrefsLoaded] = useState(false);
  const [autostart, setAutostart] = useState(false);
  const [queueState, setQueueState] = useState<SettingsQueueSnapshot>(() =>
    settingsQueue.getSnapshot(),
  );
  const [error, setError] = useState<string | null>(null);
  const [applyingUpdate, setApplyingUpdate] = useState(false);
  const [applyOutcome, setApplyOutcome] = useState<{
    targetPath: string;
    expectedVersion: string;
    view: UpdateApplyView;
  } | null>(null);
  const [copiedCmd, setCopiedCmd] = useState(false);

  const envLatestRef = useRef<EnvSettings | null>(null);
  const lastSavedPortRef = useRef<number>(58900);
  const portEditingRef = useRef<boolean>(false);
  const portRollbackTargetRef = useRef<number | null>(null);
  const stagedHydratedRef = useRef<boolean>(false);
  const reloadingAfterDiscardRef = useRef<boolean>(false);
  const reloadAfterDiscardCountRef = useRef<number>(0);
  const lastDiscardSeqRef = useRef<number>(settingsQueue.getSnapshot().discardCompletedSeq);
  const loadSeqRef = useRef<number>(0);
  const prefsLatestRef = useRef<AppPreferences | null>(null);
  const lastSavedCustomProxyRef = useRef<string | null>(null);
  const prevCustomPathRef = useRef<string | null>(null);
  const overviewPathRef = useRef<string>("");
  const overviewVersionRef = useRef<string>("");
  const onCheckUpdateRef = useRef(onCheckUpdate);
  onCheckUpdateRef.current = onCheckUpdate;
  overviewPathRef.current = overview?.mgy_path ?? "";
  overviewVersionRef.current = overview?.mgy_version ?? "";

  useEffect(() => {
    setQueueState(settingsQueue.getSnapshot());
    return settingsQueue.subscribe(() => {
      setQueueState(settingsQueue.getSnapshot());
    });
  }, [settingsQueue]);

  useEffect(() => {
    onRegisterEnvSync((saved) => {
      lastSavedPortRef.current = saved.port;
      const unsaved = settingsQueue.getUnsavedEnvPatch();
      if (
        portRollbackTargetRef.current !== null &&
        saved.port === portRollbackTargetRef.current &&
        unsaved?.port == null
      ) {
        portRollbackTargetRef.current = null;
      }
      const reconciled = applyEnvOverlay(saved, unsaved);
      envLatestRef.current = reconciled;
      setEnv(reconciled);
      if (
        !portEditingRef.current &&
        !settingsQueue.hasDebouncedPort() &&
        unsaved?.port == null &&
        portRollbackTargetRef.current === null
      ) {
        setPortInput(String(reconciled.port));
      }
    });
    onRegisterPrefsSync((saved, isLatest) => {
      lastSavedCustomProxyRef.current = saved.custom_proxy_url ?? null;
      if (isLatest) {
        setPrefs(saved);
        prefsLatestRef.current = saved;
      }
    });
    return () => {
      onRegisterEnvSync(null);
      onRegisterPrefsSync(null);
    };
  }, [onRegisterEnvSync, onRegisterPrefsSync, settingsQueue]);

  const reloadEnv = useCallback(async () => {
    setEnvLoadError(null);
    const startEnvRev = settingsQueue.getEnvPersistRev();
    try {
      await settingsQueue.ensureHydrated().catch(() => {});
      const diskEnv = await desktopApi.getEnvSettings();
      if (
        settingsQueue.getEnvPersistRev() !== startEnvRev &&
        envLatestRef.current !== null
      ) {
        return;
      }
      const effectiveEnv = applyEnvOverlay(diskEnv, settingsQueue.getUnsavedEnvPatch());
      setEnv(effectiveEnv);
      envLatestRef.current = effectiveEnv;
      lastSavedPortRef.current = diskEnv.port;
      portRollbackTargetRef.current = null;
      setPortInput(String(effectiveEnv.port));
    } catch (err) {
      setEnv(null);
      envLatestRef.current = null;
      setPortInput("");
      portRollbackTargetRef.current = null;
      setEnvLoadError(String(err));
    }
  }, [settingsQueue]);

  const loadAllSettings = useCallback(async () => {
    const myLoadSeq = ++loadSeqRef.current;
    // 若跨页签期间有放弃草稿仍在进行，必须等待其完成后再读取磁盘状态，避免重挂载页面重载并复活已放弃草稿
    await settingsQueue.waitForDiscardIdle();
    if (loadSeqRef.current !== myLoadSeq) return;

    // 读盘前捕获持久化版本号；若读盘期间有较新保存完成，丢弃过期旧快照避免覆盖新值
    const startEnvRev = settingsQueue.getEnvPersistRev();
    const startPrefsRev = settingsQueue.getPrefsPersistRev();

    const [envRes, prefsRes, autoRes, hydrateRes] = await Promise.allSettled([
      desktopApi.getEnvSettings(),
      desktopApi.getAppPreferences(),
      desktopApi.getAutostartEnabled(),
      settingsQueue.ensureHydrated(),
    ]);
    if (loadSeqRef.current !== myLoadSeq) return;

    const hydratedOk = hydrateRes.status === "fulfilled";
    stagedHydratedRef.current = hydratedOk;
    setStagedHydrated(hydratedOk);
    setHydrateError(
      hydratedOk ? null : String(hydrateRes.reason ?? "无法读取未保存草稿状态"),
    );

    let needRetryEnv = false;
    if (envRes.status === "fulfilled") {
      if (settingsQueue.getEnvPersistRev() === startEnvRev) {
        const effectiveEnv = applyEnvOverlay(
          envRes.value,
          settingsQueue.getUnsavedEnvPatch(),
        );
        setEnv(effectiveEnv);
        envLatestRef.current = effectiveEnv;
        lastSavedPortRef.current = envRes.value.port;
        portRollbackTargetRef.current = null;
        setPortInput(String(effectiveEnv.port));
        setEnvLoadError(null);
      } else if (envLatestRef.current === null) {
        needRetryEnv = true;
      }
    } else {
      // 读盘失败（含放弃草稿后重载失败）必须清空旧表单状态，防止用户继续编辑并重新保存已放弃值
      setEnv(null);
      envLatestRef.current = null;
      setPortInput("");
      portRollbackTargetRef.current = null;
      setEnvLoadError(String(envRes.reason));
    }

    let needRetryPrefs = false;
    if (prefsRes.status === "fulfilled") {
      if (settingsQueue.getPrefsPersistRev() === startPrefsRev) {
        lastSavedCustomProxyRef.current = prefsRes.value.custom_proxy_url ?? null;
        const effectivePrefs = settingsQueue.getUnsavedPrefs() ?? prefsRes.value;
        setPrefs(effectivePrefs);
        prefsLatestRef.current = effectivePrefs;
        setPrefsLoadError(null);
      } else if (prefsLatestRef.current === null) {
        needRetryPrefs = true;
      }
    } else {
      setPrefs(null);
      prefsLatestRef.current = null;
      setPrefsLoadError(String(prefsRes.reason));
    }
    if (autoRes.status === "fulfilled") {
      setAutostart(autoRes.value);
    }
    const snap = settingsQueue.getSnapshot();
    lastDiscardSeqRef.current = snap.discardCompletedSeq;
    setQueueState(snap);
    setPrefsLoaded(true);

    if (needRetryEnv || needRetryPrefs) {
      void loadAllSettings();
    }
  }, [settingsQueue]);

  useEffect(() => {
    void loadAllSettings();
    return () => {
      loadSeqRef.current += 1;
      // 切页时把防抖草稿立即交由应用级串行队列落盘，不绕过队列也不解除窗口关闭落盘保护
      settingsQueue.flushDebouncedToQueue();
    };
  }, [loadAllSettings, settingsQueue]);

  // 若挂在应用级队列中的放弃操作在本页签存活期间完成（含跨页签切回后完成），自动重载干净的磁盘快照
  useEffect(() => {
    if (
      !queueState.discarding &&
      queueState.discardCompletedSeq !== lastDiscardSeqRef.current
    ) {
      lastDiscardSeqRef.current = queueState.discardCompletedSeq;
      reloadAfterDiscardCountRef.current += 1;
      reloadingAfterDiscardRef.current = true;
      setReloadingAfterDiscard(true);
      void loadAllSettings().finally(() => {
        reloadAfterDiscardCountRef.current = Math.max(
          0,
          reloadAfterDiscardCountRef.current - 1,
        );
        if (reloadAfterDiscardCountRef.current === 0) {
          reloadingAfterDiscardRef.current = false;
          setReloadingAfterDiscard(false);
        }
      });
    }
  }, [queueState.discarding, queueState.discardCompletedSeq, loadAllSettings]);

  const supportsUpdateV1 = Boolean(
    overview?.mgy_found && overview?.capabilities.includes("update.v1"),
  );

  const triggerCheckUpdate = useCallback(
    (force: boolean) => {
      setApplyOutcome(null);
      onCheckUpdateRef.current(force);
    },
    [],
  );

  useEffect(() => {
    if (supportsUpdateV1 && !busy) {
      if (autoCheckNonce > 0) {
        setApplyOutcome(null);
      }
      onCheckUpdateRef.current(autoCheckNonce > 0);
    }
  }, [supportsUpdateV1, autoCheckNonce, busy]);

  useEffect(() => {
    if (!prefsLoaded) return;
    const customPath = prefs?.mgy_path ?? "";
    if (prevCustomPathRef.current !== null && prevCustomPathRef.current !== customPath) {
      setApplyOutcome(null);
      onClearUpdateCache();
    }
    prevCustomPathRef.current = customPath;
  }, [prefsLoaded, prefs?.mgy_path, onClearUpdateCache]);

  // 实际解析的 mgy 路径或版本不再匹配旧更新结果时，立即失效旧更新状态
  useEffect(() => {
    const resolvedPath = overview?.mgy_path ?? "";
    const resolvedVersion = overview?.mgy_version ?? "";
    setApplyOutcome((prev) => {
      if (!prev) return null;
      if (prev.targetPath !== resolvedPath) return null;
      if (prev.expectedVersion && resolvedVersion && prev.expectedVersion !== resolvedVersion) {
        return null;
      }
      return prev;
    });
  }, [overview?.mgy_path, overview?.mgy_version]);

  const isEditingLockedNow = useCallback(
    () =>
      !stagedHydratedRef.current ||
      settingsQueue.isDiscarding() ||
      reloadingAfterDiscardRef.current ||
      settingsQueue.isFrozenForQuit(),
    [settingsQueue],
  );

  const commitEnvPatch = useCallback(
    (patch: EnvSettingsPatch, debounceMs = 0) => {
      if (!envLatestRef.current || isEditingLockedNow()) {
        return;
      }
      const next: EnvSettings = { ...envLatestRef.current, ...patch };
      setEnv(next);
      envLatestRef.current = next;
      settingsQueue.scheduleEnvPatch(patch, debounceMs);
    },
    [settingsQueue, isEditingLockedNow],
  );

  const commitPrefs = useCallback(
    (next: AppPreferences, debounceMs = 0) => {
      if (isEditingLockedNow()) {
        return;
      }
      setPrefs(next);
      prefsLatestRef.current = next;
      settingsQueue.schedulePrefs(next, debounceMs);
    },
    [settingsQueue, isEditingLockedNow],
  );

  const handleToggleAutostart = async (next: boolean) => {
    if (isEditingLockedNow()) {
      return;
    }
    setError(null);
    try {
      const actual = await desktopApi.setAutostartEnabled(next);
      setAutostart(actual);
    } catch (e) {
      setError(String(e));
    }
  };

  const handlePortChange = (raw: string) => {
    if (!env || isEditingLockedNow()) {
      return;
    }
    portEditingRef.current = true;
    setPortInput(raw);
    const trimmed = raw.trim();
    const parsed = Number(trimmed);
    if (trimmed !== "" && Number.isInteger(parsed) && parsed >= 1 && parsed <= 65535) {
      portRollbackTargetRef.current = null;
      const next = { ...(envLatestRef.current ?? env), port: parsed };
      setEnv(next);
      envLatestRef.current = next;
      settingsQueue.schedulePort(parsed, 450);
    } else {
      // 首次检测到非法输入时锁定回滚目标端口，直到补偿保存完成或用户输入新的合法端口，避免中间在途端口覆盖回滚目标
      if (portRollbackTargetRef.current === null) {
        portRollbackTargetRef.current = lastSavedPortRef.current;
      }
      const safePort = portRollbackTargetRef.current;
      settingsQueue.reconcileRevertedPort(safePort, lastSavedPortRef.current);
      const reverted = { ...(envLatestRef.current ?? env), port: safePort };
      setEnv(reverted);
      envLatestRef.current = reverted;
    }
  };

  const handlePortBlur = () => {
    portEditingRef.current = false;
    if (!env || isEditingLockedNow()) {
      return;
    }
    const hadPortTimer = settingsQueue.hasDebouncedPort();
    const trimmed = portInput.trim();
    const parsed = Number(trimmed);
    if (trimmed !== "" && Number.isInteger(parsed) && parsed >= 1 && parsed <= 65535) {
      portRollbackTargetRef.current = null;
      const failedPort = settingsQueue.getFailedEnvPatch()?.port;
      const unsavedPort = settingsQueue.getUnsavedEnvPatch()?.port;
      // 失焦仅冲刷真正处于防抖中的改动或尚未入队的新端口；已保存失败的端口由“重试保存 / 放弃未保存更改”显式控制，防止点击放弃时 blur 抢先重放保存
      if (
        hadPortTimer ||
        (parsed !== lastSavedPortRef.current &&
          failedPort !== parsed &&
          unsavedPort !== parsed)
      ) {
        const next = { ...(envLatestRef.current ?? env), port: parsed };
        setEnv(next);
        envLatestRef.current = next;
        settingsQueue.schedulePort(parsed, 0);
      }
      setPortInput(String(parsed));
    } else {
      const safePort = portRollbackTargetRef.current ?? lastSavedPortRef.current;
      portRollbackTargetRef.current = safePort;
      settingsQueue.reconcileRevertedPort(safePort, lastSavedPortRef.current);
      const reverted = { ...(envLatestRef.current ?? env), port: safePort };
      setEnv(reverted);
      envLatestRef.current = reverted;
      setPortInput(String(safePort));
    }
  };

  const handleRunUpdate = async () => {
    const startPath = overviewPathRef.current;
    const startVersion = overviewVersionRef.current;
    setApplyingUpdate(true);
    setError(null);
    try {
      const res = await onApplyUpdate();
      if (overviewPathRef.current === startPath) {
        const expectedVersion = res.updated
          ? res.latest_version || overviewVersionRef.current
          : res.current_version || startVersion;
        setApplyOutcome({
          targetPath: startPath,
          expectedVersion,
          view: res,
        });
      }
    } catch (e) {
      if (overviewPathRef.current === startPath) {
        setError(String(e));
      }
    } finally {
      setApplyingUpdate(false);
    }
  };

  const handleDiscardFailedDrafts = async () => {
    setError(null);
    reloadAfterDiscardCountRef.current += 1;
    reloadingAfterDiscardRef.current = true;
    setReloadingAfterDiscard(true);
    try {
      try {
        await settingsQueue.discardFailedDrafts();
      } catch (e) {
        setError(`放弃未保存更改失败：${String(e)}`);
        return;
      }
      lastDiscardSeqRef.current = settingsQueue.getSnapshot().discardCompletedSeq;
      await loadAllSettings();
    } finally {
      reloadAfterDiscardCountRef.current = Math.max(
        0,
        reloadAfterDiscardCountRef.current - 1,
      );
      if (reloadAfterDiscardCountRef.current === 0) {
        reloadingAfterDiscardRef.current = false;
        setReloadingAfterDiscard(false);
      }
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

  const currentResolvedPath = overview?.mgy_path ?? "";
  const currentResolvedVersion = overview?.mgy_version ?? "";
  const applyResult =
    applyOutcome &&
    applyOutcome.targetPath === currentResolvedPath &&
    (!applyOutcome.expectedVersion ||
      !currentResolvedVersion ||
      applyOutcome.expectedVersion === currentResolvedVersion)
      ? applyOutcome.view
      : null;
  const prefsBusy = queueState.prefsSaveState === "saving";
  const effectiveApplyingUpdate = applyingUpdate || updatingMgy;
  const customProxyMissing =
    (prefs?.proxy_mode || "system") === "custom" && !(prefs?.custom_proxy_url ?? "").trim();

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

    if (!overview) {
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
            <span>正在检测本机官方 mgy 状态…</span>
          </div>
        </div>
      );
    }

    if (!overview.mgy_found) {
      return (
        <div className="form-row" style={{ flexWrap: "wrap" }}>
          <div className="form-row-copy">
            <div className="form-label">官方 mgy 版本</div>
            <div className="form-desc">
              {installingMgy
                ? formatDownloadStatusLine(mgyDownloadProgress, "官方 mgy")
                : "未检测到本机 mgy，可直接一键下载或手动指定路径"}
            </div>
          </div>
          <div style={{ display: "flex", alignItems: "center", gap: 10 }}>
            <button
              className="btn-link"
              disabled={installingMgy}
              onClick={() => desktopApi.openExternalUrl(releaseUrl)}
            >
              手动下载
            </button>
            <button
              className="btn btn-sm btn-primary"
              disabled={busy || prefsBusy || editLocked}
              onClick={() => void onInstallMgy().catch(() => {})}
            >
              {installingMgy ? (
                <Loader2 size={13} className="spin" />
              ) : (
                <Download size={13} />
              )}
              {installingMgy ? "下载中…" : "一键下载官方 mgy"}
            </button>
          </div>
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

    if (effectiveApplyingUpdate) {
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
            <div className="form-label">程序正在被占用，需要先停止占用进程才能替换</div>
            <div className="form-desc">
              {overview.ownership === "running_managed"
                ? "点击右侧按钮将由后端自动停止受管网关、完成更新并重新启动。"
                : overview.ownership === "stopped"
                  ? "网关已停止，可点击右侧按钮重新尝试替换更新。"
                  : "当前为外部实例占用，请先停止外部 mgy 进程后再重试。"}
            </div>
          </div>
          {(overview.ownership === "running_managed" || overview.ownership === "stopped") && (
            <button
              className="btn btn-sm btn-primary"
              disabled={busy || prefsBusy}
              onClick={() => void handleRunUpdate()}
            >
              {overview.ownership === "running_managed" ? "停止网关并更新" : "重试更新"}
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

    if (applyResult?.error_code === "check_invalidated") {
      return (
        <div className="form-row" style={{ background: "var(--warn-soft)", flexWrap: "wrap" }}>
          <span style={{ fontSize: 12.5, flex: 1 }}>{applyResult.message}</span>
          <button
            className="btn btn-sm btn-primary"
            disabled={checkingUpdate || busy}
            onClick={() => triggerCheckUpdate(true)}
          >
            重新检查更新
          </button>
        </div>
      );
    }

    if (applyResult && !applyResult.up_to_date && applyResult.error_code !== "package_managed") {
      return (
        <div className="form-row" style={{ background: "var(--danger-soft)", flexWrap: "wrap" }}>
          <span style={{ fontSize: 12.5, flex: 1 }}>{applyResult.message}</span>
          <button
            className="btn btn-sm"
            disabled={busy || prefsBusy}
            onClick={() => void handleRunUpdate()}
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
          <button className="btn btn-sm" onClick={() => triggerCheckUpdate(true)}>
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
              disabled={busy || prefsBusy}
              onClick={() => void handleRunUpdate()}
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
            onClick={() => triggerCheckUpdate(true)}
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
        <button className="btn btn-sm" onClick={() => triggerCheckUpdate(true)}>
          检查更新
        </button>
      </div>
    );
  };

  const combinedError = error || queueState.prefsError || queueState.envError;
  const discardingBusy = queueState.discarding || reloadingAfterDiscard;
  const editLocked =
    !stagedHydrated ||
    discardingBusy ||
    queueState.frozenForQuit ||
    installingMgy ||
    updatingMgy ||
    applyingDesktopUpdate;

  const renderDesktopUpdateRow = () => {
    const releaseUrl =
      desktopUpdate?.release_url ||
      "https://github.com/HelloWorldGitHub114/multigravity-desktop/releases/latest";

    if (applyingDesktopUpdate) {
      return (
        <div className="form-row">
          <div style={{ display: "flex", alignItems: "center", gap: 8, fontSize: 12.5 }}>
            <Loader2 size={14} className="spin" style={{ color: "var(--accent)" }} />
            <span>{formatDownloadStatusLine(desktopDownloadProgress, "桌面端更新包")}</span>
          </div>
        </div>
      );
    }

    if (desktopUpdateApply?.started) {
      return (
        <div className="form-row" style={{ background: "var(--ok-soft)" }}>
          <div style={{ display: "flex", alignItems: "center", gap: 7, fontSize: 12.5 }}>
            <Check size={14} style={{ color: "var(--ok)", flexShrink: 0 }} />
            <span>{desktopUpdateApply.message}</span>
          </div>
        </div>
      );
    }

    if (desktopUpdateApply && !desktopUpdateApply.started) {
      const isInvalidated = desktopUpdateApply.error_code === "check_invalidated";
      return (
        <div
          className="form-row"
          style={{
            background: isInvalidated ? "var(--warn-soft)" : "var(--danger-soft)",
            flexWrap: "wrap",
          }}
        >
          <span style={{ fontSize: 12.5, flex: 1 }}>{desktopUpdateApply.message}</span>
          <button
            className="btn btn-sm"
            disabled={checkingDesktopUpdate || busy}
            onClick={() => onCheckDesktopUpdate(true)}
          >
            重新检查
          </button>
        </div>
      );
    }

    if (checkingDesktopUpdate) {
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
            <span>正在检查桌面端更新…</span>
          </div>
        </div>
      );
    }

    if (desktopUpdateError) {
      return (
        <div className="form-row" style={{ background: "var(--danger-soft)", flexWrap: "wrap" }}>
          <span style={{ fontSize: 12.5, flex: 1 }}>
            检查桌面端更新失败：{desktopUpdateError}
          </span>
          <button
            className="btn btn-sm"
            onClick={() => onCheckDesktopUpdate(true)}
          >
            重试
          </button>
        </div>
      );
    }

    if (desktopUpdate?.update_available) {
      const modeLabel = formatDesktopInstallModeLabel(desktopUpdate.install_mode);
      const applyBtnText =
        desktopUpdate.install_mode === "windows_installer"
          ? `下载并安装 v${desktopUpdate.latest_version}`
          : `一键更新到 v${desktopUpdate.latest_version}`;
      return (
        <div className="kv-row" style={{ display: "block" }}>
          <div
            style={{
              display: "flex",
              alignItems: "center",
              justifyContent: "space-between",
              gap: 10,
              flexWrap: "wrap",
            }}
          >
            <div className="form-row-copy">
              <div className="form-label">
                发现桌面端新版本 v{desktopUpdate.latest_version}
              </div>
              <div className="form-desc">
                当前版本 v{desktopUpdate.current_version} · {modeLabel}
              </div>
            </div>
            <div style={{ display: "flex", alignItems: "center", gap: 10 }}>
              <button
                className="btn-link"
                onClick={() => desktopApi.openExternalUrl(releaseUrl)}
              >
                更新说明
              </button>
              {desktopUpdate.can_self_update ? (
                <button
                  className="btn btn-sm btn-primary"
                  disabled={busy || prefsBusy || editLocked}
                  onClick={() => void onApplyDesktopUpdate().catch(() => {})}
                >
                  <Download size={13} />
                  {applyBtnText}
                </button>
              ) : (
                <button
                  className="btn btn-sm btn-primary"
                  onClick={() => desktopApi.openExternalUrl(releaseUrl)}
                >
                  <Download size={13} />
                  前往下载
                </button>
              )}
            </div>
          </div>
          {desktopUpdate.release_notes && (
            <div
              className="form-desc"
              style={{
                marginTop: 8,
                whiteSpace: "pre-wrap",
                lineHeight: 1.5,
                maxHeight: 96,
                overflowY: "auto",
              }}
            >
              {desktopUpdate.release_notes}
            </div>
          )}
        </div>
      );
    }

    if (desktopUpdate?.up_to_date) {
      const timeLabel = desktopUpdate.checked_at_ms
        ? new Date(desktopUpdate.checked_at_ms).toLocaleTimeString("zh-CN", {
            hour: "2-digit",
            minute: "2-digit",
            hour12: false,
          })
        : "";
      return (
        <div className="form-row">
          <div className="form-row-copy">
            <div className="form-label">桌面端版本</div>
            <div className="form-desc">
              已是最新版本 v{desktopUpdate.current_version} ·{" "}
              {formatDesktopInstallModeLabel(desktopUpdate.install_mode)}
              {timeLabel ? ` · ${timeLabel} 检查` : ""}
            </div>
          </div>
          <button
            className="btn btn-sm"
            disabled={checkingDesktopUpdate}
            onClick={() => onCheckDesktopUpdate(true)}
          >
            重新检查
          </button>
        </div>
      );
    }

    return (
      <div className="form-row">
        <div className="form-row-copy">
          <div className="form-label">桌面端版本</div>
          <div className="form-desc">当前版本 v{appVersion}</div>
        </div>
        <button
          className="btn btn-sm"
          disabled={checkingDesktopUpdate}
          onClick={() => onCheckDesktopUpdate(true)}
        >
          检查更新
        </button>
      </div>
    );
  };

  return (
    <div>
      {!stagedHydrated && hydrateError && (
        <div className="banner banner-warn">
          <div className="banner-body">
            <div>
              <div className="banner-title">尚未读取未保存草稿状态，已暂时锁定设置编辑</div>
              <div className="banner-desc">{hydrateError}</div>
            </div>
          </div>
          <button className="btn btn-sm" onClick={() => void loadAllSettings()}>
            重试读取
          </button>
        </div>
      )}

      {combinedError && (
        <div className="banner banner-danger">
          <div className="banner-body">
            <div>
              <div className="banner-title">操作失败</div>
              <div className="banner-desc">{combinedError}</div>
            </div>
          </div>
          {(queueState.hasFailedEnv || queueState.hasFailedPrefs) && (
            <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
              <button
                className="btn btn-sm btn-ghost"
                disabled={
                  discardingBusy ||
                  queueState.frozenForQuit ||
                  installingMgy ||
                  applyingDesktopUpdate
                }
                onClick={() => void handleDiscardFailedDrafts()}
              >
                {discardingBusy ? "正在放弃…" : "放弃未保存更改"}
              </button>
              <button
                className="btn btn-sm"
                disabled={
                  discardingBusy ||
                  queueState.frozenForQuit ||
                  installingMgy ||
                  applyingDesktopUpdate
                }
                onClick={() => {
                  if (queueState.hasFailedPrefs) {
                    void settingsQueue.retryPrefsSave().catch(() => {});
                  }
                  if (queueState.hasFailedEnv) {
                    void settingsQueue.retryEnvSave().catch(() => {});
                  }
                }}
              >
                重试保存
              </button>
            </div>
          )}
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
          {queueState.prefsSaveState !== "idle" && (
            <span
              className="section-hint"
              style={{ display: "inline-flex", alignItems: "center", gap: 4 }}
            >
              {queueState.prefsSaveState === "saving" ? (
                "正在保存…"
              ) : queueState.prefsSaveState === "error" ? (
                "保存失败（待重试）"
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
                disabled={editLocked}
                checked={autostart}
                onChange={(e) => void handleToggleAutostart(e.target.checked)}
              />
              <span className="toggle-track" />
            </label>
          </div>

          {!prefs && prefsLoadError && (
            <div className="form-row" style={{ background: "var(--danger-soft)", flexWrap: "wrap" }}>
              <div className="form-row-copy">
                <div className="form-label">无法读取桌面端偏好配置</div>
                <div className="form-desc">{prefsLoadError}</div>
              </div>
              <button className="btn btn-sm" onClick={() => void loadAllSettings()}>
                重新读取
              </button>
            </div>
          )}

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
                    disabled={editLocked}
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
                  disabled={busy || effectiveApplyingUpdate || installingMgy || editLocked}
                  placeholder={overview?.mgy_path || "留空自动探测"}
                  value={prefs.mgy_path ?? ""}
                  onChange={(e) =>
                    commitPrefs(
                      { ...(prefsLatestRef.current ?? prefs), mgy_path: e.target.value || null },
                      500,
                    )
                  }
                  onBlur={() => {
                    if (settingsQueue.hasDebouncedPrefs() && prefsLatestRef.current) {
                      commitPrefs(prefsLatestRef.current, 0);
                    }
                  }}
                />
              </div>

              <div className="form-row">
                <div className="form-row-copy">
                  <div className="form-label">网络代理</div>
                  <div className="form-desc">
                    用于桌面端更新与一键下载官方 mgy（自定义与系统代理同步透传给 mgy 更新）
                  </div>
                </div>
                <div className="seg-ctrl" role="group" aria-label="网络代理">
                  {PROXY_MODES.map((opt) => {
                    const activeMode = prefs.proxy_mode || "system";
                    return (
                      <button
                        key={opt.value}
                        type="button"
                        disabled={busy || effectiveApplyingUpdate || installingMgy || editLocked}
                        className={`seg-opt ${activeMode === opt.value ? "active" : ""}`}
                        onClick={() => {
                          const cur = prefsLatestRef.current ?? prefs;
                          const nextPrefs: AppPreferences = {
                            ...cur,
                            proxy_mode: opt.value,
                          };
                          // 切离自定义代理模式时，若代理地址尚未保存成功或处于失败态，自动还原为上次已保存的有效地址，防止隐藏的非法输入阻断后续保存
                          if (
                            opt.value !== "custom" &&
                            (queueState.hasFailedPrefs ||
                              (cur.custom_proxy_url ?? null) !== lastSavedCustomProxyRef.current)
                          ) {
                            nextPrefs.custom_proxy_url = lastSavedCustomProxyRef.current;
                          }
                          commitPrefs(nextPrefs);
                        }}
                      >
                        {opt.label}
                      </button>
                    );
                  })}
                </div>
              </div>

              {(prefs.proxy_mode || "system") === "custom" && (
                <div className="form-row">
                  <div className="form-row-copy">
                    <div className="form-label">自定义代理地址</div>
                    <div
                      className="form-desc"
                      style={customProxyMissing ? { color: "var(--warn)" } : undefined}
                    >
                      {customProxyMissing
                        ? "请填写 HTTP 代理地址（例如 http://127.0.0.1:7890），留空时无法检查或下载更新"
                        : "支持 HTTP 代理（自动转发 HTTPS 流量），例如 http://127.0.0.1:7890"}
                    </div>
                  </div>
                  <input
                    className="input mono"
                    style={{ width: 270 }}
                    disabled={busy || effectiveApplyingUpdate || installingMgy || editLocked}
                    placeholder="http://127.0.0.1:7890"
                    value={prefs.custom_proxy_url ?? ""}
                    onChange={(e) =>
                      commitPrefs(
                        {
                          ...(prefsLatestRef.current ?? prefs),
                          custom_proxy_url: e.target.value || null,
                        },
                        500,
                      )
                    }
                    onBlur={() => {
                      if (settingsQueue.hasDebouncedPrefs() && prefsLatestRef.current) {
                        commitPrefs(prefsLatestRef.current, 0);
                      }
                    }}
                  />
                </div>
              )}

              <div className="form-row">
                <div className="form-row-copy">
                  <div className="form-label">GitHub 镜像加速源</div>
                  <div className="form-desc">
                    可选，加速下载官方 mgy 与桌面端更新（仍强制校验 SHA-256）
                  </div>
                </div>
                <input
                  className="input mono"
                  style={{ width: 270 }}
                  disabled={busy || effectiveApplyingUpdate || installingMgy || editLocked}
                  placeholder="留空直连，如 https://gh-proxy.com/"
                  value={prefs.github_mirror_url ?? ""}
                  onChange={(e) =>
                    commitPrefs(
                      {
                        ...(prefsLatestRef.current ?? prefs),
                        github_mirror_url: e.target.value || null,
                      },
                      500,
                    )
                  }
                  onBlur={() => {
                    if (settingsQueue.hasDebouncedPrefs() && prefsLatestRef.current) {
                      commitPrefs(prefsLatestRef.current, 0);
                    }
                  }}
                />
              </div>
            </>
          )}

          {renderDesktopUpdateRow()}
          {renderUpdateRow()}
        </div>
      </div>

      <div className="section">
        <div className="section-header">
          <h2 className="section-title">网关常用配置（.env）</h2>
          {queueState.envSaveState !== "idle" && (
            <span
              className="section-hint"
              style={{ display: "inline-flex", alignItems: "center", gap: 4 }}
            >
              {queueState.envSaveState === "saving" ? (
                "正在保存…"
              ) : queueState.envSaveState === "error" ? (
                "保存失败（待重试）"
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
                  <div className="form-desc">
                    {env.port_is_explicit
                      ? `已显式配置（默认 ${env.default_port}）`
                      : `当前使用默认端口 ${env.default_port}（未显式覆盖）`}
                  </div>
                </div>
                <input
                  type="number"
                  min={1}
                  max={65535}
                  disabled={editLocked}
                  className="input mono"
                  style={{ width: 116, textAlign: "right" }}
                  value={portInput}
                  onFocus={() => {
                    portEditingRef.current = true;
                  }}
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
                  disabled={editLocked}
                  placeholder="留空为全网卡"
                  value={env.host}
                  onChange={(e) => commitEnvPatch({ host: e.target.value }, 450)}
                  onBlur={() => {
                    if (settingsQueue.hasDebouncedEnv()) {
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
                    disabled={editLocked}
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
                    disabled={editLocked}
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
                      disabled={editLocked}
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
                    disabled={editLocked}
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
                        disabled={editLocked}
                        checked={env.apns_enabled}
                        onChange={(e) =>
                          commitEnvPatch({ apns_enabled: e.target.checked })
                        }
                      />
                      <span className="toggle-track" />
                    </span>
                    <span style={{ fontSize: 12.5 }}>APNs</span>
                  </label>
                  <label
                    style={{
                      display: "inline-flex",
                      alignItems: "center",
                      gap: 8,
                      opacity: env.apns_enabled ? 1 : 0.5,
                    }}
                    title={env.apns_enabled ? undefined : "需先开启 APNs 推送后才可启用灵动岛"}
                  >
                    <span className="toggle">
                      <input
                        type="checkbox"
                        disabled={!env.apns_enabled || editLocked}
                        checked={env.apns_enabled && env.live_activity_push_enabled}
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
