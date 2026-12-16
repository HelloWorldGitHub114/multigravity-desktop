import { useEffect, useState } from "react";
import {
  AlertTriangle,
  ArrowUpCircle,
  Check,
  ChevronDown,
  ChevronRight,
  ChevronUp,
  Copy,
  Download,
  ExternalLink,
  FileCode2,
  Folder,
  FolderOpen,
  Globe,
  Laptop,
  Loader2,
  Lock,
  Network,
  Package,
  Server,
  ShieldCheck,
  Terminal,
  Wifi,
  WifiOff,
} from "lucide-react";
import { desktopApi } from "../lib/api";
import type {
  DesktopUpdateCheckView,
  DownloadProgressPayload,
  GatewayOverview,
  LanAddressInfo,
} from "../lib/types";

interface Props {
  overview: GatewayOverview | null;
  busy: boolean;
  installingMgy: boolean;
  mgyDownloadProgress: DownloadProgressPayload | null;
  desktopUpdate: DesktopUpdateCheckView | null;
  onDismissDesktopUpdate: (tag: string) => void;
  onInstallMgy: () => void;
  onTakeover: () => void;
  onUninstallService: () => void;
  onGoToSettings: (autoCheck?: boolean) => void;
  onGoToDevices: () => void;
}

function formatDownloadProgressText(
  progress: DownloadProgressPayload | null,
  fallback: string,
): string {
  if (!progress) return fallback;
  if (progress.phase === "fetching_meta") return "正在获取版本信息…";
  if (progress.phase === "verifying") return "正在校验 SHA-256…";
  if (progress.phase === "extracting") return "正在解压并验证…";
  const mb = (progress.downloaded_bytes / (1024 * 1024)).toFixed(1);
  if (progress.total_bytes && progress.total_bytes > 0) {
    const totalMb = (progress.total_bytes / (1024 * 1024)).toFixed(1);
    const pct = Math.min(100, Math.round((progress.downloaded_bytes / progress.total_bytes) * 100));
    return `下载中 ${mb}/${totalMb} MB (${pct}%)`;
  }
  return `下载中 ${mb} MB…`;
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
    case "ddns":
      return "域名";
    case "lan":
      return "局域网";
    case "local":
      return "本机";
    default:
      return epType;
  }
}

function normalizeUrl(url: string): string {
  return url.trim().replace(/\/+$/, "").toLowerCase();
}

function formatInterfaceLabel(name: string): string {
  const cleaned = name.trim();
  if (!cleaned) return "网卡";
  // 屏蔽 Windows GUID 样式的原始适配器名
  if (/^\{[0-9a-f-]{36}\}$/i.test(cleaned)) return "网卡";
  return cleaned;
}

