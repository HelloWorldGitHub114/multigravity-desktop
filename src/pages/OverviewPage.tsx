import { useEffect, useState } from "react";
import {
  AlertTriangle,
  Check,
  ChevronRight,
  Copy,
  ExternalLink,
  FolderOpen,
  Lock,
  Server,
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
      <div className="empty-state">
        <div className="empty-title">正在读取本地网关状态…</div>
      </div>
    );
  }

  const supportsStopV1 = overview.capabilities.includes("stop.v1");
  const statusLabel = formatGatewayStatusLabel(overview);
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
        <div className="status-strip">
          <div className="status-cell">
            <div className="status-label">本地网关</div>
            <div className="status-value">
              <span
                className={`dot ${
                  overview.gateway_online
                    ? overview.ownership === "running_managed"
                      ? "dot-ok dot-live"
                      : "dot-warn"
                    : "dot-off"
                }`}
              />
              {statusLabel}
            </div>
            <div className="status-sub">
              <span className="status-sub-line" title={`${overview.listen_host}:${overview.listen_port}`}>
                {overview.listen_host}:{overview.listen_port}
              </span>
              {gatewayMetaLine && (
                <span className="status-sub-line" title={gatewayMetaLine}>
                  {gatewayMetaLine}
                </span>
              )}
            </div>
          </div>

          <div className="status-cell">
            <div className="status-label">Antigravity</div>
            <div className="status-value">
              <span
                className={`dot ${
                  overview.upstream_state === "connected"
                    ? "dot-ok dot-live"
                    : overview.gateway_online
                      ? "dot-warn"
                      : "dot-off"
                }`}
              />
              {overview.upstream_state === "connected"
                ? "已连接"
                : overview.gateway_online
                  ? "未连接"
                  : "待启动"}
            </div>
            <div className="status-sub">
              {overview.upstream_state === "connected" ? (
                <>
                  <span className="status-sub-line">v{overview.upstream_version || "?"}</span>
                  <span className="status-sub-line">:{overview.upstream_port}</span>
                </>
              ) : (
                <span className="status-sub-line">
                  {overview.upstream_reason || "请确认 Antigravity 已启动"}
                </span>
              )}
            </div>
          </div>

          <div className="status-cell">
            <div className="status-label">安全</div>
            <div className="status-value">
              <Lock size={14} style={{ color: overview.e2ee_enabled ? "var(--ok)" : "var(--text-muted)" }} />
              {overview.e2ee_enabled ? "E2EE 已启用" : "本地模式"}
            </div>
            <div className="status-sub">
              {overview.trust_lan ? "局域网免配对" : "局域网强制配对"}
            </div>
          </div>

          <button
            type="button"
            className="status-cell status-cell-clickable"
            onClick={onGoToDevices}
            title="查看与管理已配对设备"
          >
            <div className="status-label">已配对设备</div>
            <div className="status-value tabular">
              <span>
                {overview.paired_device_count !== null
                  ? `${overview.paired_device_count} 台`
                  : "—"}
              </span>
              <ChevronRight size={14} className="status-arrow" />
            </div>
            <div className="status-sub">管理授权设备</div>
          </button>
        </div>
      </div>

      <div className="section">
        <div className="section-header">
          <h2 className="section-title">访问端点</h2>
        </div>
        <div className="panel">
          <div className="kv-row">
            <div className="kv-left">
              <span className="pill pill-accent" style={{ flexShrink: 0 }}>本机</span>
              <span className="kv-val mono" title={overview.workbench_url}>{overview.workbench_url}</span>
            </div>
            <div style={{ display: "flex", gap: 4, flexShrink: 0 }}>
              <button
                className="btn btn-sm btn-ghost"
                onClick={() => copyText("local", overview.workbench_url)}
              >
                {copiedKey === "local" ? <Check size={13} /> : <Copy size={13} />}
                {copiedKey === "local" ? "已复制" : "复制"}
              </button>
              <button
                className="btn btn-sm btn-ghost"
                disabled={!overview.gateway_online}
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
                  {formatEndpointTypeLabel(ep.type)}
                </span>
                <span className="kv-val mono" title={ep.url}>{ep.url}</span>
              </div>
              <div style={{ display: "flex", gap: 4, flexShrink: 0 }}>
                <button
                  className="btn btn-sm btn-ghost"
                  onClick={() => copyText(ep.url, ep.url)}
                >
                  {copiedKey === ep.url ? <Check size={13} /> : <Copy size={13} />}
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
        </div>
      </div>

      <div className="section">
        <div className="section-header">
          <h2 className="section-title">运行环境与路径</h2>
        </div>
        <div className="panel">
          <div className="kv-row">
            <div className="kv-left">
              <span className="kv-key">安装方式</span>
              <span className="kv-val">
                {formatInstallSourceLabel(overview.install_source)}
                {overview.managed_pid ? ` · PID ${overview.managed_pid}` : ""}
              </span>
            </div>
          </div>
          <div className="kv-row">
            <div className="kv-left">
              <span className="kv-key">mgy 程序</span>
              <span className="kv-val mono" title={overview.mgy_path || "未配置"}>{overview.mgy_path || "未配置"}</span>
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
                  {copiedKey === "mgy_path" ? <Check size={13} /> : <Copy size={13} />}
                </button>
              </div>
            )}
          </div>
          <div className="kv-row">
            <div className="kv-left">
              <span className="kv-key">数据目录</span>
              <span className="kv-val mono" title={overview.data_dir}>{overview.data_dir}</span>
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
                {copiedKey === "data_dir" ? <Check size={13} /> : <Copy size={13} />}
              </button>
            </div>
          </div>
          <div className="kv-row">
            <div className="kv-left">
              <span className="kv-key">配置文件</span>
              <span className="kv-val mono" title={overview.env_path}>{overview.env_path}</span>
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
                {copiedKey === "env_path" ? <Check size={13} /> : <Copy size={13} />}
              </button>
            </div>
          </div>
          {overview.service_installed && (
            <div className="kv-row">
              <div className="kv-left">
                <Server size={14} style={{ color: "var(--text-muted)", flexShrink: 0 }} />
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
