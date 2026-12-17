import { NativeMessage } from "./lib/NativeMessage";
import { useCallback, useEffect, useRef, useState } from "react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { version as packageVersion } from "../package.json";
import {
  Activity,
  Copy as RestoreIcon,
  Loader2,
  Minus,
  Monitor,
  Moon,
  Play,
  QrCode,
  RotateCw,
  Settings,
  Smartphone,
  Square,
  Sun,
  Terminal,
  X,
} from "lucide-react";
import multigravityLogo from "./assets/multigravity.svg";
import { desktopApi } from "./lib/api";
import {
  getLanguageMode,
  isLanguageMode,
  setLanguageModeState,
  t,
  useI18n,
  type MessageKey,
} from "./lib/i18n";
import { SettingsSaveQueue } from "./lib/settingsQueue";
import type {
  ActiveOpsView,
  AdoptedPrefsSnapshot,
  DesktopUpdateApplyView,
  DesktopUpdateCheckView,
  DownloadProgressPayload,
  GatewayOverview,
  LanguageMode,
  LogEntry,
  MgyInstallView,
  QuitBlockedPayload,
  UpdateApplyView,
  UpdateCheckView,
} from "./lib/types";
import { OverviewPage } from "./pages/OverviewPage";
import { PairPage } from "./pages/PairPage";
import { DevicesPage } from "./pages/DevicesPage";
import { LogsPage } from "./pages/LogsPage";
import { SettingsPage } from "./pages/SettingsPage";

type TabId = "overview" | "pair" | "devices" | "logs" | "settings";
type ThemeMode = "system" | "light" | "dark";
type ActiveOp =
  | "start"
  | "stop"
  | "restart"
  | "takeover"
  | "uninstall"
  | "update"
  | "install_mgy"
  | "update_desktop"
  | null;

const TAB_TITLE_KEYS: Record<TabId, MessageKey> = {
  overview: "tab.overview",
  pair: "tab.pair",
  devices: "tab.devices",
  logs: "tab.logs",
  settings: "tab.settings",
};

const UPDATE_CACHE_TTL_MS = 10 * 60 * 1000;

function mergeLogsBySeq(existing: LogEntry[], incoming: LogEntry[]): LogEntry[] {
  const bySeq = new Map<number, LogEntry>();
  for (const item of existing) bySeq.set(item.seq, item);
  for (const item of incoming) bySeq.set(item.seq, item);
  const sorted = Array.from(bySeq.values()).sort((a, b) => a.seq - b.seq);
  return sorted.length > 2000 ? sorted.slice(sorted.length - 2000) : sorted;
}

export function formatGatewayStatusLabel(overview: GatewayOverview | null): string {
  if (!overview) return t("gateway.status.stopped");
  if (overview.control_endpoint_unavailable) {
    return overview.ownership === "running_managed"
      ? t("gateway.status.managedControlUnavailable")
      : t("gateway.status.externalControlUnavailable");
  }
  if (!overview.gateway_online) return t("gateway.status.stopped");
  return overview.ownership === "running_managed"
    ? t("gateway.status.managed")
    : t("gateway.status.external");
}

function isTauriRuntime(): boolean {
  return typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
}

function isMacOs(): boolean {
  return (
    typeof navigator !== "undefined" &&
    /Mac/i.test(navigator.platform || navigator.userAgent)
  );
}

function normalizePathForCompare(raw: string): string {
  const trimmed = raw.trim();
  const stripped = trimmed.startsWith("\\\\?\\UNC\\")
    ? `\\\\${trimmed.slice(8)}`
    : trimmed.startsWith("\\\\?\\")
      ? trimmed.slice(4)
      : trimmed;
  // 后端 target_path 已经过文件系统 canonicalize（Windows GetFinalPathNameByHandleW），
  // 仅统一盘符大小写与斜杠方向、保留目录/文件名真实大小写，从而兼容 Windows 大小写敏感 NTFS 目录
  if (/^[a-zA-Z]:[\\/]/.test(stripped)) {
    return `${stripped[0].toUpperCase()}:${stripped.slice(2).replace(/\\/g, "/")}`;
  }
  if (stripped.startsWith("\\\\")) {
    return stripped.replace(/\\/g, "/");
  }
  return stripped;
}

function sameBinaryPath(a: string, b: string): boolean {
  const na = normalizePathForCompare(a);
  const nb = normalizePathForCompare(b);
  return na.length > 0 && na === nb;
}

