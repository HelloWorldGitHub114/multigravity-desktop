import { useCallback, useEffect, useRef, useState } from "react";
import {
  Activity,
  ExternalLink,
  Moon,
  Play,
  QrCode,
  RotateCw,
  Settings,
  Smartphone,
  Square,
  Sun,
  Terminal,
} from "lucide-react";
import { desktopApi } from "./lib/api";
import type { GatewayOverview, LogEntry } from "./lib/types";
import { OverviewPage } from "./pages/OverviewPage";
import { PairPage } from "./pages/PairPage";
import { DevicesPage } from "./pages/DevicesPage";
import { LogsPage } from "./pages/LogsPage";
import { SettingsPage } from "./pages/SettingsPage";

type TabId = "overview" | "pair" | "devices" | "logs" | "settings";

const TAB_TITLES: Record<TabId, string> = {
  overview: "运行总览",
  pair: "扫码配对",
  devices: "已配对设备",
  logs: "实时日志",
  settings: "设置",
};

function BrandIcon() {
  return (
    <svg className="brand-mark" viewBox="0 0 128 128" aria-hidden="true">
      <rect x="8" y="8" width="112" height="112" rx="28" fill="#1E3A8A" />
      <rect x="14" y="14" width="100" height="100" rx="22" fill="#2563EB" />
      <path d="M28 84 L56 34 L72 34 L100 84 L83 84 L64 49 L45 84 Z" fill="#FFFFFF" />
      <rect x="46" y="76" width="36" height="11" rx="5.5" fill="#38BDF8" />
      <circle cx="94" cy="34" r="10" fill="#1E3A8A" />
      <circle cx="94" cy="34" r="7" fill="#10B981" />
    </svg>
  );
}

function mergeLogsBySeq(existing: LogEntry[], incoming: LogEntry[]): LogEntry[] {
  const bySeq = new Map<number, LogEntry>();
  for (const item of existing) bySeq.set(item.seq, item);
  for (const item of incoming) bySeq.set(item.seq, item);
  const sorted = Array.from(bySeq.values()).sort((a, b) => a.seq - b.seq);
  return sorted.length > 2000 ? sorted.slice(sorted.length - 2000) : sorted;
}

