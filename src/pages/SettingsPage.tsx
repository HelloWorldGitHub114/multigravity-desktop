import { NativeMessage } from "../lib/NativeMessage";
import { useCallback, useEffect, useRef, useState } from "react";
import { Check, ChevronDown, Copy, Download, Languages, Loader2, RefreshCw, X } from "lucide-react";
import { languageNames, type Locale } from "../lib/types";
import { desktopApi } from "../lib/api";
import {
  formatDownloadStatusLine,
  formatInstallSourceLabel,
  t,
  useI18n,
} from "../lib/i18n";
import type { SettingsQueueSnapshot, SettingsSaveQueue } from "../lib/settingsQueue";
import type {
  AppPreferences,
  DesktopUpdateApplyView,
  DesktopUpdateCheckView,
  DownloadProgressPayload,
  EnvSettings,
  EnvSettingsPatch,
  GatewayOverview,
  LanguageMode,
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
  languageMode: LanguageMode;
  onChangeLanguage: (mode: LanguageMode) => void;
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
const PROXY_MODES: ReadonlyArray<{
  value: ProxyMode;
  labelKey: "settings.proxy.direct" | "settings.proxy.system" | "settings.proxy.custom";
}> = [
  { value: "direct", labelKey: "settings.proxy.direct" },
  { value: "system", labelKey: "settings.proxy.system" },
  { value: "custom", labelKey: "settings.proxy.custom" },
];
const priorityLocales: Locale[] = ["zh-CN", "en"];
const locales = [
  ...priorityLocales,
  ...(Object.keys(languageNames) as Locale[])
    .filter((locale) => !priorityLocales.includes(locale))
    .sort((a, b) => languageNames[a].localeCompare(languageNames[b], "en")),
];

function LanguagePicker({ mode, disabled, onChange }: {
  mode: LanguageMode;
  disabled: boolean;
  onChange: (mode: LanguageMode) => void;
}) {
  const dialog = useRef<HTMLDialogElement>(null);
  const { t } = useI18n();
  const label = (lang: LanguageMode) => lang === "system" ? t("settings.language.system") : languageNames[lang];
  return (
    <>
      <button
        type="button"
        className="btn language-trigger"
        aria-haspopup="dialog"
        aria-label={`${t("settings.language.aria")} · ${label(mode)}`}
        disabled={disabled}
        onClick={() => {
          dialog.current?.showModal();
          dialog.current?.querySelector<HTMLInputElement>(":checked")?.focus();
        }}
      >
        <Languages size={15} />
        <bdi>{label(mode)}</bdi>
        <ChevronDown size={14} />
      </button>
      <dialog
        ref={dialog}
        className="language-dialog"
        aria-labelledby="language-title"
        onClick={(event) => {
          if (event.target === event.currentTarget) dialog.current?.close();
        }}
      >
        <div className="language-content">
          <div className="language-header">
            <h2 id="language-title">{t("settings.language.label")}</h2>
            <button type="button" className="btn btn-ghost btn-icon" aria-label={t("common.close")}
              onClick={() => dialog.current?.close()}>
              <X size={16} />
            </button>
          </div>
          <div className="language-grid">
            {(["system", ...locales] as LanguageMode[]).map((lang) => (
              <label key={lang} className="language-option">
                <input
                  type="radio"
                  name="interface-language"
                  value={lang}
                  checked={lang === mode}
                  disabled={disabled}
                  onChange={() => onChange(lang)}
                  onClick={() => dialog.current?.close()}
                />
                <bdi lang={lang === "system" ? undefined : lang}>{label(lang)}</bdi>
                {lang === mode && <Check size={15} />}
              </label>
            ))}
          </div>
        </div>
      </dialog>
    </>
  );
}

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

function formatDesktopInstallModeLabel(mode: string): string {
  switch (mode) {
    case "windows_installer":
      return t("settings.desktopMode.windowsInstaller");
    case "windows_portable":
      return t("settings.desktopMode.windowsPortable");
    case "macos_bundle":
      return t("settings.desktopMode.macos");
    case "linux_source":
      return t("settings.desktopMode.linux");
    case "dev":
      return t("settings.desktopMode.dev");
    default:
      return mode || t("installSource.unknown");
  }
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
  languageMode,
  onChangeLanguage,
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
  const { locale, t: tr } = useI18n();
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
      hydratedOk
        ? null
        : String(hydrateRes.reason ?? t("settings.hydrateErrorFallback")),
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
        setError(t("settings.discardFailed", { err: String(e) }));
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
          <div className="empty-title">{tr("settings.loading")}</div>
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
            <span>{tr("settings.mgyUpdate.detecting")}</span>
          </div>
        </div>
      );
    }

    if (!overview.mgy_found) {
      return (
        <div className="form-row" style={{ flexWrap: "wrap" }}>
          <div className="form-row-copy">
            <div className="form-label">{tr("settings.mgyUpdate.label")}</div>
            <div className="form-desc">
              {installingMgy
                ? formatDownloadStatusLine(
                    mgyDownloadProgress,
                    tr("settings.mgyUpdate.subject"),
                  )
                : tr("settings.mgyUpdate.missingDesc")}
            </div>
          </div>
          <div style={{ display: "flex", alignItems: "center", gap: 10 }}>
            <button
              className="btn-link"
              disabled={installingMgy}
              onClick={() => desktopApi.openExternalUrl(releaseUrl)}
            >
              {tr("settings.mgyUpdate.manualDownload")}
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
              {installingMgy
                ? tr("settings.mgyUpdate.downloadingBtn")
                : tr("settings.mgyUpdate.installBtn")}
            </button>
          </div>
        </div>
      );
    }

    if (!supportsUpdateV1) {
      return (
        <div className="form-row">
          <div className="form-row-copy">
            <div className="form-label">{tr("settings.mgyUpdate.label")}</div>
            <div className="form-desc">{tr("settings.mgyUpdate.unsupportedDesc")}</div>
          </div>
          <button
            className="btn-link"
            onClick={() => desktopApi.openExternalUrl(releaseUrl)}
          >
            {tr("settings.mgyUpdate.downloadLatest")}
          </button>
        </div>
      );
    }

    if (effectiveApplyingUpdate) {
      return (
        <div className="form-row">
          <div style={{ display: "flex", alignItems: "center", gap: 8, fontSize: 12.5 }}>
            <Loader2 size={14} className="spin" style={{ color: "var(--accent)" }} />
            <span>{tr("settings.mgyUpdate.applying")}</span>
          </div>
        </div>
      );
    }

    if (applyResult?.error_code === "binary_locked") {
      return (
        <div className="form-row" style={{ background: "var(--warn-soft)", flexWrap: "wrap" }}>
          <div className="form-row-copy">
            <div className="form-label">{tr("settings.mgyUpdate.lockedTitle")}</div>
            <div className="form-desc">
              {overview.ownership === "running_managed"
                ? tr("settings.mgyUpdate.lockedManaged")
                : overview.ownership === "stopped"
                  ? tr("settings.mgyUpdate.lockedStopped")
                  : tr("settings.mgyUpdate.lockedExternal")}
            </div>
          </div>
          {(overview.ownership === "running_managed" || overview.ownership === "stopped") && (
            <button
              className="btn btn-sm btn-primary"
              disabled={busy || prefsBusy}
              onClick={() => void handleRunUpdate()}
            >
              {overview.ownership === "running_managed"
                ? tr("settings.mgyUpdate.stopAndUpdate")
                : tr("settings.mgyUpdate.retryUpdate")}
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
            <div>
              {applyResult.restart_required ? (
                <NativeMessage
                  hint="native.restart"
                  message={tr("native.restart", { version: applyResult.latest_version })}
                  detail={applyResult.message}
                />
              ) : tr("native.updated", { version: applyResult.latest_version })}
            </div>
          </div>
        </div>
      );
    }

    if (applyResult?.error_code === "check_invalidated") {
      return (
        <div className="form-row" style={{ background: "var(--warn-soft)", flexWrap: "wrap" }}>
          <span style={{ fontSize: 12.5, flex: 1 }}>{tr("native.invalidated")}</span>
          <button
            className="btn btn-sm btn-primary"
            disabled={checkingUpdate || busy}
            onClick={() => triggerCheckUpdate(true)}
          >
            {tr("settings.mgyUpdate.recheckUpdate")}
          </button>
        </div>
      );
    }

    if (applyResult && !applyResult.up_to_date && applyResult.error_code !== "package_managed") {
      return (
        <div className="form-row" style={{ background: "var(--danger-soft)", flexWrap: "wrap" }}>
          <div style={{ fontSize: 12.5, flex: 1 }}>
            <NativeMessage hint="native.updateFailure" detail={applyResult.message} />
          </div>
          <button
            className="btn btn-sm"
            disabled={busy || prefsBusy}
            onClick={() => void handleRunUpdate()}
          >
            {tr("settings.desktopUpdate.retry")}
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
            <span>{tr("settings.mgyUpdate.checking")}</span>
          </div>
        </div>
      );
    }

    if (updateCheckError) {
      return (
        <div className="form-row" style={{ background: "var(--danger-soft)", flexWrap: "wrap" }}>
          <div style={{ fontSize: 12.5, flex: 1 }}>
            <NativeMessage hint="native.network" detail={updateCheckError} />
          </div>
          <button className="btn btn-sm" onClick={() => triggerCheckUpdate(true)}>
            {tr("settings.desktopUpdate.retry")}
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
                {tr("settings.mgyUpdate.pkgManagedTitle", {
                  version: updateCheck.latest_version,
                  source: formatInstallSourceLabel(installSource),
                })}
              </span>
              <button
                className="btn-link"
                onClick={() => desktopApi.openExternalUrl(releaseUrl)}
              >
                {tr("settings.desktopUpdate.releaseNotes")}
              </button>
            </div>
            {pkgCommand && (
              <div className="code-box mono">
                <code>{pkgCommand}</code>
                <button
                  className="btn btn-sm btn-ghost btn-icon"
                  title={
                    copiedCmd
                      ? tr("common.copied")
                      : tr("settings.mgyUpdate.copyCmdTitle")
                  }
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
            <div className="form-label">
              {tr("settings.mgyUpdate.newVersion", {
                version: updateCheck.latest_version,
              })}
            </div>
            <div className="form-desc">
              {tr("settings.mgyUpdate.currentVersion", {
                version: updateCheck.current_version,
              })}
            </div>
          </div>
          <div style={{ display: "flex", alignItems: "center", gap: 10 }}>
            <button
              className="btn-link"
              onClick={() => desktopApi.openExternalUrl(releaseUrl)}
            >
              {tr("settings.desktopUpdate.releaseNotes")}
            </button>
            <button
              className="btn btn-sm btn-primary"
              disabled={busy || prefsBusy}
              onClick={() => void handleRunUpdate()}
            >
              <Download size={13} />
              {tr("settings.mgyUpdate.updateTo", {
                version: updateCheck.latest_version,
              })}
            </button>
          </div>
        </div>
      );
    }

    if (updateCheck?.up_to_date) {
      const timeLabel = updateCheckedAt
        ? new Date(updateCheckedAt).toLocaleTimeString(locale, {
            hour: "2-digit",
            minute: "2-digit",
            hour12: false,
          })
        : "";
      return (
        <div className="form-row">
          <div className="form-row-copy">
            <div className="form-label">{tr("settings.mgyUpdate.label")}</div>
            <div className="form-desc">
              {tr("settings.mgyUpdate.upToDate", {
                version: updateCheck.current_version,
                source: formatInstallSourceLabel(installSource),
                checked: timeLabel
                  ? tr("settings.desktopUpdate.checkedAt", { time: timeLabel })
                  : "",
              })}
            </div>
          </div>
          <button
            className="btn btn-sm"
            disabled={checkingUpdate}
            onClick={() => triggerCheckUpdate(true)}
          >
            {tr("settings.desktopUpdate.recheck")}
          </button>
        </div>
      );
    }

    return (
      <div className="form-row">
        <div className="form-row-copy">
          <div className="form-label">{tr("settings.mgyUpdate.label")}</div>
          <div className="form-desc">
            {tr("settings.mgyUpdate.currentWithSource", {
              version: overview.mgy_version || tr("installSource.unknown"),
              source: formatInstallSourceLabel(installSource),
            })}
          </div>
        </div>
        <button className="btn btn-sm" onClick={() => triggerCheckUpdate(true)}>
          {tr("settings.desktopUpdate.checkBtn")}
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
            <span>
              {formatDownloadStatusLine(
                desktopDownloadProgress,
                tr("settings.desktopUpdate.subject"),
              )}
            </span>
          </div>
        </div>
      );
    }

    if (desktopUpdateApply?.started) {
      return (
        <div className="form-row" style={{ background: "var(--ok-soft)" }}>
          <div style={{ display: "flex", alignItems: "center", gap: 7, fontSize: 12.5 }}>
            <Check size={14} style={{ color: "var(--ok)", flexShrink: 0 }} />
            <span>{tr("native.installing", { version: desktopUpdateApply.target_version })}</span>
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
          <div style={{ fontSize: 12.5, flex: 1 }}>
            {isInvalidated ? tr("native.invalidated")
              : desktopUpdateApply.error_code === "manual_download_required" ? tr("native.manual")
              : desktopUpdateApply.error_code === "asset_missing" ? tr("native.missing")
              : <NativeMessage hint="native.updateFailure" detail={desktopUpdateApply.message} />}
          </div>
          <button
            className="btn btn-sm"
            disabled={checkingDesktopUpdate || busy}
            onClick={() => onCheckDesktopUpdate(true)}
          >
            {tr("settings.desktopUpdate.recheck")}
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
            <span>{tr("settings.desktopUpdate.checking")}</span>
          </div>
        </div>
      );
    }

    if (desktopUpdateError) {
      return (
        <div className="form-row" style={{ background: "var(--danger-soft)", flexWrap: "wrap" }}>
          <div style={{ fontSize: 12.5, flex: 1 }}>
            <NativeMessage hint="native.network" detail={desktopUpdateError} />
          </div>
          <button
            className="btn btn-sm"
            onClick={() => onCheckDesktopUpdate(true)}
          >
            {tr("settings.desktopUpdate.retry")}
          </button>
        </div>
      );
    }

    if (desktopUpdate?.update_available) {
      const modeLabel = formatDesktopInstallModeLabel(desktopUpdate.install_mode);
      const applyBtnText =
        desktopUpdate.install_mode === "windows_installer"
          ? tr("settings.desktopUpdate.installBtn", {
              version: desktopUpdate.latest_version,
            })
          : tr("settings.desktopUpdate.portableBtn", {
              version: desktopUpdate.latest_version,
            });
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
                {tr("settings.desktopUpdate.newVersion", {
                  version: desktopUpdate.latest_version,
                })}
              </div>
              <div className="form-desc">
                {tr("settings.desktopUpdate.currentWithMode", {
                  version: desktopUpdate.current_version,
                  mode: modeLabel,
                })}
              </div>
            </div>
            <div style={{ display: "flex", alignItems: "center", gap: 10 }}>
              <button
                className="btn-link"
                onClick={() => desktopApi.openExternalUrl(releaseUrl)}
              >
                {tr("settings.desktopUpdate.releaseNotes")}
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
                  {tr("settings.desktopUpdate.goDownload")}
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
        ? new Date(desktopUpdate.checked_at_ms).toLocaleTimeString(locale, {
            hour: "2-digit",
            minute: "2-digit",
            hour12: false,
          })
        : "";
      return (
        <div className="form-row">
          <div className="form-row-copy">
            <div className="form-label">{tr("settings.desktopUpdate.label")}</div>
            <div className="form-desc">
              {tr("settings.desktopUpdate.upToDate", {
                version: desktopUpdate.current_version,
                mode: formatDesktopInstallModeLabel(desktopUpdate.install_mode),
                checked: timeLabel
                  ? tr("settings.desktopUpdate.checkedAt", { time: timeLabel })
                  : "",
              })}
            </div>
          </div>
          <button
            className="btn btn-sm"
            disabled={checkingDesktopUpdate}
            onClick={() => onCheckDesktopUpdate(true)}
          >
            {tr("settings.desktopUpdate.recheck")}
          </button>
        </div>
      );
    }

    return (
      <div className="form-row">
        <div className="form-row-copy">
          <div className="form-label">{tr("settings.desktopUpdate.label")}</div>
          <div className="form-desc">
            {tr("settings.desktopUpdate.currentOnly", { version: appVersion })}
          </div>
        </div>
        <button
          className="btn btn-sm"
          disabled={checkingDesktopUpdate}
          onClick={() => onCheckDesktopUpdate(true)}
        >
          {tr("settings.desktopUpdate.checkBtn")}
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
              <div className="banner-title">{tr("settings.banner.hydrateTitle")}</div>
              <div className="banner-desc"><NativeMessage hint="native.settings" detail={hydrateError} /></div>
            </div>
          </div>
          <button className="btn btn-sm" onClick={() => void loadAllSettings()}>
            {tr("settings.banner.retryRead")}
          </button>
        </div>
      )}

      {combinedError && (
        <div className="banner banner-danger">
          <div className="banner-body">
            <div>
              <div className="banner-title">{tr("settings.banner.opFailed")}</div>
              <div className="banner-desc"><NativeMessage hint="native.settings" detail={combinedError} /></div>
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
                {discardingBusy
                  ? tr("settings.banner.discarding")
                  : tr("settings.banner.discardUnsaved")}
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
                {tr("settings.banner.retrySave")}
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
                <div className="banner-title">
                  {tr("settings.banner.pendingRestartTitle")}
                </div>
                <div className="banner-desc">
                  {overview.ownership === "running_managed"
                    ? tr("settings.banner.pendingRestartManaged")
                    : tr("settings.banner.pendingRestartExternal")}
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
                {tr("settings.banner.restartGateway")}
              </button>
            )}
          </div>
        )}

      <div className="section">
        <div className="section-header">
          <h2 className="section-title">{tr("settings.section.appAndMgy")}</h2>
          {queueState.prefsSaveState !== "idle" && (
            <span
              className="section-hint"
              style={{ display: "inline-flex", alignItems: "center", gap: 4 }}
            >
              {queueState.prefsSaveState === "saving" ? (
                tr("settings.saveState.saving")
              ) : queueState.prefsSaveState === "error" ? (
                tr("settings.saveState.error")
              ) : (
                <>
                  <Check size={13} style={{ color: "var(--ok)" }} />
                  {tr("settings.saveState.saved")}
                </>
              )}
            </span>
          )}
        </div>
        <div className="list-card">
          <div className="form-row">
            <div className="form-row-copy">
              <div className="form-label">{tr("settings.language.label")}</div>
              <div className="form-desc">{tr("settings.language.desc")}</div>
            </div>
            <LanguagePicker
              mode={languageMode}
              disabled={queueState.frozenForQuit || applyingDesktopUpdate}
              onChange={onChangeLanguage}
            />
          </div>

          <div className="form-row">
            <div className="form-row-copy">
              <div className="form-label">{tr("settings.autostart.label")}</div>
              <div className="form-desc">{tr("settings.autostart.desc")}</div>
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
                <div className="form-label">{tr("settings.prefsLoadError.title")}</div>
                <div className="form-desc"><NativeMessage hint="native.settings" detail={prefsLoadError} /></div>
              </div>
              <button className="btn btn-sm" onClick={() => void loadAllSettings()}>
                {tr("settings.prefsLoadError.retry")}
              </button>
            </div>
          )}

          {prefs && (
            <>
              <div className="form-row">
                <div className="form-row-copy">
                  <div className="form-label">{tr("settings.autoStartGateway.label")}</div>
                  <div className="form-desc">{tr("settings.autoStartGateway.desc")}</div>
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
                  <div className="form-label">{tr("settings.mgyPath.label")}</div>
                  <div className="form-desc">{tr("settings.mgyPath.desc")}</div>
                </div>
                <input
                  className="input mono"
                  style={{ width: 270 }}
                  disabled={busy || effectiveApplyingUpdate || installingMgy || editLocked}
                  placeholder={overview?.mgy_path || tr("settings.mgyPath.placeholder")}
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
                  <div className="form-label">{tr("settings.proxy.label")}</div>
                  <div className="form-desc">{tr("settings.proxy.desc")}</div>
                </div>
                <div className="seg-ctrl" role="group" aria-label={tr("settings.proxy.aria")}>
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
                        {tr(opt.labelKey)}
                      </button>
                    );
                  })}
                </div>
              </div>

              {(prefs.proxy_mode || "system") === "custom" && (
                <div className="form-row">
                  <div className="form-row-copy">
                    <div className="form-label">{tr("settings.customProxy.label")}</div>
                    <div
                      className="form-desc"
                      style={customProxyMissing ? { color: "var(--warn)" } : undefined}
                    >
                      {customProxyMissing
                        ? tr("settings.customProxy.missingDesc")
                        : tr("settings.customProxy.desc")}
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
                  <div className="form-label">{tr("settings.mirror.label")}</div>
                  <div className="form-desc">{tr("settings.mirror.desc")}</div>
                </div>
                <input
                  className="input mono"
                  style={{ width: 270 }}
                  disabled={busy || effectiveApplyingUpdate || installingMgy || editLocked}
                  placeholder={tr("settings.mirror.placeholder")}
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
          <h2 className="section-title">{tr("settings.section.env")}</h2>
          {queueState.envSaveState !== "idle" && (
            <span
              className="section-hint"
              style={{ display: "inline-flex", alignItems: "center", gap: 4 }}
            >
              {queueState.envSaveState === "saving" ? (
                tr("settings.saveState.saving")
              ) : queueState.envSaveState === "error" ? (
                tr("settings.saveState.error")
              ) : (
                <>
                  <Check size={13} style={{ color: "var(--ok)" }} />
                  {tr("settings.saveState.saved")}
                </>
              )}
            </span>
          )}
        </div>
        <div className="list-card">
          {!env ? (
            <div className="form-row" style={{ background: "var(--danger-soft)", flexWrap: "wrap" }}>
              <div className="form-row-copy">
                <div className="form-label">{tr("settings.env.loadFailedTitle")}</div>
                <div className="form-desc">
                  {envLoadError ? <NativeMessage hint="native.settings" detail={envLoadError} /> : tr("settings.env.loadFailedFallback")}
                </div>
              </div>
              <button className="btn btn-sm" onClick={() => void reloadEnv()}>
                {tr("settings.prefsLoadError.retry")}
              </button>
            </div>
          ) : (
            <>
              <div className="form-row">
                <div className="form-row-copy" title={tr("settings.env.portTitle")}>
                  <div className="form-label">{tr("settings.env.portLabel")}</div>
                  <div className="form-desc">
                    {env.port_is_explicit
                      ? tr("settings.env.portExplicit", { port: env.default_port })
                      : tr("settings.env.portDefault", { port: env.default_port })}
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
                <div className="form-row-copy" title={tr("settings.env.hostTitle")}>
                  <div className="form-label">{tr("settings.env.hostLabel")}</div>
                  <div className="form-desc">{tr("settings.env.hostDesc")}</div>
                </div>
                <input
                  className="input mono"
                  style={{ width: 200 }}
                  disabled={editLocked}
                  placeholder={tr("settings.env.hostPlaceholder")}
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
                <div className="form-row-copy" title={tr("settings.env.ipv6Title")}>
                  <div className="form-label">{tr("settings.env.ipv6Label")}</div>
                  <div className="form-desc">{tr("settings.env.ipv6Desc")}</div>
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
                <div className="form-row-copy" title={tr("settings.env.trustLanTitle")}>
                  <div className="form-label">{tr("settings.env.trustLanLabel")}</div>
                  <div className="form-desc">{tr("settings.env.trustLanDesc")}</div>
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
                <div className="form-row-copy" title={tr("settings.env.logLevelTitle")}>
                  <div className="form-label">{tr("settings.env.logLevelLabel")}</div>
                  <div className="form-desc">{tr("settings.env.logLevelDesc")}</div>
                </div>
                <div className="seg-ctrl" role="group" aria-label={tr("settings.env.logLevelAria")}>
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
                <div className="form-row-copy" title={tr("settings.env.quotaTitle")}>
                  <div className="form-label">{tr("settings.env.quotaLabel")}</div>
                  <div className="form-desc">{tr("settings.env.quotaDesc")}</div>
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
                <div className="form-row-copy" title={tr("settings.env.apnsTitle")}>
                  <div className="form-label">{tr("settings.env.apnsLabel")}</div>
                  <div className="form-desc">{tr("settings.env.apnsDesc")}</div>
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
                    title={
                      env.apns_enabled
                        ? undefined
                        : tr("settings.env.liveActivityRequiresApns")
                    }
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
                    <span style={{ fontSize: 12.5 }}>
                      {tr("settings.env.liveActivityLabel")}
                    </span>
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
