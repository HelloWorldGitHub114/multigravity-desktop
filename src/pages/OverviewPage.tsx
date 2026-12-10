import { useEffect, useState } from "react";
import {
  AlertTriangle,
  Check,
  ChevronRight,
  Copy,
  Cpu,
  ExternalLink,
  FileCode2,
  Folder,
  FolderOpen,
  Globe,
  Laptop,
  Lock,
  Package,
  Radio,
  Server,
  ShieldCheck,
  Smartphone,
  Terminal,
  Wifi,
  WifiOff,
} from "lucide-react";
import { formatGatewayStatusLabel } from "../App";
import { desktopApi } from "../lib/api";
import type { GatewayOverview } from "../lib/types";

interface Props {
  overview: GatewayOverview | null;
  busy: boolean;
  onTakeover: () => void;
  onUninstallService: () => void;
  onGoToSettings: (autoCheck?: boolean) => void;
  onGoToDevices: () => void;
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

function formatEndpointTypeLabel(epType: string): string {
  switch (epType.toLowerCase()) {
    case "relay":
      return "中继";
    case "lan":
      return "局域网";
    case "local":
      return "本机";
    default:
      return epType;
  }
}

function endpointPillClass(epType: string): string {
  switch (epType.toLowerCase()) {
    case "relay":
      return "pill-ok";
    case "lan":
      return "pill-indigo";
    default:
      return "pill-muted";
  }
}

function EndpointIcon({ epType }: { epType: string }) {
  switch (epType.toLowerCase()) {
    case "relay":
      return <Globe size={11} />;
    case "lan":
      return <Wifi size={11} />;
    default:
      return <Laptop size={11} />;
  }
}

export function OverviewPage({
  overview,
  busy,
  onTakeover,
  onUninstallService,
  onGoToSettings,
  onGoToDevices,
}: Props) {
  const [copiedKey, setCopiedKey] = useState<string | null>(null);
  const [confirmTakeover, setConfirmTakeover] = useState(false);
  const [confirmUninstall, setConfirmUninstall] = useState(false);

  useEffect(() => {
    setConfirmTakeover(false);
  }, [overview?.ownership, overview?.gateway_id, overview?.data_dir]);

  useEffect(() => {
    setConfirmUninstall(false);
  }, [
    overview?.service_installed,
    overview?.service_name,
    overview?.service_backend,
    overview?.data_dir,
  ]);

  const copyText = async (key: string, text: string) => {
    try {
      await navigator.clipboard.writeText(text);
      setCopiedKey(key);
      window.setTimeout(() => setCopiedKey(null), 1600);
    } catch {
      // Ignore clipboard failure
    }
  };

  if (!overview) {
    return (
      <div className="panel">
        <div className="empty-state">
          <div className="empty-title">正在读取本地网关状态…</div>
        </div>
      </div>
    );
  }

  const supportsStopV1 = overview.capabilities.includes("stop.v1");
  const statusLabel = formatGatewayStatusLabel(overview);
  const isManagedOnline = overview.gateway_online && overview.ownership === "running_managed";
  const isExternalOnline = overview.gateway_online && overview.ownership === "running_external";
  const isUpstreamConnected = overview.upstream_state === "connected";
  const gatewayMetaLine = [
    overview.running_version ? `v${overview.running_version}` : "",
    overview.gateway_name,
  ]
    .filter(Boolean)
    .join(" · ");

  return (
    <div>
      {!overview.mgy_found && (
        <div className="banner banner-danger">
          <div className="banner-body">
            <AlertTriangle size={17} style={{ color: "var(--danger)", flexShrink: 0, marginTop: 1 }} />
            <div>
              <div className="banner-title">未找到官方 mgy 可执行文件</div>
              <div className="banner-desc">
                请先在「设置」中指定本机 mgy 路径，或从官方 Releases 下载后放入程序同目录。
              </div>
            </div>
          </div>
          <button className="btn btn-sm" onClick={() => onGoToSettings(false)}>
            前往设置
          </button>
        </div>
      )}

      {overview.mgy_found && !overview.v1_ready && (
        <div className="banner banner-warn">
          <div className="banner-body">
            <AlertTriangle size={17} style={{ color: "var(--warn)", flexShrink: 0, marginTop: 1 }} />
            <div>
              <div className="banner-title">当前 mgy 版本较旧</div>
              <div className="banner-desc">
                升级官方 mgy 后即可使用扫码自动回执、离线设备管理、优雅停止与应用内更新。
              </div>
            </div>
          </div>
          <button className="btn btn-sm" onClick={() => onGoToSettings(true)}>
            前往更新
          </button>
        </div>
      )}

      {overview.ownership === "running_external" && (
        <div className="banner banner-warn">
          <div className="banner-body">
            <AlertTriangle size={17} style={{ color: "var(--warn)", flexShrink: 0, marginTop: 1 }} />
            <div>
              <div className="banner-title">检测到外部 mgy 实例正在运行</div>
              <div className="banner-desc">
                端口 {overview.listen_port} 正由外部进程{overview.service_running ? "（系统后台服务）" : ""}占用；可停止外部实例并切回由本桌面端托管。
              </div>
            </div>
          </div>
          <div style={{ display: "flex", gap: 6, flexShrink: 0, flexWrap: "wrap" }}>
            {!confirmTakeover ? (
              <button
                className="btn btn-sm"
                disabled={busy}
                onClick={() => setConfirmTakeover(true)}
              >
                停止并接管
              </button>
            ) : (
              <>
                <button
                  className="btn btn-sm btn-danger-solid"
                  disabled={busy}
                  onClick={() => {
                    setConfirmTakeover(false);
                    onTakeover();
                  }}
                >
                  确认接管
                </button>
                <button
                  className="btn btn-sm btn-ghost"
                  onClick={() => setConfirmTakeover(false)}
                >
                  取消
                </button>
              </>
            )}
          </div>
        </div>
      )}

      <div className="section">
        <div className="status-grid">
          <div className={`stat-card ${isManagedOnline ? "stat-card-live" : ""}`}>
            <div className="stat-head">
              <span className="stat-label">本地网关</span>
              <span
                className={`stat-icon ${
                  isManagedOnline
                    ? "stat-icon-ok"
                    : isExternalOnline
                      ? "stat-icon-warn"
                      : "stat-icon-muted"
                }`}
              >
                <Radio size={14} />
              </span>
            </div>
            <div
              className={`stat-value ${
                isManagedOnline
                  ? "stat-value-ok"
                  : isExternalOnline
                    ? "stat-value-warn"
                    : "stat-value-muted"
              }`}
            >
              <span
                className={`dot ${
                  isManagedOnline
                    ? "dot-ok dot-live"
                    : isExternalOnline
                      ? "dot-warn"
                      : "dot-off"
                }`}
              />
              {statusLabel}
            </div>
            <div className="stat-sub">
              <span className="stat-sub-line" title={`${overview.listen_host}:${overview.listen_port}`}>
                {overview.listen_host}:{overview.listen_port}
              </span>
              {gatewayMetaLine && (
                <span className="stat-sub-line" title={gatewayMetaLine}>
                  {gatewayMetaLine}
                </span>
              )}
            </div>
          </div>

          <div className={`stat-card ${isUpstreamConnected ? "stat-card-live" : ""}`}>
            <div className="stat-head">
              <span className="stat-label">Antigravity</span>
              <span
                className={`stat-icon ${
                  isUpstreamConnected
                    ? "stat-icon-ok"
                    : overview.gateway_online
                      ? "stat-icon-warn"
                      : "stat-icon-muted"
                }`}
              >
                <Cpu size={14} />
              </span>
            </div>
            <div
              className={`stat-value ${
                isUpstreamConnected
                  ? "stat-value-ok"
                  : overview.gateway_online
                    ? "stat-value-warn"
                    : "stat-value-muted"
              }`}
            >
              <span
                className={`dot ${
                  isUpstreamConnected
                    ? "dot-ok dot-live"
                    : overview.gateway_online
                      ? "dot-warn"
                      : "dot-off"
                }`}
              />
              {isUpstreamConnected
                ? "已连接"
                : overview.gateway_online
                  ? "未连接"
                  : "待启动"}
            </div>
            <div className="stat-sub">
              {isUpstreamConnected ? (
                <>
                  <span className="stat-sub-line">v{overview.upstream_version || "?"}</span>
                  <span className="stat-sub-line">端口 {overview.upstream_port}</span>
                </>
              ) : (
                <span
                  className="stat-sub-line"
                  title={
                    overview.gateway_online
                      ? overview.upstream_reason || "请确认 Antigravity 已启动"
                      : "启动网关后自动检测"
                  }
                >
                  {overview.gateway_online
                    ? overview.upstream_reason || "请确认 Antigravity 已启动"
                    : "启动网关后自动检测"}
                </span>
              )}
            </div>
          </div>

          <div className="stat-card">
            <div className="stat-head">
              <span className="stat-label">安全</span>
              <span className={`stat-icon ${overview.e2ee_enabled ? "stat-icon-ok" : "stat-icon-muted"}`}>
                {overview.e2ee_enabled ? <ShieldCheck size={14} /> : <Lock size={14} />}
              </span>
            </div>
            <div className={`stat-value ${overview.e2ee_enabled ? "stat-value-ok" : "stat-value-muted"}`}>
              {overview.e2ee_enabled ? "E2EE 已启用" : "本地模式"}
            </div>
            <div className="stat-sub">
              {overview.trust_lan ? "局域网免配对" : "局域网强制配对"}
            </div>
          </div>

          <button
            type="button"
            className="stat-card stat-card-clickable"
            onClick={onGoToDevices}
            title="查看与管理已配对设备"
          >
            <div className="stat-head">
              <span className="stat-label">已配对设备</span>
              <span className="stat-icon stat-icon-accent">
                <Smartphone size={14} />
              </span>
            </div>
            <div className="stat-value tabular">
              <span>
                {overview.paired_device_count !== null
                  ? `${overview.paired_device_count} 台`
                  : "—"}
              </span>
              <ChevronRight size={15} className="stat-arrow" />
            </div>
            <div className="stat-sub">管理授权设备</div>
          </button>
        </div>
      </div>

      <div className="section">
        <div className="section-header">
          <h2 className="section-title">访问端点</h2>
        </div>
        <div className="panel">
          {!overview.gateway_online ? (
            <div className="kv-row kv-row-offline">
              <div className="kv-left">
                <span className="row-icon-tile">
                  <WifiOff size={13} />
                </span>
                <span>网关未运行，启动后将显示本机、局域网与中继访问地址</span>
              </div>
            </div>
          ) : (
            <>
              <div className="kv-row">
                <div className="kv-left">
                  <span className="pill pill-accent" style={{ flexShrink: 0 }}>
                    <Laptop size={11} />
                    本机
                  </span>
                  <span className="kv-val mono" title={overview.workbench_url}>
                    {overview.workbench_url}
                  </span>
                </div>
                <div style={{ display: "flex", gap: 4, flexShrink: 0 }}>
                  <button
                    className="btn btn-sm btn-ghost"
                    onClick={() => copyText("local", overview.workbench_url)}
                  >
                    {copiedKey === "local" ? (
                      <Check size={13} className="pop-in" style={{ color: "var(--ok)" }} />
                    ) : (
                      <Copy size={13} />
                    )}
                    {copiedKey === "local" ? "已复制" : "复制"}
                  </button>
                  <button
                    className="btn btn-sm btn-ghost"
                    onClick={() => desktopApi.openExternalUrl(overview.workbench_url)}
                  >
                    <ExternalLink size={13} />
                    打开
                  </button>
                </div>
              </div>

              {overview.endpoints.map((ep) => (
                <div className="kv-row" key={`${ep.type}-${ep.url}`}>
                  <div className="kv-left">
                    <span className={`pill ${endpointPillClass(ep.type)}`} style={{ flexShrink: 0 }}>
                      <EndpointIcon epType={ep.type} />
                      {formatEndpointTypeLabel(ep.type)}
                    </span>
                    <span className="kv-val mono" title={ep.url}>
                      {ep.url}
                    </span>
                  </div>
                  <div style={{ display: "flex", gap: 4, flexShrink: 0 }}>
                    <button
                      className="btn btn-sm btn-ghost"
                      onClick={() => copyText(ep.url, ep.url)}
                    >
                      {copiedKey === ep.url ? (
                        <Check size={13} className="pop-in" style={{ color: "var(--ok)" }} />
                      ) : (
                        <Copy size={13} />
                      )}
                      {copiedKey === ep.url ? "已复制" : "复制"}
                    </button>
                    <button
                      className="btn btn-sm btn-ghost"
                      onClick={() => desktopApi.openExternalUrl(ep.url)}
                    >
                      <ExternalLink size={13} />
                      打开
                    </button>
                  </div>
                </div>
              ))}
            </>
          )}
        </div>
      </div>

      <div className="section">
        <div className="section-header">
          <h2 className="section-title">运行环境与路径</h2>
        </div>
        <div className="panel">
          <div className="kv-row">
            <div className="kv-left">
              <span className="row-icon-tile">
                <Package size={13} />
              </span>
              <span className="kv-key">安装方式</span>
              <span className="kv-val">
                {formatInstallSourceLabel(overview.install_source)}
                {overview.managed_pid ? ` · PID ${overview.managed_pid}` : ""}
              </span>
            </div>
          </div>
          <div className="kv-row">
            <div className="kv-left">
              <span className="row-icon-tile">
                <Terminal size={13} />
              </span>
              <span className="kv-key">mgy 程序</span>
              <span className="kv-val mono" title={overview.mgy_path || "未配置"}>
                {overview.mgy_path || "未配置"}
              </span>
            </div>
            {overview.mgy_path && (
              <div style={{ display: "flex", gap: 2, flexShrink: 0 }}>
                <button
                  className="btn btn-sm btn-ghost btn-icon"
                  title="在文件管理器中定位"
                  onClick={() => void desktopApi.revealKnownPath("mgy")}
                >
                  <FolderOpen size={13} />
                </button>
                <button
                  className="btn btn-sm btn-ghost btn-icon"
                  title="复制路径"
                  onClick={() => copyText("mgy_path", overview.mgy_path)}
                >
                  {copiedKey === "mgy_path" ? (
                    <Check size={13} className="pop-in" style={{ color: "var(--ok)" }} />
                  ) : (
                    <Copy size={13} />
                  )}
                </button>
              </div>
            )}
          </div>
          <div className="kv-row">
            <div className="kv-left">
              <span className="row-icon-tile">
                <Folder size={13} />
              </span>
              <span className="kv-key">数据目录</span>
              <span className="kv-val mono" title={overview.data_dir}>
                {overview.data_dir}
              </span>
            </div>
            <div style={{ display: "flex", gap: 2, flexShrink: 0 }}>
              <button
                className="btn btn-sm btn-ghost btn-icon"
                title="打开数据目录"
                onClick={() => void desktopApi.revealKnownPath("data_dir")}
              >
                <FolderOpen size={13} />
              </button>
              <button
                className="btn btn-sm btn-ghost btn-icon"
                title="复制路径"
                onClick={() => copyText("data_dir", overview.data_dir)}
              >
                {copiedKey === "data_dir" ? (
                  <Check size={13} className="pop-in" style={{ color: "var(--ok)" }} />
                ) : (
                  <Copy size={13} />
                )}
              </button>
            </div>
          </div>
          <div className="kv-row">
            <div className="kv-left">
              <span className="row-icon-tile">
                <FileCode2 size={13} />
              </span>
              <span className="kv-key">配置文件</span>
              <span className="kv-val mono" title={overview.env_path}>
                {overview.env_path}
              </span>
            </div>
            <div style={{ display: "flex", gap: 2, flexShrink: 0 }}>
              <button
                className="btn btn-sm btn-ghost btn-icon"
                title="定位配置文件"
                onClick={() => void desktopApi.revealKnownPath("env")}
              >
                <FolderOpen size={13} />
              </button>
              <button
                className="btn btn-sm btn-ghost btn-icon"
                title="复制路径"
                onClick={() => copyText("env_path", overview.env_path)}
              >
                {copiedKey === "env_path" ? (
                  <Check size={13} className="pop-in" style={{ color: "var(--ok)" }} />
                ) : (
                  <Copy size={13} />
                )}
              </button>
            </div>
          </div>
          {overview.service_installed && (
            <div className="kv-row">
              <div className="kv-left">
                <span className="row-icon-tile">
                  <Server size={13} />
                </span>
                <span className="kv-key">系统后台服务</span>
                <span className="kv-val">
                  {overview.service_name || "mgy"}
                  {overview.service_backend ? `（${overview.service_backend}）` : ""}
                  {" · "}
                  {overview.service_running ? "运行中" : "已安装"}
                </span>
              </div>
              {supportsStopV1 && (
                <div style={{ display: "flex", gap: 6, flexShrink: 0 }}>
                  {!confirmUninstall ? (
                    <button
                      className="btn btn-sm btn-ghost"
                      style={{ color: "var(--danger)" }}
                      disabled={busy}
                      onClick={() => setConfirmUninstall(true)}
                    >
                      卸载后台服务
                    </button>
                  ) : (
                    <>
                      <button
                        className="btn btn-sm btn-danger-solid"
                        disabled={busy}
                        onClick={() => {
                          setConfirmUninstall(false);
                          onUninstallService();
                        }}
                      >
                        确认卸载
                      </button>
                      <button
                        className="btn btn-sm btn-ghost"
                        onClick={() => setConfirmUninstall(false)}
                      >
                        取消
                      </button>
                    </>
                  )}
                </div>
              )}
            </div>
          )}
        </div>
      </div>
    </div>
  );
}