export function App() {
  const { languageMode, t: tr } = useI18n();
  const [tab, setTab] = useState<TabId>("overview");
  const [overview, setOverview] = useState<GatewayOverview | null>(null);
  const [logs, setLogs] = useState<LogEntry[]>([]);
  const [activeOp, setActiveOp] = useState<ActiveOp>(null);
  const [actionError, setActionError] = useState<string | {
    hint: "native.gateway" | "native.network" | "native.updateFailure" | "native.settings" | "native.tray";
    detail: string;
  } | null>(null);
  const [appVersion, setAppVersion] = useState<string>(packageVersion);
  const [externalPendingRestart, setExternalPendingRestart] = useState(false);
  const [isMaximized, setIsMaximized] = useState(false);

  // 共享更新检查缓存（10 分钟有效），供导航更新点与设置页状态机共用
  const [updateCheck, setUpdateCheck] = useState<UpdateCheckView | null>(null);
  const [updateCheckedAt, setUpdateCheckedAt] = useState<number>(0);
  const [checkingUpdate, setCheckingUpdate] = useState(false);
  const [updateCheckError, setUpdateCheckError] = useState<string | null>(null);
  const [updateRecoveryError, setUpdateRecoveryError] = useState<{
    targetPath: string;
    message: string;
  } | null>(null);
  const [settingsCheckNonce, setSettingsCheckNonce] = useState(0);

  // 桌面端自身更新与官方 mgy 首次一键下载状态
  const [desktopUpdate, setDesktopUpdate] = useState<DesktopUpdateCheckView | null>(null);
  const [checkingDesktopUpdate, setCheckingDesktopUpdate] = useState(false);
  const [desktopUpdateError, setDesktopUpdateError] = useState<string | null>(null);
  const [desktopUpdateApply, setDesktopUpdateApply] = useState<DesktopUpdateApplyView | null>(null);
  const [dismissedDesktopTag, setDismissedDesktopTag] = useState<string | null>(null);
  const [mgyInstallNotice, setMgyInstallNotice] = useState<{
    targetPath: string;
    installedVersion: string;
  } | null>(null);
  // 镜像 Rust 侧权威安装/更新状态，确保窗口关闭重开期间仍保持编辑锁定与状态同步
  const [remoteOps, setRemoteOps] = useState<ActiveOpsView>({
    installing_mgy: false,
    updating_mgy: false,
    updating_desktop: false,
    last_adopted_prefs: null,
    last_cancelled_desktop_quit: null,
  });
  const [mgyDownloadProgress, setMgyDownloadProgress] =
    useState<DownloadProgressPayload | null>(null);
  const [desktopDownloadProgress, setDesktopDownloadProgress] =
    useState<DownloadProgressPayload | null>(null);

  const [themeMode, setThemeMode] = useState<ThemeMode>(() => {
    const saved = localStorage.getItem("mgy-desktop-theme");
    if (saved === "light" || saved === "dark" || saved === "system") return saved;
    return "system";
  });

  const overviewSeqRef = useRef(0);
  const overviewReqCounterRef = useRef(0);
  const activeOverviewReqRef = useRef<number | null>(null);
  const overviewRef = useRef<GatewayOverview | null>(null);
  const actionBusyRef = useRef(false);
  const clearedBeforeSeqRef = useRef(0);
  const closingPromiseRef = useRef<Promise<void> | null>(null);
  const windowSessionPromiseRef = useRef<Promise<number> | null>(null);
  const lastSavedPortRef = useRef<number | null>(null);
  const prefsSyncedCallbackRef = useRef<((saved: import("./lib/types").AppPreferences, isLatest: boolean) => void) | null>(null);
  const envSyncedCallbackRef = useRef<((saved: import("./lib/types").EnvSettings) => void) | null>(null);
  const refreshOverviewRef = useRef<((checkService?: boolean, isPoll?: boolean) => Promise<GatewayOverview | null>) | null>(null);

  const settingsQueueRef = useRef<SettingsSaveQueue | null>(null);
  const getWindowSessionId = useCallback((): Promise<number> => {
    if (!windowSessionPromiseRef.current) {
      const req = desktopApi.initDocumentSession().then(
        (id) => {
          if (!Number.isInteger(id) || id <= 0) {
            if (windowSessionPromiseRef.current === req) {
              windowSessionPromiseRef.current = null;
            }
            throw new Error(t("app.error.invalidWindowSession"));
          }
          return id;
        },
        (err) => {
          if (windowSessionPromiseRef.current === req) {
            windowSessionPromiseRef.current = null;
          }
          throw err;
        },
      );
      windowSessionPromiseRef.current = req;
    }
    return windowSessionPromiseRef.current;
  }, []);

  if (settingsQueueRef.current === null) {
    settingsQueueRef.current = new SettingsSaveQueue({
      getWindowSessionId,
      onEnvSaved: (saved) => {
        lastSavedPortRef.current = saved.port;
        envSyncedCallbackRef.current?.(saved);
        if (overviewRef.current?.ownership === "running_external") {
          setExternalPendingRestart(true);
        }
        void refreshOverviewRef.current?.(false, false);
      },
      onPrefsSaved: (saved, isLatest) => {
        prefsSyncedCallbackRef.current?.(saved, isLatest);
        void refreshOverviewRef.current?.(false, false);
      },
    });
  }
  const settingsQueue = settingsQueueRef.current;
  const startupUpdateKeyRef = useRef<string>("");
  const updateCheckSeqRef = useRef(0);
  const checkingUpdateRef = useRef(false);
  const checkingUpdateKeyRef = useRef<string>("");
  const updateCacheKeyRef = useRef<string>("");
  const currentUpdateKeyRef = useRef<string>("");
  const prevUpdateKeyRef = useRef<string | null>(null);
  const updateCheckRef = useRef<UpdateCheckView | null>(null);
  const updateCheckedAtRef = useRef<number>(0);
  const desktopUpdateRef = useRef<DesktopUpdateCheckView | null>(null);
  const checkingDesktopUpdateRef = useRef(false);
  const desktopCheckSeqRef = useRef(0);
  const userChangedThemeRef = useRef(false);
  const hasPersistedThemeSuccessRef = useRef(false);
  const themeSaveSeqRef = useRef(0);
  const confirmedThemeRef = useRef<ThemeMode>(themeMode);
  const userChangedLanguageRef = useRef(false);
  const hasPersistedLanguageSuccessRef = useRef(false);
  const pendingLanguageRef = useRef<Promise<boolean> | null>(null);
  const requestedLanguageRef = useRef<LanguageMode>(languageMode);
  const languageIntentRef = useRef(0);

  // 切换包含异步加载词典和写入偏好，退出前需要等两步都结束。
  const flushLanguage = useCallback(async () => {
    while (pendingLanguageRef.current) {
      const pending = pendingLanguageRef.current;
      if (!(await pending) && !pendingLanguageRef.current) return false;
    }
    return true;
  }, []);
  const confirmedLanguageRef = useRef<LanguageMode>(languageMode);
  const opsSyncSeqRef = useRef(0);
  const lastAppliedAdoptKeyRef = useRef<string>("");
  const lastHandledCancelledQuitRef = useRef<number>(0);
  const prevRemoteInstallingRef = useRef(false);
  const prevRemoteUpdatingMgyRef = useRef(false);
  const effectiveInstallingMgy = activeOp === "install_mgy" || remoteOps.installing_mgy;
  const effectiveUpdatingMgy = activeOp === "update" || remoteOps.updating_mgy;
  const effectiveUpdatingDesktop = activeOp === "update_desktop" || remoteOps.updating_desktop;
  const busy =
    activeOp !== null ||
    remoteOps.installing_mgy ||
    remoteOps.updating_mgy ||
    remoteOps.updating_desktop;

  overviewRef.current = overview;
  updateCheckRef.current = updateCheck;
  updateCheckedAtRef.current = updateCheckedAt;
  desktopUpdateRef.current = desktopUpdate;
  const currentUpdateKey = overview?.mgy_found
    ? `${overview.mgy_path}|${overview.mgy_version}`
    : "";
  currentUpdateKeyRef.current = currentUpdateKey;

  // 统一幂等入口：invoke 返回、事件推送与轮询兜底共用同一 key 去重，防止延迟事件二次清空后续新草稿
  const applyAdoptedSnapshotIdempotent = useCallback(
    (snap: AdoptedPrefsSnapshot | null | undefined) => {
      if (!snap) return;
      const key = `${snap.window_session}:${snap.write_gen}:${snap.stage_gen}`;
      if (lastAppliedAdoptKeyRef.current === key) return;
      void getWindowSessionId()
        .then((ws) => {
          if (snap.window_session === ws && lastAppliedAdoptKeyRef.current !== key) {
            lastAppliedAdoptKeyRef.current = key;
            settingsQueue.reconcileExternalPrefs(snap.prefs, snap.write_gen, snap.stage_gen);
          }
        })
        .catch(() => {});
    },
    [getWindowSessionId, settingsQueue],
  );

  const reconcileCancelledDesktopQuitIfNeeded = useCallback(
    (payload: QuitBlockedPayload | null | undefined) => {
      if (!payload || payload.req_id <= 0) return;
      if (lastHandledCancelledQuitRef.current === payload.req_id) return;
      lastHandledCancelledQuitRef.current = payload.req_id;
      void settingsQueue.reconcileAfterQuitBlocked(payload);
    },
    [settingsQueue],
  );

  useEffect(() => {
    void desktopApi.getAppVersion().then(setAppVersion);
    void getWindowSessionId().catch(() => {});

    let disposed = false;
    void settingsQueue
      .ensureHydrated()
      .then((staged) => {
        if (!disposed && staged.quit_blocked) {
          setTab("settings");
        }
      })
      .catch(() => {});

    let unlistenPrepareQuit: (() => void) | null = null;
    let unlistenQuitBlocked: (() => void) | null = null;
    let unlistenOpsChanged: (() => void) | null = null;
    let unlistenPrefsAdopted: (() => void) | null = null;
    let unlistenDownloadProgress: (() => void) | null = null;

    const syncRemoteOps = () => {
      const seq = ++opsSyncSeqRef.current;
      void desktopApi
        .getActiveOps()
        .then((ops) => {
          if (disposed || opsSyncSeqRef.current !== seq) return;
          const finishedInstall = prevRemoteInstallingRef.current && !ops.installing_mgy;
          const finishedMgyUpdate = prevRemoteUpdatingMgyRef.current && !ops.updating_mgy;
          prevRemoteInstallingRef.current = ops.installing_mgy;
          prevRemoteUpdatingMgyRef.current = ops.updating_mgy;
          setRemoteOps(ops);
          applyAdoptedSnapshotIdempotent(ops.last_adopted_prefs);
          reconcileCancelledDesktopQuitIfNeeded(ops.last_cancelled_desktop_quit);
          if ((finishedInstall || finishedMgyUpdate) && !actionBusyRef.current) {
            void refreshOverviewRef.current?.(false, false);
          }
        })
        .catch(() => {});
    };
    if (isTauriRuntime()) {
      // 独立注册事件监听（单路失败不丢弃其他句柄），完成后再拉取初始权威状态快照
      void Promise.allSettled([
        desktopApi.onOpsChanged(() => {
          if (!disposed) syncRemoteOps();
        }),
        desktopApi.onPrefsAdopted((snap) => {
          if (!disposed) applyAdoptedSnapshotIdempotent(snap);
        }),
        desktopApi.onDownloadProgress((payload) => {
          if (disposed) return;
          if (payload.kind === "mgy") {
            setMgyDownloadProgress(payload);
          } else if (payload.kind === "desktop") {
            setDesktopDownloadProgress(payload);
          }
        }),
      ]).then(([opsRes, adoptedRes, progressRes]) => {
        if (opsRes.status === "fulfilled") {
          if (disposed) opsRes.value();
          else unlistenOpsChanged = opsRes.value;
        }
        if (adoptedRes.status === "fulfilled") {
          if (disposed) adoptedRes.value();
          else unlistenPrefsAdopted = adoptedRes.value;
        }
        if (progressRes.status === "fulfilled") {
          if (disposed) progressRes.value();
          else unlistenDownloadProgress = progressRes.value;
        }
        if (!disposed) syncRemoteOps();
      });

      void desktopApi
        .onPrepareQuit((reqId) => {
          if (disposed) return;
          void (async () => {
            settingsQueue.beginQuitPrepare(reqId);
            let handedOff = false;
            try {
              await settingsQueue.ensureHydrated();
              handedOff = (await settingsQueue.syncStagedNow()) && (await flushLanguage());
            } catch {
              handedOff = false;
            }
            if (handedOff && settingsQueue.canAckQuitPrepare(reqId)) {
              settingsQueue.markQuitHandedOff(reqId);
              await desktopApi.ackQuitPrepare(reqId).catch(() => {});
            } else {
              settingsQueue.cancelQuitPrepareLocally(reqId);
            }
          })();
        })
        .then((fn) => {
          if (disposed) fn();
          else unlistenPrepareQuit = fn;
        })
        .catch(() => {});

      void desktopApi
        .onQuitBlocked((payload) => {
          if (disposed) return;
          if (payload.req_id > 0) {
            lastHandledCancelledQuitRef.current = payload.req_id;
          }
          void settingsQueue.reconcileAfterQuitBlocked(payload);
          setTab("settings");
        })
        .then((fn) => {
          if (disposed) fn();
          else unlistenQuitBlocked = fn;
        })
        .catch(() => {});
    }

    return () => {
      disposed = true;
      if (unlistenPrepareQuit) unlistenPrepareQuit();
      if (unlistenQuitBlocked) unlistenQuitBlocked();
      if (unlistenOpsChanged) unlistenOpsChanged();
      if (unlistenPrefsAdopted) unlistenPrefsAdopted();
      if (unlistenDownloadProgress) unlistenDownloadProgress();
    };
  }, [
    getWindowSessionId,
    settingsQueue,
    applyAdoptedSnapshotIdempotent,
    reconcileCancelledDesktopQuitIfNeeded,
    flushLanguage,
  ]);

  // 同步无框窗口最大化状态，切换最大化/还原图标
  useEffect(() => {
    if (!isTauriRuntime()) return;
    let disposed = false;
    const win = getCurrentWindow();
    const syncMax = () => {
      void win
        .isMaximized()
        .then((v) => {
          if (!disposed) setIsMaximized(v);
        })
        .catch(() => {});
    };
    syncMax();
    let unlistenResize: (() => void) | null = null;
    void win
      .onResized(() => syncMax())
      .then((fn) => {
        if (disposed) fn();
        else unlistenResize = fn;
      })
      .catch(() => {});

    // 拦截窗口关闭请求：必须确认 Rust 侧已接管最新完整草稿才允许销毁窗口；超时或交接失败时保留窗口并提示用户
    let unlistenClose: (() => void) | null = null;
    void win
      .onCloseRequested(async (event) => {
        if (closingPromiseRef.current !== null) {
          event.preventDefault();
          return;
        }
        if (!settingsQueue.hasPendingWork() && !pendingLanguageRef.current) {
          return;
        }
        event.preventDefault();
        const closeFlow = (async () => {
          await Promise.race([
            settingsQueue.drainAll().catch(() => false),
            new Promise<boolean>((resolve) => window.setTimeout(() => resolve(false), 1500)),
          ]);
          const handedOff = await Promise.race([
            Promise.all([settingsQueue.syncStagedNow(), flushLanguage()])
              .then(([settings, language]) => settings && language)
              .catch(() => false),
            new Promise<boolean>((resolve) => window.setTimeout(() => resolve(false), 2000)),
          ]);
          if (handedOff && !pendingLanguageRef.current) {
            await win.destroy().catch(() => {});
          } else {
            setTab("settings");
            setActionError(t("app.error.closeBlockedUnsaved"));
          }
        })();
        closingPromiseRef.current = closeFlow;
        try {
          await closeFlow;
        } finally {
          closingPromiseRef.current = null;
        }
      })
      .then((fn) => {
        if (disposed) fn();
        else unlistenClose = fn;
      })
      .catch(() => {});

    return () => {
      disposed = true;
      if (unlistenResize) unlistenResize();
      if (unlistenClose) unlistenClose();
    };
  }, [settingsQueue, flushLanguage]);

  // 三档主题：跟随系统 / 浅色 / 深色
  useEffect(() => {
    localStorage.setItem("mgy-desktop-theme", themeMode);
    const mq = window.matchMedia("(prefers-color-scheme: dark)");
    const apply = () => {
      const resolved = themeMode === "system" ? (mq.matches ? "dark" : "light") : themeMode;
      document.documentElement.setAttribute("data-theme", resolved);
    };
    apply();
    if (themeMode === "system") {
      mq.addEventListener("change", apply);
      return () => mq.removeEventListener("change", apply);
    }
    return undefined;
  }, [themeMode]);

  // 仅当后端存在在途远程安装/更新任务时开启低频兜底对账，防止事件监听注册失败时重开窗口长期卡在忙碌态
  useEffect(() => {
    if (!isTauriRuntime()) return;
    if (!remoteOps.installing_mgy && !remoteOps.updating_mgy && !remoteOps.updating_desktop) return;
    let disposed = false;
    const timer = window.setInterval(() => {
      const seq = ++opsSyncSeqRef.current;
      void desktopApi
        .getActiveOps()
        .then((ops) => {
          if (disposed || opsSyncSeqRef.current !== seq) return;
          const finishedInstall = prevRemoteInstallingRef.current && !ops.installing_mgy;
          const finishedMgyUpdate = prevRemoteUpdatingMgyRef.current && !ops.updating_mgy;
          prevRemoteInstallingRef.current = ops.installing_mgy;
          prevRemoteUpdatingMgyRef.current = ops.updating_mgy;
          setRemoteOps(ops);
          applyAdoptedSnapshotIdempotent(ops.last_adopted_prefs);
          reconcileCancelledDesktopQuitIfNeeded(ops.last_cancelled_desktop_quit);
          if ((finishedInstall || finishedMgyUpdate) && !actionBusyRef.current) {
            void refreshOverviewRef.current?.(false, false);
          }
        })
        .catch(() => {});
    }, 2500);
    return () => {
      disposed = true;
      window.clearInterval(timer);
    };
  }, [
    remoteOps.installing_mgy,
    remoteOps.updating_mgy,
    remoteOps.updating_desktop,
    applyAdoptedSnapshotIdempotent,
    reconcileCancelledDesktopQuitIfNeeded,
  ]);

  const cycleTheme = () => {
    userChangedThemeRef.current = true;
    const next: ThemeMode =
      themeMode === "system" ? "light" : themeMode === "light" ? "dark" : "system";
    const reqSeq = ++themeSaveSeqRef.current;
    setThemeMode(next);
    if (isTauriRuntime()) {
      void desktopApi
        .setThemePreference(next)
        .then(() => {
          hasPersistedThemeSuccessRef.current = true;
          confirmedThemeRef.current = next;
        })
        .catch((err) => {
          if (themeSaveSeqRef.current !== reqSeq) return;
          // 连续失败时始终回滚到最后一次真正落盘确认的主题，而非前一次未保存的乐观值
          setThemeMode(confirmedThemeRef.current);
          setActionError({ hint: "native.settings", detail: String(err) });
        });
    } else {
      hasPersistedThemeSuccessRef.current = true;
      confirmedThemeRef.current = next;
    }
  };

  const changeLanguage = useCallback((next: LanguageMode, interactive: boolean) => {
    if (closingPromiseRef.current || settingsQueue.isFrozenForQuit()) return;
    const intent = ++languageIntentRef.current;
    requestedLanguageRef.current = next;
    if (interactive) userChangedLanguageRef.current = true;

    // 只串行化落盘，词典允许并行加载。旧请求成功后仍要更新回滚基线。
    const previous = pendingLanguageRef.current;
    const apply = async () => {
      let loaded = false;
      try {
        const locale = await setLanguageModeState(next);
        loaded = true;
        await previous;
        if (!locale || !isTauriRuntime()) return true;
        const saved = await desktopApi.setLanguagePreference(next, locale, interactive);
        confirmedLanguageRef.current = saved.language;
        if (interactive) hasPersistedLanguageSuccessRef.current = true;
        if (saved.tray_error && intent === languageIntentRef.current) {
          setActionError({ hint: "native.tray", detail: saved.tray_error });
        }
        return true;
      } catch (error) {
        await previous;
        if (intent !== languageIntentRef.current) return true;
        const confirmed = confirmedLanguageRef.current;
        requestedLanguageRef.current = confirmed;
        if (getLanguageMode() !== confirmed) {
          await setLanguageModeState(confirmed);
        }
        if (intent === languageIntentRef.current) {
          setActionError(loaded
            ? { hint: "native.settings", detail: String(error) }
            : t("native.languageFailed"));
        }
        return false;
      } finally {
        if (intent === languageIntentRef.current) pendingLanguageRef.current = null;
      }
    };
    pendingLanguageRef.current = apply().catch(() => {
      // 启动时保存的词典也可能损坏，保证后续切换仍可继续。
      setActionError(t("native.languageFailed"));
      return false;
    });
  }, [settingsQueue]);

  useEffect(() => {
    const syncSystemLanguage = () => {
      if (requestedLanguageRef.current === "system") changeLanguage("system", false);
    };
    window.addEventListener("languagechange", syncSystemLanguage);
    return () => window.removeEventListener("languagechange", syncSystemLanguage);
  }, [changeLanguage]);

  const themeTitle = tr(`app.theme.${themeMode}`);

  const handleMinimize = () => {
    if (!isTauriRuntime()) return;
    void getCurrentWindow().minimize().catch(() => {});
  };

  const handleToggleMaximize = () => {
    if (!isTauriRuntime()) return;
    void getCurrentWindow().toggleMaximize().catch(() => {});
  };

  const handleCloseToTray = () => {
    if (!isTauriRuntime()) return;
    void getCurrentWindow().close().catch(() => {});
  };

  const refreshOverview = useCallback(
    async (checkService = false, isPoll = false): Promise<GatewayOverview | null> => {
      if (isPoll && (activeOverviewReqRef.current !== null || actionBusyRef.current)) {
        return null;
      }
      overviewReqCounterRef.current += 1;
      const reqId = overviewReqCounterRef.current;
      activeOverviewReqRef.current = reqId;
      overviewSeqRef.current += 1;
      const mySeq = overviewSeqRef.current;
      try {
        const next = await desktopApi.getOverview(checkService);
        if (overviewSeqRef.current === mySeq) {
          setOverview(next);
          return next;
        }
        return null;
      } catch (e) {
        if (!isPoll && overviewSeqRef.current === mySeq) {
          setActionError({ hint: "native.gateway", detail: String(e) });
        }
        return null;
      } finally {
        if (activeOverviewReqRef.current === reqId) {
          activeOverviewReqRef.current = null;
        }
      }
    },
    [],
  );
  refreshOverviewRef.current = refreshOverview;

  const clearUpdateCache = useCallback(() => {
    updateCheckSeqRef.current += 1;
    checkingUpdateRef.current = false;
    checkingUpdateKeyRef.current = "";
    updateCacheKeyRef.current = "";
    setCheckingUpdate(false);
    setUpdateCheck(null);
    setUpdateCheckedAt(0);
    setUpdateCheckError(null);
  }, []);

  const checkForMgyUpdate = useCallback(async (force = false) => {
    const expectedKey = currentUpdateKeyRef.current;
    if (!expectedKey) return;
    if (!force && checkingUpdateRef.current && checkingUpdateKeyRef.current === expectedKey) {
      return;
    }
    if (
      !force &&
      updateCheckRef.current &&
      updateCacheKeyRef.current === expectedKey &&
      Date.now() - updateCheckedAtRef.current < UPDATE_CACHE_TTL_MS
    ) {
      return;
    }

    updateCheckSeqRef.current += 1;
    const mySeq = updateCheckSeqRef.current;
    checkingUpdateRef.current = true;
    checkingUpdateKeyRef.current = expectedKey;
    setCheckingUpdate(true);
    setUpdateCheckError(null);
    try {
      const res = await desktopApi.checkMgyUpdate();
      if (
        updateCheckSeqRef.current !== mySeq ||
        currentUpdateKeyRef.current !== expectedKey
      ) {
        return;
      }
      updateCacheKeyRef.current = expectedKey;
      setUpdateCheck(res);
      setUpdateCheckedAt(Date.now());
      // 仅当本次成功检查的目标与原恢复失败目标为同一可执行文件时才清除恢复失败提示，防止自动回退探测到其他安装误清告警
      setUpdateRecoveryError((prev) =>
        prev && res.target_path && sameBinaryPath(prev.targetPath, res.target_path)
          ? null
          : prev,
      );
    } catch (e) {
      if (
        updateCheckSeqRef.current !== mySeq ||
        currentUpdateKeyRef.current !== expectedKey
      ) {
        return;
      }
      setUpdateCheckError(String(e));
    } finally {
      if (updateCheckSeqRef.current === mySeq) {
        checkingUpdateRef.current = false;
        checkingUpdateKeyRef.current = "";
        setCheckingUpdate(false);
      }
    }
  }, []);

  // 实际解析的 mgy 路径或版本变化时，自动作废旧更新缓存并终止在途检查回写
  useEffect(() => {
    if (!overview) return;
    if (prevUpdateKeyRef.current !== null && prevUpdateKeyRef.current !== currentUpdateKey) {
      clearUpdateCache();
    }
    prevUpdateKeyRef.current = currentUpdateKey;
  }, [overview, currentUpdateKey, clearUpdateCache]);

  // 启动后检测到 mgy 且支持 update.v1 时静默检查一次更新
  useEffect(() => {
    if (
      currentUpdateKey &&
      startupUpdateKeyRef.current !== currentUpdateKey &&
      overview?.mgy_found &&
      overview.capabilities.includes("update.v1")
    ) {
      startupUpdateKeyRef.current = currentUpdateKey;
      void checkForMgyUpdate(false);
    }
  }, [currentUpdateKey, overview?.mgy_found, overview?.capabilities, checkForMgyUpdate]);

  useEffect(() => {
    if (overview?.ownership === "stopped") {
      setExternalPendingRestart(false);
    }
  }, [overview?.ownership]);

  useEffect(() => {
    let disposed = false;
    void refreshOverview(true, false);

    let unlisten: (() => void) | null = null;
    // 先注册实时日志监听再拉取历史快照，并按 clearedBeforeSeqRef 过滤，消除初始化与清空竞态漏日志
    void (async () => {
      try {
        const fn = await desktopApi.onLog((entry) => {
          if (disposed || entry.seq < clearedBeforeSeqRef.current) return;
          setLogs((prev) => mergeLogsBySeq(prev, [entry]));
        });
        if (disposed) {
          fn();
          return;
        }
        unlisten = fn;
      } catch {
        // Ignore listener failure
      }
      try {
        const initial = await desktopApi.getLogs();
        if (!disposed) {
          const filtered = initial.filter((item) => item.seq >= clearedBeforeSeqRef.current);
          setLogs((prev) => mergeLogsBySeq(prev, filtered));
        }
      } catch {
        // Ignore initial fetch failure
      }
    })();

    const interval = window.setInterval(() => {
      void refreshOverview(false, true);
    }, 4000);

    const onFocus = () => {
      void refreshOverview(true, true);
    };
    window.addEventListener("focus", onFocus);

    return () => {
      disposed = true;
      window.clearInterval(interval);
      window.removeEventListener("focus", onFocus);
      if (unlisten) unlisten();
    };
  }, [refreshOverview]);

  const runAction = async (op: Exclude<ActiveOp, null>, fn: () => Promise<GatewayOverview>) => {
    if (actionBusyRef.current) return;
    actionBusyRef.current = true;
    setActiveOp(op);
    setActionError(null);
    overviewSeqRef.current += 1;
    activeOverviewReqRef.current = null;
    try {
      const next = await fn();
      overviewSeqRef.current += 1;
      setOverview(next);
      if (op === "start" || op === "restart" || op === "stop" || op === "takeover") {
        setExternalPendingRestart(false);
      }
    } catch (e) {
      setActionError({ hint: "native.gateway", detail: String(e) });
      await refreshOverview(false, false);
    } finally {
      actionBusyRef.current = false;
      setActiveOp(null);
    }
  };

  const handleUninstallService = async () => {
    if (actionBusyRef.current) return;
    actionBusyRef.current = true;
    setActiveOp("uninstall");
    setActionError(null);
    overviewSeqRef.current += 1;
    activeOverviewReqRef.current = null;
    try {
      await desktopApi.uninstallOsService();
      await refreshOverview(true, false);
    } catch (e) {
      setActionError({ hint: "native.gateway", detail: String(e) });
      await refreshOverview(true, false);
    } finally {
      actionBusyRef.current = false;
      setActiveOp(null);
    }
  };

  const runUpdateFlow = async (): Promise<UpdateApplyView> => {
    if (actionBusyRef.current) {
      throw new Error(t("native.busy"));
    }
    actionBusyRef.current = true;
    setActiveOp("update");
    setActionError(null);
    overviewSeqRef.current += 1;
    activeOverviewReqRef.current = null;
    updateCheckSeqRef.current += 1;
    const myUpdateSeq = updateCheckSeqRef.current;
    const startOverviewPath = overviewRef.current?.mgy_path ?? "";
    const expectedTargetPath =
      updateCheckRef.current?.target_path || startOverviewPath;
    const targetVersion =
      updateCheckRef.current?.current_version || overviewRef.current?.mgy_version || "";
    const targetTag =
      updateCheckRef.current?.tag || updateCheckRef.current?.release_tag || "";
    const expectedCheckId =
      updateCheckRef.current && updateCheckRef.current.check_id > 0
        ? updateCheckRef.current.check_id
        : undefined;
    try {
      // 传入规范目标路径、已检查当前版本、目标标签与检查请求 ID，确保更新按钮只安装界面所展示的版本
      const res = await desktopApi.applyMgyUpdate(
        expectedTargetPath || undefined,
        targetVersion || undefined,
        targetTag || undefined,
        expectedCheckId,
      );
      if (res.error_code === "check_invalidated") {
        clearUpdateCache();
        updateCheckRef.current = null;
      }
      if (res.error_code === "windows_recovery_failed") {
        setUpdateRecoveryError({
          targetPath: res.target_path || expectedTargetPath || startOverviewPath,
          message: res.message,
        });
      } else if (res.updated || res.up_to_date) {
        const verifiedPath = res.target_path || expectedTargetPath || startOverviewPath;
        setUpdateRecoveryError((prev) =>
          prev && verifiedPath && sameBinaryPath(prev.targetPath, verifiedPath)
            ? null
            : prev,
        );
      }
      const refreshed = await refreshOverview(false, false);
      const stillSameTarget =
        updateCheckSeqRef.current === myUpdateSeq &&
        (!startOverviewPath || (refreshed?.mgy_path ?? "") === startOverviewPath);

      if (stillSameTarget && (res.updated || res.up_to_date)) {
        const refreshedKey = refreshed?.mgy_found
          ? `${refreshed.mgy_path}|${refreshed.mgy_version}`
          : currentUpdateKeyRef.current;
        if (refreshedKey) {
          prevUpdateKeyRef.current = refreshedKey;
          startupUpdateKeyRef.current = refreshedKey;
          updateCacheKeyRef.current = refreshedKey;
        }
        setUpdateCheck({
          check_id: 0,
          current_version: res.latest_version || res.current_version,
          latest_version: res.latest_version || res.current_version,
          tag: "",
          release_tag: "",
          channel: "stable",
          up_to_date: true,
          update_available: false,
          install_source: res.install_source,
          upgrade_command: res.upgrade_command,
          release_url: "https://github.com/GHSaiMo/antigravity-mobile/releases/latest",
          target_path: expectedTargetPath,
          message: res.message,
        });
        setUpdateCheckedAt(Date.now());
      }
      if (stillSameTarget && res.updated && res.restart_required) {
        setExternalPendingRestart(true);
      } else if (stillSameTarget && res.updated) {
        setExternalPendingRestart(false);
      }
      return res;
    } finally {
      actionBusyRef.current = false;
      setActiveOp(null);
    }
  };

  const checkForDesktopUpdate = useCallback(async (force: boolean) => {
    if (checkingDesktopUpdateRef.current) return;
    checkingDesktopUpdateRef.current = true;
    const reqSeq = ++desktopCheckSeqRef.current;
    setCheckingDesktopUpdate(true);
    if (force) {
      setDesktopUpdateError(null);
      setDesktopUpdateApply(null);
    }
    try {
      const res = await desktopApi.checkDesktopUpdate(force);
      if (desktopCheckSeqRef.current !== reqSeq) return;
      setDesktopUpdate(res);
      setDesktopUpdateError(null);
    } catch (err) {
      if (desktopCheckSeqRef.current !== reqSeq) return;
      if (force) {
        setDesktopUpdateError(String(err));
      }
    } finally {
      checkingDesktopUpdateRef.current = false;
      if (desktopCheckSeqRef.current === reqSeq) {
        setCheckingDesktopUpdate(false);
      }
    }
  }, []);

  useEffect(() => {
    if (!isTauriRuntime()) return;
    let disposed = false;
    void desktopApi
      .getAppPreferences()
      .then((prefs) => {
        if (disposed) return;
        const saved = prefs.theme_mode;
        if (saved === "system" || saved === "light" || saved === "dark") {
          // 独立更新已确认回滚基线，即使水合前用户已提前点过切换按钮，写失败时也能回滚到真实磁盘主题
          if (!hasPersistedThemeSuccessRef.current) {
            confirmedThemeRef.current = saved;
          }
          if (!userChangedThemeRef.current) {
            setThemeMode(saved);
          }
        } else if (!userChangedThemeRef.current) {
          const localSaved = localStorage.getItem("mgy-desktop-theme");
          if (localSaved === "light" || localSaved === "dark") {
            void desktopApi
              .setThemePreference(localSaved)
              .then(() => {
                hasPersistedThemeSuccessRef.current = true;
                confirmedThemeRef.current = localSaved;
              })
              .catch(() => {});
          }
        }
        const savedLang = prefs.language;
        if (isLanguageMode(savedLang) && !hasPersistedLanguageSuccessRef.current) {
          confirmedLanguageRef.current = savedLang;
        }
        if (!userChangedLanguageRef.current) {
          changeLanguage(isLanguageMode(savedLang) ? savedLang : getLanguageMode(), false);
        }
      })
      .catch(() => {});
    void desktopApi
      .getCachedDesktopUpdate()
      .then((cached) => {
        if (!disposed && cached) {
          setDesktopUpdate(cached);
        }
      })
      .catch(() => {})
      .finally(() => {
        if (!disposed) {
          void checkForDesktopUpdate(false);
        }
      });
    return () => {
      disposed = true;
    };
  }, [checkForDesktopUpdate, changeLanguage]);

  // 当探测到的 mgy 丢失、路径变化或版本探针不再匹配时，立即清除安装就绪提示
  useEffect(() => {
    if (!mgyInstallNotice) return;
    if (
      !overview?.mgy_found ||
      !overview.mgy_version ||
      overview.mgy_version !== mgyInstallNotice.installedVersion ||
      !sameBinaryPath(overview.mgy_path, mgyInstallNotice.targetPath)
    ) {
      setMgyInstallNotice(null);
    }
  }, [mgyInstallNotice, overview?.mgy_found, overview?.mgy_path, overview?.mgy_version]);

  const runInstallOfficialMgy = async (): Promise<MgyInstallView> => {
    if (
      actionBusyRef.current ||
      remoteOps.installing_mgy ||
      remoteOps.updating_mgy ||
      remoteOps.updating_desktop
    ) {
      throw new Error(t("native.busy"));
    }
    actionBusyRef.current = true;
    setActiveOp("install_mgy");
    setActionError(null);
    setMgyInstallNotice(null);
    setMgyDownloadProgress(null);
    try {
      const synced = await settingsQueue.drainPrefsForAdopt();
      if (!synced) {
        const msg = t("app.error.installMgySyncFailed");
        setActionError(msg);
        throw new Error(msg);
      }
      const res = await desktopApi.installOfficialMgy();
      clearUpdateCache();
      applyAdoptedSnapshotIdempotent({
        prefs: res.adopted_prefs,
        window_session: res.adopted_window_session,
        write_gen: res.adopted_prefs_write_gen,
        stage_gen: res.adopted_prefs_stage_gen,
      });
      const refreshed = await refreshOverview(false, false);
      if (
        refreshed?.mgy_found &&
        refreshed.mgy_version &&
        refreshed.mgy_version === res.installed_version &&
        sameBinaryPath(refreshed.mgy_path, res.target_path)
      ) {
        setMgyInstallNotice({
          targetPath: res.target_path,
          installedVersion: res.installed_version,
        });
      }
      return res;
    } catch (err) {
      setActionError({ hint: "native.network", detail: String(err) });
      throw err;
    } finally {
      actionBusyRef.current = false;
      setActiveOp(null);
      setMgyDownloadProgress(null);
    }
  };

  const runDesktopUpdateFlow = async (): Promise<DesktopUpdateApplyView> => {
    const snap = desktopUpdateRef.current;
    if (!snap || !snap.update_available || snap.check_id <= 0) {
      throw new Error(t("app.error.desktopUpdateNotFound"));
    }
    if (
      actionBusyRef.current ||
      remoteOps.installing_mgy ||
      remoteOps.updating_mgy ||
      remoteOps.updating_desktop
    ) {
      throw new Error(t("native.busy"));
    }
    actionBusyRef.current = true;
    setActiveOp("update_desktop");
    setActionError(null);
    setDesktopUpdateApply(null);
    setDesktopDownloadProgress(null);
    let keepLockedForExit = false;
    let invokedBackendApply = false;
    try {
      const readyForUpgrade = (await flushLanguage()) && (await settingsQueue.drainAllForUpgrade());
      if (!readyForUpgrade) {
        const msg = t("app.error.desktopUpdateBlockedUnsaved");
        setActionError(msg);
        throw new Error(msg);
      }
      invokedBackendApply = true;
      const res = await desktopApi.applyDesktopUpdate(snap.check_id, snap.release_tag);
      setDesktopUpdateApply(res);
      if (res.started) {
        keepLockedForExit = true;
      } else {
        if (res.error_code === "check_invalidated") {
          setDesktopUpdate(null);
        }
        const ops = await desktopApi.getActiveOps().catch(() => null);
        reconcileCancelledDesktopQuitIfNeeded(ops?.last_cancelled_desktop_quit);
        await settingsQueue.reconcileAfterExternalFlush().catch(() => {});
      }
      return res;
    } catch (err) {
      if (invokedBackendApply) {
        const ops = await desktopApi.getActiveOps().catch(() => null);
        reconcileCancelledDesktopQuitIfNeeded(ops?.last_cancelled_desktop_quit);
        await settingsQueue.reconcileAfterExternalFlush().catch(() => {});
      }
      setActionError({ hint: "native.updateFailure", detail: String(err) });
      throw err;
    } finally {
      if (!keepLockedForExit) {
        actionBusyRef.current = false;
        setActiveOp(null);
        setDesktopDownloadProgress(null);
      }
    }
  };

  const switchTab = useCallback((next: TabId) => {
    setTab(next);
  }, []);

  const handleGoToSettings = (autoCheck = false) => {
    switchTab("settings");
    if (autoCheck) {
      setSettingsCheckNonce((n) => n + 1);
    }
  };

  const handleClearLogs = async () => {
    const cutoff = await desktopApi.clearLogs();
    clearedBeforeSeqRef.current = Math.max(clearedBeforeSeqRef.current, cutoff);
    setLogs((prev) => prev.filter((item) => item.seq >= clearedBeforeSeqRef.current));
  };

  const handleStartGateway = () => void runAction("start", desktopApi.startGateway);
  const canStartGateway = Boolean(
    overview?.mgy_found &&
      overview.ownership !== "running_external" &&
      overview.ownership !== "running_managed",
  );

  const statusLabel = formatGatewayStatusLabel(overview);
  const isManagedOnline = Boolean(
    overview?.gateway_online && overview.ownership === "running_managed",
  );
  const isControlUnavailable = Boolean(overview?.control_endpoint_unavailable);
  const isExternalOnline = Boolean(
    (overview?.gateway_online || overview?.control_endpoint_unavailable) &&
      overview.ownership === "running_external",
  );
  const hasUpdateDot = Boolean(
    updateCheck?.update_available || desktopUpdate?.update_available,
  );
  const updateDotTitle =
    updateCheck?.update_available && desktopUpdate?.update_available
      ? tr("app.updateDot.both")
      : desktopUpdate?.update_available
        ? tr("app.updateDot.desktop")
        : tr("app.updateDot.mgy");
  const effectivePendingRestart = Boolean(
    overview?.config_pending_restart || externalPendingRestart,
  );

  const statusDotClass = isManagedOnline
    ? "dot dot-ok dot-live"
    : isExternalOnline || isControlUnavailable
      ? "dot dot-warn"
      : "dot dot-off";

  const overviewMeta = overview
    ? [
        overview.running_version
          ? `v${overview.running_version}`
          : overview.mgy_version
            ? `v${overview.mgy_version}`
            : "",
        overview.gateway_name,
      ]
        .filter(Boolean)
        .join(" · ")
    : "";

  const isMac = isMacOs();

  return (
    <div className={`app-shell${isMac ? " is-macos" : ""}`}>
      <aside className="sidebar-rail" data-tauri-drag-region>
        <div className="rail-brand" data-tauri-drag-region title="Multigravity Desktop">
          <img className="rail-brand-mark" src={multigravityLogo} alt="Multigravity" />
        </div>

        <nav className="rail-nav" aria-label={tr("nav.ariaLabel")}>
          <button
            className={`rail-nav-btn ${tab === "overview" ? "active" : ""}`}
            onClick={() => switchTab("overview")}
          >
            <Activity size={16} />
            <span>{tr("nav.overview")}</span>
          </button>
          <button
            className={`rail-nav-btn ${tab === "pair" ? "active" : ""}`}
            onClick={() => switchTab("pair")}
          >
            <QrCode size={16} />
            <span>{tr("nav.pair")}</span>
          </button>
          <button
            className={`rail-nav-btn ${tab === "devices" ? "active" : ""}`}
            onClick={() => switchTab("devices")}
          >
            <Smartphone size={16} />
            <span>{tr("nav.devices")}</span>
          </button>
          <button
            className={`rail-nav-btn ${tab === "logs" ? "active" : ""}`}
            onClick={() => switchTab("logs")}
          >
            <Terminal size={16} />
            <span>{tr("nav.logs")}</span>
          </button>
          <button
            className={`rail-nav-btn ${tab === "settings" ? "active" : ""}`}
            onClick={() => switchTab("settings")}
          >
            <Settings size={16} />
            <span>{tr("nav.settings")}</span>
            {hasUpdateDot && <span className="rail-update-dot" title={updateDotTitle} />}
          </button>
        </nav>

        <div className="rail-footer">
          <button
            className="btn btn-ghost btn-icon"
            title={themeTitle}
            aria-label={themeTitle}
            onClick={cycleTheme}
          >
            {themeMode === "system" ? (
              <Monitor size={14} />
            ) : themeMode === "light" ? (
              <Sun size={14} />
            ) : (
              <Moon size={14} />
            )}
          </button>
          <span className="rail-ver mono">{appVersion}</span>
        </div>
      </aside>

      <main className="main-pane">
        <div className="window-dragbar" data-tauri-drag-region>
          {!isMac && (
            <div className="win-ctrls" aria-label={tr("app.win.controlsAria")}>
              <button
                className="win-ctrl"
                title={tr("app.win.minimize")}
                aria-label={tr("app.win.minimize")}
                onClick={handleMinimize}
              >
                <Minus size={13} />
              </button>
              <button
                className="win-ctrl"
                title={isMaximized ? tr("app.win.restore") : tr("app.win.maximize")}
                aria-label={isMaximized ? tr("app.win.restore") : tr("app.win.maximize")}
                onClick={handleToggleMaximize}
              >
                {isMaximized ? <RestoreIcon size={11} /> : <Square size={11} />}
              </button>
              <button
                className="win-ctrl win-ctrl-close"
                title={tr("app.win.closeToTray")}
                aria-label={tr("app.win.closeToTray")}
                onClick={handleCloseToTray}
              >
                <X size={13} />
              </button>
            </div>
          )}
        </div>

        <header className="page-header">
          <div style={{ minWidth: 0 }}>
            <h1 className="page-title">{tr(TAB_TITLE_KEYS[tab])}</h1>
            {tab === "overview" && (
              <div className="page-subtitle">
                <span className={statusDotClass} />
                <span>{statusLabel}</span>
                {overviewMeta && (
                  <>
                    <span style={{ color: "var(--text-muted)" }}>·</span>
                    <span className="mono" style={{ color: "var(--text-muted)" }}>
                      {overviewMeta}
                    </span>
                  </>
                )}
              </div>
            )}
          </div>

          {tab === "overview" && (
            <div className="page-header-actions">
              {overview?.ownership === "running_managed" ? (
                <>
                  <button
                    className="btn"
                    disabled={busy}
                    onClick={() => void runAction("restart", desktopApi.restartGateway)}
                  >
                    {activeOp === "restart" ? (
                      <Loader2 size={13} className="spin" />
                    ) : (
                      <RotateCw size={13} />
                    )}
                    {activeOp === "restart" ? tr("gateway.action.restarting") : tr("gateway.action.restart")}
                  </button>
                  <button
                    className="btn btn-danger"
                    disabled={busy}
                    onClick={() => void runAction("stop", desktopApi.stopGateway)}
                  >
                    {activeOp === "stop" ? (
                      <Loader2 size={13} className="spin" />
                    ) : (
                      <Square size={11} />
                    )}
                    {activeOp === "stop" ? tr("gateway.action.stopping") : tr("gateway.action.stop")}
                  </button>
                </>
              ) : (
                <button
                  className="btn btn-primary"
                  disabled={busy || !canStartGateway}
                  onClick={handleStartGateway}
                >
                  {activeOp === "start" ? (
                    <Loader2 size={13} className="spin" />
                  ) : (
                    <Play size={11} className="btn-start-icon" />
                  )}
                  {activeOp === "start" ? tr("gateway.action.starting") : tr("gateway.action.start")}
                </button>
              )}
            </div>
          )}
        </header>

        <div className="content-scroll">
          {updateRecoveryError && (
            <div className="banner banner-danger">
              <div className="banner-body">
                <div>
                  <div className="banner-title">{tr("app.banner.recoveryFailed")}</div>
                  <div className="banner-desc"><NativeMessage hint="native.recovery" detail={updateRecoveryError.message} /></div>
                </div>
              </div>
              <button
                className="btn btn-sm btn-ghost"
                onClick={() => setUpdateRecoveryError(null)}
              >
                {tr("common.close")}
              </button>
            </div>
          )}

          {mgyInstallNotice && (
            <div className="banner banner-ok">
              <div className="banner-body">
                <div>
                  <div className="banner-title">{tr("app.banner.mgyReady")}</div>
                  <div className="banner-desc">{tr("native.installed", { version: mgyInstallNotice.installedVersion, path: mgyInstallNotice.targetPath })}</div>
                </div>
              </div>
              <button
                className="btn btn-sm btn-ghost"
                onClick={() => setMgyInstallNotice(null)}
              >
                {tr("common.close")}
              </button>
            </div>
          )}

          {actionError && (
            <div className="banner banner-danger">
              <div className="banner-body">
                <div>
                  <div className="banner-title">{tr("app.banner.actionFailed")}</div>
                  <div className="banner-desc">
                    {typeof actionError === "string" ? actionError : <NativeMessage {...actionError} />}
                  </div>
                </div>
              </div>
              <button
                className="btn btn-sm btn-ghost"
                onClick={() => setActionError(null)}
              >
                {tr("common.close")}
              </button>
            </div>
          )}

          <div
            key={tab}
            className={`page-stage${tab === "logs" ? " page-stage-fill" : ""}`}
          >
            {tab === "overview" && (
              <OverviewPage
                overview={overview}
                busy={busy}
                installingMgy={effectiveInstallingMgy}
                mgyDownloadProgress={effectiveInstallingMgy ? mgyDownloadProgress : null}
                desktopUpdate={
                  desktopUpdate?.update_available &&
                  dismissedDesktopTag !== desktopUpdate.release_tag
                    ? desktopUpdate
                    : null
                }
                onDismissDesktopUpdate={(tag) => setDismissedDesktopTag(tag)}
                onInstallMgy={() => void runInstallOfficialMgy().catch(() => {})}
                onTakeover={() => void runAction("takeover", desktopApi.takeoverExternalGateway)}
                onUninstallService={() => void handleUninstallService()}
                onGoToSettings={handleGoToSettings}
                onGoToDevices={() => switchTab("devices")}
              />
            )}
            {tab === "pair" && (
              <PairPage
                overview={overview}
                busy={busy}
                canStartGateway={canStartGateway}
                startingGateway={activeOp === "start"}
                getWindowSessionId={getWindowSessionId}
                onStartGateway={handleStartGateway}
                onPaired={() => void refreshOverview(false, false)}
              />
            )}
            {tab === "devices" && (
              <DevicesPage
                overview={overview}
                onGoToPair={() => switchTab("pair")}
                onGoToUpdate={() => handleGoToSettings(true)}
                onDevicesChanged={() => void refreshOverview(false, false)}
              />
            )}
            {tab === "logs" && (
              <LogsPage
                logs={logs}
                gatewayOnline={Boolean(
                  overview?.gateway_online ||
                    (overview?.control_endpoint_unavailable &&
                      overview.ownership === "running_managed"),
                )}
                busy={busy}
                canStartGateway={canStartGateway}
                startingGateway={activeOp === "start"}
                onStartGateway={handleStartGateway}
                onClear={() => void handleClearLogs()}
              />
            )}
            {tab === "settings" && (
              <SettingsPage
                overview={overview}
                busy={busy}
                installingMgy={effectiveInstallingMgy}
                updatingMgy={effectiveUpdatingMgy}
                applyingDesktopUpdate={effectiveUpdatingDesktop}
                mgyDownloadProgress={effectiveInstallingMgy ? mgyDownloadProgress : null}
                desktopDownloadProgress={
                  effectiveUpdatingDesktop ? desktopDownloadProgress : null
                }
                settingsQueue={settingsQueue}
                languageMode={languageMode}
                onChangeLanguage={(mode) => changeLanguage(mode, true)}
                appVersion={appVersion}
                desktopUpdate={desktopUpdate}
                checkingDesktopUpdate={checkingDesktopUpdate}
                desktopUpdateError={desktopUpdateError}
                desktopUpdateApply={desktopUpdateApply}
                updateCheck={updateCheck}
                updateCheckedAt={updateCheckedAt}
                checkingUpdate={checkingUpdate}
                updateCheckError={updateCheckError}
                autoCheckNonce={settingsCheckNonce}
                pendingRestart={effectivePendingRestart}
                onCheckDesktopUpdate={(force) => void checkForDesktopUpdate(force)}
                onApplyDesktopUpdate={() => runDesktopUpdateFlow()}
                onInstallMgy={() => runInstallOfficialMgy()}
                onCheckUpdate={(force) => void checkForMgyUpdate(force)}
                onApplyUpdate={() => runUpdateFlow()}
                onClearUpdateCache={clearUpdateCache}
                onRegisterEnvSync={(cb) => {
                  envSyncedCallbackRef.current = cb;
                }}
                onRegisterPrefsSync={(cb) => {
                  prefsSyncedCallbackRef.current = cb;
                }}
                onRestart={() => void runAction("restart", desktopApi.restartGateway)}
              />
            )}
          </div>
        </div>
      </main>
    </div>
  );
}