export function OverviewPage({
  overview,
  busy,
  installingMgy,
  mgyDownloadProgress,
  desktopUpdate,
  onDismissDesktopUpdate,
  onInstallMgy,
  onTakeover,
  onUninstallService,
  onGoToSettings,
  onGoToDevices,
}: Props) {
  const [copiedKey, setCopiedKey] = useState<string | null>(null);
  const [confirmTakeover, setConfirmTakeover] = useState(false);
  const [confirmUninstall, setConfirmUninstall] = useState(false);
  const [lanExpanded, setLanExpanded] = useState(false);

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

  const isControlUnavailable = Boolean(overview?.control_endpoint_unavailable);

  useEffect(() => {
    if (!overview?.gateway_online && !isControlUnavailable) {
      setLanExpanded(false);
    }
  }, [overview?.gateway_online, isControlUnavailable]);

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
      <div className="list-card">
        <div className="empty-state">
          <div className="empty-title">正在读取本地网关状态…</div>
        </div>
      </div>
    );
  }

  const supportsStopV1 = overview.capabilities.includes("stop.v1");
  const isUpstreamConnected = overview.upstream_state === "connected";

  // 拆分非局域网端点（中继/域名等）与局域网主地址 + 额外网卡地址
  const nonLanEndpoints = overview.endpoints.filter(
    (ep) => ep.type.toLowerCase() !== "lan",
  );
  const officialLanEndpoint = overview.endpoints.find(
    (ep) => ep.type.toLowerCase() === "lan",
  );
  const lanList: LanAddressInfo[] = overview.lan_addresses ?? [];

  const primaryLanUrl = officialLanEndpoint?.url || lanList[0]?.url || "";
  const primaryLanNorm = primaryLanUrl ? normalizeUrl(primaryLanUrl) : "";
  const primaryLanMatch = lanList.find(
    (a) => normalizeUrl(a.url) === primaryLanNorm,
  );
  const extraLanAddresses = primaryLanUrl
    ? lanList.filter((a) => normalizeUrl(a.url) !== primaryLanNorm)
    : [];

  const formatLanSubLabel = (addr: LanAddressInfo): string => {
    const base = formatInterfaceLabel(addr.interface_name);
    return addr.is_virtual ? `虚拟 · ${base}` : base;
  };

  const lanTrustLabel = (() => {
    const runningBase = overview.trust_lan ? "局域网免配对" : "局域网强制配对";
    if (overview.trust_lan_pending_restart) {
      const nextShort = overview.saved_trust_lan ? "免配对" : "强制配对";
      return `当前${overview.trust_lan ? "免配对" : "强制配对"} · 重启后改为${nextShort}`;
    }
    if (overview.lan_trust_source === "config") {
      return `${runningBase}（配置）`;
    }
    return runningBase;
  })();

  return (
    <div>
      {desktopUpdate?.update_available && (
        <div className="banner">
          <div className="banner-body">
            <ArrowUpCircle
              size={16}
              style={{ color: "var(--accent)", flexShrink: 0, marginTop: 1 }}
            />
            <div>
              <div className="banner-title">
                发现桌面端新版本 v{desktopUpdate.latest_version}
              </div>
              <div className="banner-desc">
                当前版本 v{desktopUpdate.current_version}，可前往「设置」查看更新说明并升级。
              </div>
            </div>
          </div>
          <div style={{ display: "flex", gap: 6, flexShrink: 0, flexWrap: "wrap" }}>
            <button
              className="btn btn-sm btn-primary"
              onClick={() => onGoToSettings(false)}
            >
              前往更新
            </button>
            <button
              className="btn btn-sm btn-ghost"
              onClick={() => onDismissDesktopUpdate(desktopUpdate.release_tag)}
            >
              稍后
            </button>
          </div>
        </div>
      )}

      {!overview.mgy_found && (
        <div className="banner banner-danger">
          <div className="banner-body">
            <AlertTriangle
              size={16}
              style={{ color: "var(--danger)", flexShrink: 0, marginTop: 1 }}
            />
            <div>
              <div className="banner-title">未找到官方 mgy 可执行文件</div>
              <div className="banner-desc">
                可直接一键从官方 GitHub Releases 下载并校验 SHA-256，或前往「设置」手动指定本机路径。
              </div>
            </div>
          </div>
          <div style={{ display: "flex", gap: 6, flexShrink: 0, flexWrap: "wrap" }}>
            <button
              className="btn btn-sm btn-primary"
              disabled={busy}
              onClick={onInstallMgy}
            >
              {installingMgy ? (
                <Loader2 size={13} className="spin" />
              ) : (
                <Download size={13} />
              )}
              {installingMgy
                ? formatDownloadProgressText(mgyDownloadProgress, "正在下载校验…")
                : "一键下载官方 mgy"}
            </button>
            <button
              className="btn btn-sm"
              disabled={installingMgy}
              onClick={() => onGoToSettings(false)}
            >
              前往设置
            </button>
          </div>
        </div>
      )}

      {overview.mgy_found && !overview.v1_ready && (
        <div className="banner banner-warn">
          <div className="banner-body">
            <AlertTriangle
              size={16}
              style={{ color: "var(--warn)", flexShrink: 0, marginTop: 1 }}
            />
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
            <AlertTriangle
              size={16}
              style={{ color: "var(--warn)", flexShrink: 0, marginTop: 1 }}
            />
            <div>
              <div className="banner-title">检测到外部 mgy 实例正在运行</div>
              <div className="banner-desc">
                端口 {overview.listen_port} 正由外部进程
                {overview.service_running ? "（系统后台服务）" : ""}
                占用；可停止外部实例并切回由本桌面端托管。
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

      {isControlUnavailable && (
        <div className="banner banner-warn">
          <div className="banner-body">
            <AlertTriangle
              size={16}
              style={{ color: "var(--warn)", flexShrink: 0, marginTop: 1 }}
            />
            <div>
              <div className="banner-title">
                {overview.ownership === "running_managed"
                  ? "受管网关正在运行，但本机控制端点不可用"
                  : "外部网关正在运行，但本机控制端点不可用"}
              </div>
              <div className="banner-desc">
                当前实例仅监听非回环地址{" "}
                <span className="mono">
                  {overview.effective_bind_host || overview.listen_host}:{overview.listen_port}
                </span>
                {overview.managed_pid ? `（PID ${overview.managed_pid}）` : ""}
                ，无法通过本机回环查询上游状态、签发配对码或在线吊销设备；可将监听地址留空或改回本机地址后重启。
              </div>
            </div>
          </div>
          <button className="btn btn-sm" onClick={() => onGoToSettings(false)}>
            调整监听地址
          </button>
        </div>
      )}

      {/* 内嵌柔和三列状态摘要条 */}
      <div className="status-ribbon">
        <div className="ribbon-cell">
          <span className="ribbon-label">Antigravity 上游</span>
          <span className="ribbon-val">
            <span
              className={`dot ${
                isUpstreamConnected
                  ? "dot-ok"
                  : overview.gateway_online || isControlUnavailable
                    ? "dot-warn"
                    : "dot-idle"
              }`}
            />
            <span>
              {isUpstreamConnected
                ? "已连接"
                : isControlUnavailable
                  ? "控制端点不可用"
                  : overview.gateway_online
                    ? "未连接"
                    : "待启动"}
            </span>
          </span>
          <span
            className="ribbon-meta mono"
            title={
              isUpstreamConnected
                ? `v${overview.upstream_version || "?"} · 端口 ${overview.upstream_port}`
                : isControlUnavailable
                  ? "仅监听非本机地址，无法通过回环探测上游"
                  : overview.gateway_online
                    ? overview.upstream_reason || "请确认 Antigravity 已启动"
                    : "启动网关后自动检测"
            }
          >
            {isUpstreamConnected
              ? `v${overview.upstream_version || "?"} · 端口 ${overview.upstream_port}`
              : isControlUnavailable
                ? "仅监听非本机地址，无法通过回环探测上游"
                : overview.gateway_online
                  ? overview.upstream_reason || "请确认 Antigravity 已启动"
                  : "启动网关后自动检测"}
          </span>
        </div>

        <div className="ribbon-cell">
          <span className="ribbon-label">安全通信</span>
          <span className="ribbon-val">
            <span
              style={{
                color: overview.e2ee_enabled ? "var(--ok-text)" : "var(--text-muted)",
                display: "inline-flex",
              }}
            >
              {overview.e2ee_enabled ? <ShieldCheck size={14} /> : <Lock size={14} />}
            </span>
            <span>{overview.e2ee_enabled ? "E2EE 已启用" : "本地模式"}</span>
          </span>
          <span
            className="ribbon-meta"
            title={
              overview.trust_lan_pending_restart
                ? `当前运行中实例：${overview.trust_lan ? "局域网免配对" : "局域网强制配对"}；已保存配置：${overview.saved_trust_lan ? "局域网免配对" : "局域网强制配对"}（重启后生效）`
                : overview.lan_trust_source === "config"
                  ? "来自当前生效配置"
                  : "当前运行中网关生效的策略"
            }
          >
            {lanTrustLabel}
          </span>
        </div>

        <button
          type="button"
          className="ribbon-cell ribbon-btn"
          onClick={onGoToDevices}
          title="查看并管理已配对设备"
        >
          <span className="ribbon-label">已配对设备</span>
          <span className="ribbon-val tabular">
            <span>
              {overview.paired_device_count !== null
                ? `${overview.paired_device_count} 台`
                : "—"}
            </span>
            <ChevronRight size={14} className="ribbon-arrow" />
          </span>
          <span className="ribbon-meta">查看并管理授权设备</span>
        </button>
      </div>

      {/* 访问端点 */}
      <div className="section">
        <div className="section-header">
          <h2 className="section-title">访问端点</h2>
        </div>
        <div className="list-card">
          {!overview.gateway_online && !isControlUnavailable ? (
            <div className="kv-row kv-row-muted">
              <div className="kv-left">
                <span className="row-icon">
                  <WifiOff size={14} />
                </span>
                <span>网关未运行，启动后将显示本机、局域网与中继访问地址</span>
              </div>
            </div>
          ) : (
            <>
              {overview.gateway_online && (
                <div className="kv-row">
                  <div className="kv-left">
                    <span className="row-icon">
                      <Laptop size={14} />
                    </span>
                    <span className="row-tag">本机</span>
                    <span className="kv-val mono" title={overview.workbench_url}>
                      {overview.workbench_url}
                    </span>
                  </div>
                  <div className="row-actions">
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
                      className="btn btn-sm btn-ghost btn-icon"
                      title="在浏览器中打开"
                      aria-label="在浏览器中打开"
                      onClick={() => desktopApi.openExternalUrl(overview.workbench_url)}
                    >
                      <ExternalLink size={13} />
                    </button>
                  </div>
                </div>
              )}

              {nonLanEndpoints.map((ep) => (
                <div className="kv-row" key={`${ep.type}-${ep.url}`}>
                  <div className="kv-left">
                    <span className="row-icon">
                      <Globe size={14} />
                    </span>
                    <span className="row-tag">{formatEndpointTypeLabel(ep.type)}</span>
                    <span className="kv-val mono" title={ep.url}>
                      {ep.url}
                    </span>
                  </div>
                  <div className="row-actions">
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
                      className="btn btn-sm btn-ghost btn-icon"
                      title="在浏览器中打开"
                      aria-label="在浏览器中打开"
                      onClick={() => desktopApi.openExternalUrl(ep.url)}
                    >
                      <ExternalLink size={13} />
                    </button>
                  </div>
                </div>
              ))}

              {primaryLanUrl && (
                <>
                  <div className="kv-row">
                    <div className="kv-left">
                      <span className="row-icon">
                        <Wifi size={14} />
                      </span>
                      <span className="row-tag">局域网</span>
                      <span
                        className="kv-val mono"
                        title={
                          primaryLanMatch
                            ? `${primaryLanUrl}（${formatLanSubLabel(primaryLanMatch)}）`
                            : primaryLanUrl
                        }
                      >
                        {primaryLanUrl}
                      </span>
                    </div>
                    <div className="row-actions">
                      {extraLanAddresses.length > 0 && (
                        <button
                          type="button"
                          className="lan-expand-btn"
                          onClick={() => setLanExpanded((prev) => !prev)}
                          aria-expanded={lanExpanded}
                          title={
                            lanExpanded
                              ? "收起其他网卡局域网地址"
                              : `展开其余 ${extraLanAddresses.length} 个本机网卡地址`
                          }
                        >
                          <span>
                            {lanExpanded
                              ? "收起"
                              : `+${extraLanAddresses.length} 个地址`}
                          </span>
                          {lanExpanded ? <ChevronUp size={12} /> : <ChevronDown size={12} />}
                        </button>
                      )}
                      <button
                        className="btn btn-sm btn-ghost"
                        onClick={() => copyText(primaryLanUrl, primaryLanUrl)}
                      >
                        {copiedKey === primaryLanUrl ? (
                          <Check size={13} className="pop-in" style={{ color: "var(--ok)" }} />
                        ) : (
                          <Copy size={13} />
                        )}
                        {copiedKey === primaryLanUrl ? "已复制" : "复制"}
                      </button>
                      <button
                        className="btn btn-sm btn-ghost btn-icon"
                        title="在浏览器中打开"
                        aria-label="在浏览器中打开"
                        onClick={() => desktopApi.openExternalUrl(primaryLanUrl)}
                      >
                        <ExternalLink size={13} />
                      </button>
                    </div>
                  </div>

                  {lanExpanded &&
                    extraLanAddresses.map((addr) => (
                      <div className="kv-row kv-sub-row" key={addr.url}>
                        <div className="kv-left">
                          <span className="row-icon">
                            <Network size={13} />
                          </span>
                          <span
                            className="row-iface"
                            title={addr.interface_name || addr.ip}
                          >
                            {formatLanSubLabel(addr)}
                          </span>
                          <span className="kv-val mono" title={addr.url}>
                            {addr.url}
                          </span>
                        </div>
                        <div className="row-actions">
                          <button
                            className="btn btn-sm btn-ghost"
                            onClick={() => copyText(addr.url, addr.url)}
                          >
                            {copiedKey === addr.url ? (
                              <Check size={13} className="pop-in" style={{ color: "var(--ok)" }} />
                            ) : (
                              <Copy size={13} />
                            )}
                            {copiedKey === addr.url ? "已复制" : "复制"}
                          </button>
                          <button
                            className="btn btn-sm btn-ghost btn-icon"
                            title="在浏览器中打开"
                            aria-label="在浏览器中打开"
                            onClick={() => desktopApi.openExternalUrl(addr.url)}
                          >
                            <ExternalLink size={13} />
                          </button>
                        </div>
                      </div>
                    ))}
                </>
              )}
            </>
          )}
        </div>
      </div>

      {/* 运行环境与路径 */}
      <div className="section">
        <div className="section-header">
          <h2 className="section-title">运行环境与路径</h2>
        </div>
        <div className="list-card">
          <div className="kv-row">
            <div className="kv-left">
              <span className="row-icon">
                <Package size={14} />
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
              <span className="row-icon">
                <Terminal size={14} />
              </span>
              <span className="kv-key">mgy 程序</span>
              <span className="kv-val mono" title={overview.mgy_path || "未配置"}>
                {overview.mgy_path || "未配置"}
              </span>
            </div>
            {overview.mgy_path && (
              <div className="row-actions">
                <button
                  className="btn btn-sm btn-ghost btn-icon"
                  title="在文件管理器中定位"
                  aria-label="在文件管理器中定位"
                  onClick={() => void desktopApi.revealKnownPath("mgy")}
                >
                  <FolderOpen size={13} />
                </button>
                <button
                  className="btn btn-sm btn-ghost btn-icon"
                  title="复制路径"
                  aria-label="复制路径"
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
              <span className="row-icon">
                <Folder size={14} />
              </span>
              <span className="kv-key">数据目录</span>
              <span className="kv-val mono" title={overview.data_dir}>
                {overview.data_dir}
              </span>
            </div>
            <div className="row-actions">
              <button
                className="btn btn-sm btn-ghost btn-icon"
                title="打开数据目录"
                aria-label="打开数据目录"
                onClick={() => void desktopApi.revealKnownPath("data_dir")}
              >
                <FolderOpen size={13} />
              </button>
              <button
                className="btn btn-sm btn-ghost btn-icon"
                title="复制路径"
                aria-label="复制路径"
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
              <span className="row-icon">
                <FileCode2 size={14} />
              </span>
              <span className="kv-key">配置文件</span>
              <span className="kv-val mono" title={overview.env_path}>
                {overview.env_path}
              </span>
            </div>
            <div className="row-actions">
              <button
                className="btn btn-sm btn-ghost btn-icon"
                title="定位配置文件"
                aria-label="定位配置文件"
                onClick={() => void desktopApi.revealKnownPath("env")}
              >
                <FolderOpen size={13} />
              </button>
              <button
                className="btn btn-sm btn-ghost btn-icon"
                title="复制路径"
                aria-label="复制路径"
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
                <span className="row-icon">
                  <Server size={14} />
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
                <div className="row-actions" style={{ gap: 6 }}>
                  {!confirmUninstall ? (
                    <button
                      className="btn btn-sm btn-ghost"
                      style={{ color: "var(--danger-text)" }}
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
