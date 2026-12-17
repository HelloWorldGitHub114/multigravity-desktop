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
import {
  formatDownloadProgressText,
  formatInstallSourceLabel,
  useI18n,
} from "../lib/i18n";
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

function normalizeUrl(url: string): string {
  return url.trim().replace(/\/+$/, "").toLowerCase();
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
  const { t } = useI18n();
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
          <div className="empty-title">{t("overview.loading")}</div>
        </div>
      </div>
    );
  }

  const supportsStopV1 = overview.capabilities.includes("stop.v1");
  const isUpstreamConnected = overview.upstream_state === "connected";

  const formatEndpointTypeLabel = (epType: string): string => {
    switch (epType.toLowerCase()) {
      case "relay":
        return t("overview.endpoint.relay");
      case "ddns":
        return t("overview.endpoint.ddns");
      case "lan":
        return t("overview.endpoint.lan");
      case "local":
        return t("overview.endpoint.local");
      default:
        return epType;
    }
  };

  const formatInterfaceLabel = (name: string): string => {
    const cleaned = name.trim();
    if (!cleaned) return t("overview.nicFallback");
    // 屏蔽 Windows GUID 样式的原始适配器名
    if (/^\{[0-9a-f-]{36}\}$/i.test(cleaned)) return t("overview.nicFallback");
    return cleaned;
  };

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
    return addr.is_virtual ? t("overview.lanVirtual", { name: base }) : base;
  };

  const lanTrustLabel = (() => {
    const runningBase = overview.trust_lan
      ? t("overview.lanTrust.trusted")
      : t("overview.lanTrust.requirePair");
    if (overview.trust_lan_pending_restart) {
      const currentShort = overview.trust_lan
        ? t("overview.lanTrust.shortTrusted")
        : t("overview.lanTrust.shortRequirePair");
      const nextShort = overview.saved_trust_lan
        ? t("overview.lanTrust.shortTrusted")
        : t("overview.lanTrust.shortRequirePair");
      return t("overview.lanTrust.pending", {
        current: currentShort,
        next: nextShort,
      });
    }
    if (overview.lan_trust_source === "config") {
      return t("overview.lanTrust.fromConfig", { label: runningBase });
    }
    return runningBase;
  })();

  const upstreamMetaText = isUpstreamConnected
    ? t("overview.upstream.metaConnected", {
        version: overview.upstream_version || "?",
        port: overview.upstream_port,
      })
    : isControlUnavailable
      ? t("overview.upstream.metaControlUnavailable")
      : overview.gateway_online
        ? overview.upstream_reason || t("overview.upstream.metaHint")
        : t("overview.upstream.metaStandby");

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
                {t("overview.desktopUpdate.title", {
                  version: desktopUpdate.latest_version,
                })}
              </div>
              <div className="banner-desc">
                {t("overview.desktopUpdate.desc", {
                  version: desktopUpdate.current_version,
                })}
              </div>
            </div>
          </div>
          <div style={{ display: "flex", gap: 6, flexShrink: 0, flexWrap: "wrap" }}>
            <button
              className="btn btn-sm btn-primary"
              onClick={() => onGoToSettings(false)}
            >
              {t("common.goToUpdate")}
            </button>
            <button
              className="btn btn-sm btn-ghost"
              onClick={() => onDismissDesktopUpdate(desktopUpdate.release_tag)}
            >
              {t("common.later")}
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
              <div className="banner-title">{t("overview.mgyMissing.title")}</div>
              <div className="banner-desc">{t("overview.mgyMissing.desc")}</div>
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
                ? formatDownloadProgressText(
                    mgyDownloadProgress,
                    t("overview.mgyMissing.downloadingFallback"),
                  )
                : t("overview.mgyMissing.installBtn")}
            </button>
            <button
              className="btn btn-sm"
              disabled={installingMgy}
              onClick={() => onGoToSettings(false)}
            >
              {t("overview.mgyMissing.goToSettings")}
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
              <div className="banner-title">{t("overview.mgyOutdated.title")}</div>
              <div className="banner-desc">{t("overview.mgyOutdated.desc")}</div>
            </div>
          </div>
          <button className="btn btn-sm" onClick={() => onGoToSettings(true)}>
            {t("common.goToUpdate")}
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
              <div className="banner-title">{t("overview.external.title")}</div>
              <div className="banner-desc">
                {overview.service_running
                  ? t("overview.external.descService", { port: overview.listen_port })
                  : t("overview.external.desc", { port: overview.listen_port })}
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
                {t("overview.external.takeoverBtn")}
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
                  {t("overview.external.confirmTakeover")}
                </button>
                <button
                  className="btn btn-sm btn-ghost"
                  onClick={() => setConfirmTakeover(false)}
                >
                  {t("common.cancel")}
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
                  ? t("overview.controlUnavailable.titleManaged")
                  : t("overview.controlUnavailable.titleExternal")}
              </div>
              <div className="banner-desc">
                {t("overview.controlUnavailable.descPrefix")}
                <span className="mono">
                  {overview.effective_bind_host || overview.listen_host}:{overview.listen_port}
                </span>
                {overview.managed_pid
                  ? t("overview.controlUnavailable.descPid", { pid: overview.managed_pid })
                  : ""}
                {t("overview.controlUnavailable.descSuffix")}
              </div>
            </div>
          </div>
          <button className="btn btn-sm" onClick={() => onGoToSettings(false)}>
            {t("overview.controlUnavailable.adjustBtn")}
          </button>
        </div>
      )}

      {/* 内嵌柔和三列状态摘要条 */}
      <div className="status-ribbon">
        <div className="ribbon-cell">
          <span className="ribbon-label">{t("overview.ribbon.upstream")}</span>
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
                ? t("overview.upstream.connected")
                : isControlUnavailable
                  ? t("overview.upstream.controlUnavailable")
                  : overview.gateway_online
                    ? t("overview.upstream.disconnected")
                    : t("overview.upstream.standby")}
            </span>
          </span>
          <span className="ribbon-meta mono" title={upstreamMetaText}>
            {upstreamMetaText}
          </span>
        </div>

        <div className="ribbon-cell">
          <span className="ribbon-label">{t("overview.ribbon.security")}</span>
          <span className="ribbon-val">
            <span
              style={{
                color: overview.e2ee_enabled ? "var(--ok-text)" : "var(--text-muted)",
                display: "inline-flex",
              }}
            >
              {overview.e2ee_enabled ? <ShieldCheck size={14} /> : <Lock size={14} />}
            </span>
            <span>
              {overview.e2ee_enabled
                ? t("overview.security.e2eeOn")
                : t("overview.security.localMode")}
            </span>
          </span>
          <span
            className="ribbon-meta"
            title={
              overview.trust_lan_pending_restart
                ? t("overview.security.titlePending", {
                    current: overview.trust_lan
                      ? t("overview.lanTrust.trusted")
                      : t("overview.lanTrust.requirePair"),
                    saved: overview.saved_trust_lan
                      ? t("overview.lanTrust.trusted")
                      : t("overview.lanTrust.requirePair"),
                  })
                : overview.lan_trust_source === "config"
                  ? t("overview.security.titleConfig")
                  : t("overview.security.titleRuntime")
            }
          >
            {lanTrustLabel}
          </span>
        </div>

        <button
          type="button"
          className="ribbon-cell ribbon-btn"
          onClick={onGoToDevices}
          title={t("overview.ribbon.devicesTitle")}
        >
          <span className="ribbon-label">{t("overview.ribbon.devices")}</span>
          <span className="ribbon-val tabular">
            <span>
              {overview.paired_device_count !== null
                ? overview.paired_device_count === 1
                  ? t("overview.ribbon.devicesCountOne")
                  : t("overview.ribbon.devicesCountOther", {
                      count: overview.paired_device_count,
                    })
                : "—"}
            </span>
            <ChevronRight size={14} className="ribbon-arrow" />
          </span>
          <span className="ribbon-meta">{t("overview.ribbon.devicesMeta")}</span>
        </button>
      </div>

      {/* 访问端点 */}
      <div className="section">
        <div className="section-header">
          <h2 className="section-title">{t("overview.endpoints.title")}</h2>
        </div>
        <div className="list-card">
          {!overview.gateway_online && !isControlUnavailable ? (
            <div className="kv-row kv-row-muted">
              <div className="kv-left">
                <span className="row-icon">
                  <WifiOff size={14} />
                </span>
                <span>{t("overview.endpoints.offlineHint")}</span>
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
                    <span className="row-tag">{t("overview.endpoint.local")}</span>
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
                      {copiedKey === "local" ? t("common.copied") : t("common.copy")}
                    </button>
                    <button
                      className="btn btn-sm btn-ghost btn-icon"
                      title={t("overview.endpoints.openBrowser")}
                      aria-label={t("overview.endpoints.openBrowser")}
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
                      {copiedKey === ep.url ? t("common.copied") : t("common.copy")}
                    </button>
                    <button
                      className="btn btn-sm btn-ghost btn-icon"
                      title={t("overview.endpoints.openBrowser")}
                      aria-label={t("overview.endpoints.openBrowser")}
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
                      <span className="row-tag">{t("overview.endpoint.lan")}</span>
                      <span
                        className="kv-val mono"
                        title={
                          primaryLanMatch
                            ? t("overview.endpoints.lanUrlWithSub", {
                                url: primaryLanUrl,
                                sub: formatLanSubLabel(primaryLanMatch),
                              })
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
                              ? t("overview.endpoints.collapseLanTitle")
                              : t("overview.endpoints.expandLanTitle", {
                                  count: extraLanAddresses.length,
                                })
                          }
                        >
                          <span>
                            {lanExpanded
                              ? t("overview.endpoints.collapse")
                              : extraLanAddresses.length === 1
                                ? t("overview.endpoints.moreAddressesOne")
                                : t("overview.endpoints.moreAddressesOther", {
                                    count: extraLanAddresses.length,
                                  })}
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
                        {copiedKey === primaryLanUrl ? t("common.copied") : t("common.copy")}
                      </button>
                      <button
                        className="btn btn-sm btn-ghost btn-icon"
                        title={t("overview.endpoints.openBrowser")}
                        aria-label={t("overview.endpoints.openBrowser")}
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
                            {copiedKey === addr.url ? t("common.copied") : t("common.copy")}
                          </button>
                          <button
                            className="btn btn-sm btn-ghost btn-icon"
                            title={t("overview.endpoints.openBrowser")}
                            aria-label={t("overview.endpoints.openBrowser")}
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
          <h2 className="section-title">{t("overview.env.title")}</h2>
        </div>
        <div className="list-card">
          <div className="kv-row">
            <div className="kv-left">
              <span className="row-icon">
                <Package size={14} />
              </span>
              <span className="kv-key">{t("overview.env.installSource")}</span>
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
              <span className="kv-key">{t("overview.env.mgyBinary")}</span>
              <span
                className="kv-val mono"
                title={overview.mgy_path || t("overview.env.unconfigured")}
              >
                {overview.mgy_path || t("overview.env.unconfigured")}
              </span>
            </div>
            {overview.mgy_path && (
              <div className="row-actions">
                <button
                  className="btn btn-sm btn-ghost btn-icon"
                  title={t("overview.env.revealInFiles")}
                  aria-label={t("overview.env.revealInFiles")}
                  onClick={() => void desktopApi.revealKnownPath("mgy")}
                >
                  <FolderOpen size={13} />
                </button>
                <button
                  className="btn btn-sm btn-ghost btn-icon"
                  title={t("overview.env.copyPath")}
                  aria-label={t("overview.env.copyPath")}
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
              <span className="kv-key">{t("overview.env.dataDir")}</span>
              <span className="kv-val mono" title={overview.data_dir}>
                {overview.data_dir}
              </span>
            </div>
            <div className="row-actions">
              <button
                className="btn btn-sm btn-ghost btn-icon"
                title={t("overview.env.openDataDir")}
                aria-label={t("overview.env.openDataDir")}
                onClick={() => void desktopApi.revealKnownPath("data_dir")}
              >
                <FolderOpen size={13} />
              </button>
              <button
                className="btn btn-sm btn-ghost btn-icon"
                title={t("overview.env.copyPath")}
                aria-label={t("overview.env.copyPath")}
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
              <span className="kv-key">{t("overview.env.configFile")}</span>
              <span className="kv-val mono" title={overview.env_path}>
                {overview.env_path}
              </span>
            </div>
            <div className="row-actions">
              <button
                className="btn btn-sm btn-ghost btn-icon"
                title={t("overview.env.revealConfig")}
                aria-label={t("overview.env.revealConfig")}
                onClick={() => void desktopApi.revealKnownPath("env")}
              >
                <FolderOpen size={13} />
              </button>
              <button
                className="btn btn-sm btn-ghost btn-icon"
                title={t("overview.env.copyPath")}
                aria-label={t("overview.env.copyPath")}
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
                <span className="kv-key">{t("overview.env.osService")}</span>
                <span className="kv-val">
                  {overview.service_name || "mgy"}
                  {overview.service_backend
                    ? t("overview.env.serviceBackend", {
                        backend: overview.service_backend,
                      })
                    : ""}
                  {" · "}
                  {overview.service_running
                    ? t("overview.env.serviceRunning")
                    : t("overview.env.serviceInstalled")}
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
                      {t("overview.env.uninstallService")}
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
                        {t("overview.env.confirmUninstall")}
                      </button>
                      <button
                        className="btn btn-sm btn-ghost"
                        onClick={() => setConfirmUninstall(false)}
                      >
                        {t("common.cancel")}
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
