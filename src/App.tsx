import { useCallback, useEffect, useRef, useState } from "react";
import { getCurrentWindow } from "@tauri-apps/api/window";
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
import { SettingsSaveQueue } from "./lib/settingsQueue";
import type {
  GatewayOverview,
  LogEntry,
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
type ActiveOp = "start" | "stop" | "restart" | "takeover" | "uninstall" | "update" | null;

const TAB_TITLES: Record<TabId, string> = {
  overview: "运行总览",
  pair: "扫码配对",
  devices: "已配对设备",
  logs: "实时日志",
  settings: "设置",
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
  if (!overview) return "已停止";
  if (overview.control_endpoint_unavailable) {
    return overview.ownership === "running_managed"
      ? "托管运行中（控制端点不可用）"
      : "外部实例运行中（控制端点不可用）";
  }
  if (!overview.gateway_online) return "已停止";
  return overview.ownership === "running_managed" ? "托管运行中" : "外部实例运行中";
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
  const [tab, setTab] = useState<TabId>("overview");
  const [overview, setOverview] = useState<GatewayOverview | null>(null);
  const [logs, setLogs] = useState<LogEntry[]>([]);
  const [activeOp, setActiveOp] = useState<ActiveOp>(null);
  const [actionError, setActionError] = useState<string | null>(null);
  const [appVersion, setAppVersion] = useState<string>("0.1.0");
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
            throw new Error("无效的文档会话 ID");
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
  const busy = activeOp !== null;

  overviewRef.current = overview;
  updateCheckRef.current = updateCheck;
  updateCheckedAtRef.current = updateCheckedAt;
  const currentUpdateKey = overview?.mgy_found
    ? `${overview.mgy_path}|${overview.mgy_version}`
    : "";
  currentUpdateKeyRef.current = currentUpdateKey;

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
    if (isTauriRuntime()) {
      void desktopApi
        .onPrepareQuit((reqId) => {
          if (disposed) return;
          void (async () => {
            settingsQueue.beginQuitPrepare(reqId);
            let handedOff = false;
            try {
              await settingsQueue.ensureHydrated();
              handedOff = await settingsQueue.syncStagedNow();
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
    };
  }, [getWindowSessionId, settingsQueue]);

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
        if (!settingsQueue.hasPendingWork()) {
          return;
        }
        event.preventDefault();
        const closeFlow = (async () => {
          await Promise.race([
            settingsQueue.drainAll().catch(() => false),
            new Promise<boolean>((resolve) => window.setTimeout(() => resolve(false), 1500)),
          ]);
          const handedOff = await Promise.race([
            settingsQueue.syncStagedNow().catch(() => false),
            new Promise<boolean>((resolve) => window.setTimeout(() => resolve(false), 2000)),
          ]);
          if (handedOff) {
            await win.destroy().catch(() => {});
          } else {
            setTab("settings");
            setActionError(
              "有尚未交给后台确认的设置更改，为防数据丢失已取消关闭窗口，请稍候或点击重试保存后再关闭。",
            );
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
  }, [settingsQueue]);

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

  const cycleTheme = () => {
    setThemeMode((prev) =>
      prev === "system" ? "light" : prev === "light" ? "dark" : "system",
    );
  };

  const themeTitle =
    themeMode === "system"
      ? "外观：跟随系统（点击切换浅色）"
      : themeMode === "light"
        ? "外观：浅色（点击切换深色）"
        : "外观：深色（点击切换跟随系统）";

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
          setActionError(String(e));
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
      setActionError(String(e));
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
      setActionError(String(e));
      await refreshOverview(true, false);
    } finally {
      actionBusyRef.current = false;
      setActiveOp(null);
    }
  };

  const runUpdateFlow = async (): Promise<UpdateApplyView> => {
    if (actionBusyRef.current) {
      throw new Error("当前有其他操作正在执行，请稍候。");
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
  const hasUpdateDot = Boolean(updateCheck?.update_available);
  const effectivePendingRestart = Boolean(
    overview?.config_pending_restart || externalPendingRestart,
  );

  const statusDotClass = isManagedOnline
    ? "dot dot-ok dot-live"
    : isExternalOnline || isControlUnavailable
      ? "dot dot-warn"
      : "dot dot-off";

  const displayBindHost = overview
    ? overview.effective_bind_host.trim() || "0.0.0.0"
    : "";
  const overviewMeta = overview
    ? [
        `${displayBindHost}:${overview.listen_port}`,
        overview.running_version ? `v${overview.running_version}` : overview.mgy_version ? `v${overview.mgy_version}` : "",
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

        <nav className="rail-nav" aria-label="主导航">
          <button
            className={`rail-nav-btn ${tab === "overview" ? "active" : ""}`}
            onClick={() => switchTab("overview")}
          >
            <Activity size={16} />
            <span>总览</span>
          </button>
          <button
            className={`rail-nav-btn ${tab === "pair" ? "active" : ""}`}
            onClick={() => switchTab("pair")}
          >
            <QrCode size={16} />
            <span>配对</span>
          </button>
          <button
            className={`rail-nav-btn ${tab === "devices" ? "active" : ""}`}
            onClick={() => switchTab("devices")}
          >
            <Smartphone size={16} />
            <span>设备</span>
          </button>
          <button
            className={`rail-nav-btn ${tab === "logs" ? "active" : ""}`}
            onClick={() => switchTab("logs")}
          >
            <Terminal size={16} />
            <span>日志</span>
          </button>
          <button
            className={`rail-nav-btn ${tab === "settings" ? "active" : ""}`}
            onClick={() => switchTab("settings")}
          >
            <Settings size={16} />
            <span>设置</span>
            {hasUpdateDot && <span className="rail-update-dot" title="发现 mgy 新版本" />}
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
            <div className="win-ctrls" aria-label="窗口控制">
              <button
                className="win-ctrl"
                title="最小化"
                aria-label="最小化"
                onClick={handleMinimize}
              >
                <Minus size={13} />
              </button>
              <button
                className="win-ctrl"
                title={isMaximized ? "还原窗口" : "最大化"}
                aria-label={isMaximized ? "还原窗口" : "最大化"}
                onClick={handleToggleMaximize}
              >
                {isMaximized ? <RestoreIcon size={11} /> : <Square size={11} />}
              </button>
              <button
                className="win-ctrl win-ctrl-close"
                title="关闭窗口并驻留托盘"
                aria-label="关闭窗口并驻留托盘"
                onClick={handleCloseToTray}
              >
                <X size={13} />
              </button>
            </div>
          )}
        </div>

        <header className="page-header">
          <div style={{ minWidth: 0 }}>
            <h1 className="page-title">{TAB_TITLES[tab]}</h1>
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
                    {activeOp === "restart" ? "正在重启…" : "重启"}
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
                    {activeOp === "stop" ? "正在停止…" : "停止"}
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
                  {activeOp === "start" ? "正在启动…" : "启动网关"}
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
                  <div className="banner-title">更新中断且原 mgy 程序自动恢复失败</div>
                  <div className="banner-desc">{updateRecoveryError.message}</div>
                </div>
              </div>
              <button
                className="btn btn-sm btn-ghost"
                onClick={() => setUpdateRecoveryError(null)}
              >
                关闭
              </button>
            </div>
          )}

          {actionError && (
            <div className="banner banner-danger">
              <div className="banner-body">
                <div>
                  <div className="banner-title">操作未能完成</div>
                  <div className="banner-desc">{actionError}</div>
                </div>
              </div>
              <button
                className="btn btn-sm btn-ghost"
                onClick={() => setActionError(null)}
              >
                关闭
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
                settingsQueue={settingsQueue}
                updateCheck={updateCheck}
                updateCheckedAt={updateCheckedAt}
                checkingUpdate={checkingUpdate}
                updateCheckError={updateCheckError}
                autoCheckNonce={settingsCheckNonce}
                pendingRestart={effectivePendingRestart}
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