export function App() {
  const [tab, setTab] = useState<TabId>("overview");
  const [overview, setOverview] = useState<GatewayOverview | null>(null);
  const [logs, setLogs] = useState<LogEntry[]>([]);
  const [busy, setBusy] = useState(false);
  const [actionError, setActionError] = useState<string | null>(null);
  const [theme, setTheme] = useState<"light" | "dark">(() => {
    const saved = localStorage.getItem("mgy-desktop-theme");
    if (saved === "dark" || saved === "light") return saved;
    return window.matchMedia("(prefers-color-scheme: dark)").matches ? "dark" : "light";
  });

  // 防止轮询堆积以及旧请求乱序覆盖最新状态
  const overviewSeqRef = useRef(0);
  const overviewInFlightRef = useRef(false);
  const actionBusyRef = useRef(false);

  useEffect(() => {
    document.documentElement.setAttribute("data-theme", theme);
    localStorage.setItem("mgy-desktop-theme", theme);
  }, [theme]);

  const refreshOverview = useCallback(async (checkService = false, isPoll = false) => {
    if (isPoll && (overviewInFlightRef.current || actionBusyRef.current)) {
      return;
    }
    overviewSeqRef.current += 1;
    const mySeq = overviewSeqRef.current;
    overviewInFlightRef.current = true;
    try {
      const next = await desktopApi.getOverview(checkService);
      if (overviewSeqRef.current === mySeq) {
        setOverview(next);
      }
    } catch (e) {
      if (!isPoll && overviewSeqRef.current === mySeq) {
        setActionError(String(e));
      }
    } finally {
      if (overviewSeqRef.current === mySeq) {
        overviewInFlightRef.current = false;
      }
    }
  }, []);

  useEffect(() => {
    let disposed = false;
    void refreshOverview(true, false);
    void desktopApi
      .getLogs()
      .then((initial) => {
        if (!disposed) {
          setLogs((prev) => mergeLogsBySeq(prev, initial));
        }
      })
      .catch(() => {});

    let unlisten: (() => void) | null = null;
    void desktopApi
      .onLog((entry) => {
        if (disposed) return;
        setLogs((prev) => mergeLogsBySeq(prev, [entry]));
      })
      .then((fn) => {
        if (disposed) {
          fn();
        } else {
          unlisten = fn;
        }
      });

    const interval = window.setInterval(() => {
      void refreshOverview(false, true);
    }, 4000);

    return () => {
      disposed = true;
      window.clearInterval(interval);
      if (unlisten) unlisten();
    };
  }, [refreshOverview]);

  const runAction = async (fn: () => Promise<GatewayOverview>) => {
    if (actionBusyRef.current) return;
    actionBusyRef.current = true;
    setBusy(true);
    setActionError(null);
    // 递增序号，丢弃动作开始前已发出的陈旧轮询结果
    overviewSeqRef.current += 1;
    try {
      const next = await fn();
      overviewSeqRef.current += 1;
      setOverview(next);
    } catch (e) {
      setActionError(String(e));
      await refreshOverview(false, false);
    } finally {
      actionBusyRef.current = false;
      setBusy(false);
    }
  };

  const handleUninstallService = async () => {
    if (actionBusyRef.current) return;
    actionBusyRef.current = true;
    setBusy(true);
    setActionError(null);
    try {
      await desktopApi.uninstallOsService();
      await refreshOverview(true, false);
    } catch (e) {
      setActionError(String(e));
      await refreshOverview(true, false);
    } finally {
      actionBusyRef.current = false;
      setBusy(false);
    }
  };

  const handleClearLogs = async () => {
    await desktopApi.clearLogs();
    setLogs([]);
  };

  const statusDotClass = overview?.gateway_online
    ? overview.ownership === "running_managed"
      ? "dot-ok"
      : "dot-warn"
    : "dot-off";

  const statusLabel = overview?.gateway_online
    ? overview.ownership === "running_managed"
      ? "受管在线"
      : "外部实例"
    : "网关离线";

  return (
    <div className="app-shell">
      <aside className="sidebar">
        <div className="brand">
          <BrandIcon />
          <div className="brand-meta">
            <div className="brand-title">Multigravity</div>
            <div className="brand-sub">
              <span className={`dot ${statusDotClass}`} />
              <span>{statusLabel}</span>
            </div>
          </div>
        </div>

        <nav className="nav-list" aria-label="主导航">
          <button
            className={`nav-item ${tab === "overview" ? "active" : ""}`}
            onClick={() => setTab("overview")}
          >
            <Activity size={16} />
            <span>运行总览</span>
          </button>
          <button
            className={`nav-item ${tab === "pair" ? "active" : ""}`}
            onClick={() => setTab("pair")}
          >
            <QrCode size={16} />
            <span>扫码配对</span>
          </button>
          <button
            className={`nav-item ${tab === "devices" ? "active" : ""}`}
            onClick={() => setTab("devices")}
          >
            <Smartphone size={16} />
            <span>已配对设备</span>
            {overview?.paired_device_count !== null &&
              overview?.paired_device_count !== undefined && (
                <span className="nav-badge">{overview.paired_device_count}</span>
              )}
          </button>
          <button
            className={`nav-item ${tab === "logs" ? "active" : ""}`}
            onClick={() => setTab("logs")}
          >
            <Terminal size={16} />
            <span>实时日志</span>
          </button>
          <button
            className={`nav-item ${tab === "settings" ? "active" : ""}`}
            onClick={() => setTab("settings")}
          >
            <Settings size={16} />
            <span>设置</span>
          </button>
        </nav>

        <div className="sidebar-footer">
          <span className="version-caption mono">v0.1.0</span>
          <button
            className="btn btn-ghost btn-icon"
            title={theme === "dark" ? "切换浅色模式" : "切换深色模式"}
            onClick={() => setTheme((t) => (t === "dark" ? "light" : "dark"))}
          >
            {theme === "dark" ? <Sun size={15} /> : <Moon size={15} />}
          </button>
        </div>
      </aside>

      <main className="main-pane">
        <header className="topbar">
          <h1 className="topbar-title">{TAB_TITLES[tab]}</h1>

          <div className="topbar-actions">
            {overview?.gateway_online && (
              <button
                className="btn"
                onClick={() => desktopApi.openExternalUrl(overview.workbench_url)}
              >
                <ExternalLink size={14} />
                打开工作台
              </button>
            )}

            {overview?.ownership === "running_managed" ? (
              <>
                <button
                  className="btn"
                  disabled={busy}
                  onClick={() => void runAction(desktopApi.restartGateway)}
                >
                  <RotateCw size={14} />
                  重启
                </button>
                <button
                  className="btn btn-danger"
                  disabled={busy}
                  onClick={() => void runAction(desktopApi.stopGateway)}
                >
                  <Square size={13} />
                  停止
                </button>
              </>
            ) : (
              <button
                className="btn btn-primary"
                disabled={busy || !overview?.mgy_found || overview?.ownership === "running_external"}
                onClick={() => void runAction(desktopApi.startGateway)}
              >
                <Play size={14} />
                {busy ? "处理中..." : "启动网关"}
              </button>
            )}
          </div>
        </header>

        <div className="content-scroll">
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

          {tab === "overview" && (
            <OverviewPage
              overview={overview}
              busy={busy}
              onRefresh={() => void refreshOverview(true, false)}
              onTakeover={() => void runAction(desktopApi.takeoverExternalGateway)}
              onUninstallService={() => void handleUninstallService()}
              onGoToSettings={() => setTab("settings")}
            />
          )}
          {tab === "pair" && (
            <PairPage
              overview={overview}
              onStartGateway={() => void runAction(desktopApi.startGateway)}
              onPaired={() => void refreshOverview(false, false)}
            />
          )}
          {tab === "devices" && (
            <DevicesPage
              overview={overview}
              onGoToPair={() => setTab("pair")}
              onDevicesChanged={() => void refreshOverview(false, false)}
            />
          )}
          {tab === "logs" && <LogsPage logs={logs} onClear={() => void handleClearLogs()} />}
          {tab === "settings" && (
            <SettingsPage
              overview={overview}
              busy={busy}
              onSaved={() => void refreshOverview(false, false)}
              onRestart={() => void runAction(desktopApi.restartGateway)}
              onStopGateway={() => void runAction(desktopApi.stopGateway)}
            />
          )}
        </div>
      </main>
    </div>
  );
}
