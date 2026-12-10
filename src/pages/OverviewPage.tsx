import { useEffect, useState } from "react";
import {
  AlertTriangle,
  Check,
  Copy,
  ExternalLink,
  FolderOpen,
  Lock,
  Radio,
  RefreshCw,
  Server,
} from "lucide-react";
import { desktopApi } from "../lib/api";
import type { GatewayOverview } from "../lib/types";

interface Props {
  overview: GatewayOverview | null;
  busy: boolean;
  onRefresh: () => void;
  onTakeover: () => void;
  onUninstallService: () => void;
  onGoToSettings: () => void;
}

export function OverviewPage({
  overview,
  busy,
  onRefresh,
  onTakeover,
  onUninstallService,
  onGoToSettings,
}: Props) {
  const [copiedKey, setCopiedKey] = useState<string | null>(null);
  const [confirmTakeover, setConfirmTakeover] = useState(false);
  const [confirmUninstall, setConfirmUninstall] = useState(false);

  // 目标网关或后台服务身份变化时自动重置二次确认态，防止跨目标误触发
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
        <div className="empty-title">正在读取本地网关状态...</div>
      </div>
    );
  }

  const supportsStopV1 = overview.capabilities.includes("stop.v1");

  return (
    <div>
      {!overview.mgy_found && (
        <div className="banner banner-danger">
          <div className="banner-body">
            <AlertTriangle size={18} style={{ color: "var(--danger)", flexShrink: 0, marginTop: 1 }} />
            <div>
              <div className="banner-title">未找到官方 mgy 可执行文件</div>
              <div className="banner-desc">
                请先在「设置」中指定本机 mgy 路径，或从官方 Releases 下载后放入程序同目录。
              </div>
            </div>
          </div>
          <button className="btn btn-sm" onClick={onGoToSettings}>
            前往设置
          </button>
        </div>
      )}

      {overview.mgy_found && !overview.v1_ready && (
        <div className="banner banner-warn">
          <div className="banner-body">
            <AlertTriangle size={18} style={{ color: "var(--warn)", flexShrink: 0, marginTop: 1 }} />
            <div>
              <div className="banner-title">当前 mgy 版本较旧</div>
              <div className="banner-desc">
                建议升级官方 mgy，以获得扫码自动回执、离线设备管理、优雅停止与一键更新等完整能力。
              </div>
            </div>
          </div>
          <button className="btn btn-sm" onClick={onGoToSettings}>
            检查更新
          </button>
        </div>
      )}

      {overview.ownership === "running_external" && (
        <div className="banner banner-warn">
          <div className="banner-body">
            <AlertTriangle size={18} style={{ color: "var(--warn)", flexShrink: 0, marginTop: 1 }} />
            <div>
              <div className="banner-title">检测到外部 mgy 实例正在运行</div>
              <div className="banner-desc">
                当前端口 {overview.listen_port} 由外部进程{overview.service_running ? "（后台服务）" : ""}占用。为避免双进程冲突，本桌面端暂不重复拉起；你可以先优雅停止外部实例再切换由本桌面端托管。
              </div>
            </div>
          </div>
          <div style={{ display: "flex", gap: 8, flexShrink: 0, flexWrap: "wrap" }}>
            {!confirmTakeover ? (
              <button
                className="btn btn-sm"
                disabled={busy}
                onClick={() => setConfirmTakeover(true)}
              >
                停止外部实例并托管
              </button>
            ) : (
              <>
                <button
                  className="btn btn-sm btn-danger"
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
                      ? "dot-ok"
                      : "dot-warn"
                    : "dot-off"
                }`}
              />
              {overview.gateway_online
                ? overview.ownership === "running_managed"
                  ? "托管运行中"
                  : "外部运行中"
                : "已停止"}
            </div>
            <div className="status-sub mono">
              {overview.listen_host}:{overview.listen_port}
              {overview.running_version ? ` · v${overview.running_version}` : ""}
            </div>
          </div>

          <div className="status-cell">
            <div className="status-label">上游 Antigravity</div>
            <div className="status-value">
              <span
                className={`dot ${
                  overview.upstream_state === "connected"
                    ? "dot-ok"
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
            <div className="status-sub mono">
              {overview.upstream_state === "connected"
                ? `v${overview.upstream_version || "?"} · 端口 ${overview.upstream_port}`
                : overview.upstream_reason || "请确认 Antigravity 已启动"}
            </div>
          </div>

          <div className="status-cell">
            <div className="status-label">安全与加密</div>
            <div className="status-value">
              <Lock size={15} style={{ color: overview.e2ee_enabled ? "var(--ok)" : "var(--text-muted)" }} />
              {overview.e2ee_enabled ? "E2EE 已启用" : "本地模式"}
            </div>
            <div className="status-sub">
              局域网：{overview.trust_lan ? "免配对信任" : "强制配对"}
            </div>
          </div>

          <div className="status-cell">
            <div className="status-label">已配对设备</div>
            <div className="status-value tabular">
              {overview.paired_device_count !== null
                ? `${overview.paired_device_count} 台`
                : "—"}
            </div>
            <div className="status-sub">
              {overview.gateway_name || "本机网关"}
            </div>
          </div>
        </div>
      </div>

      <div className="section">
        <div className="section-header">
          <h2 className="section-title">访问端点</h2>
          <button className="btn btn-sm btn-ghost" disabled={busy} onClick={onRefresh}>
            <RefreshCw size={13} />
            刷新状态
          </button>
        </div>
        <div className="panel">
          <div className="kv-row">
            <div className="kv-left">
              <span className="pill pill-blue" style={{ flexShrink: 0 }}>本机</span>
              <span className="kv-val mono" title={overview.workbench_url}>{overview.workbench_url}</span>
            </div>
            <div style={{ display: "flex", gap: 6, flexShrink: 0 }}>
              <button
                className="btn btn-sm btn-ghost"
                onClick={() => copyText("local", overview.workbench_url)}
              >
                {copiedKey === "local" ? <Check size={13} /> : <Copy size={13} />}
                {copiedKey === "local" ? "已复制" : "复制"}
              </button>
              <button
                className="btn btn-sm"
                disabled={!overview.gateway_online}
                onClick={() => desktopApi.openExternalUrl(overview.workbench_url)}
              >
                <ExternalLink size={13} />
                打开工作台
              </button>
            </div>
          </div>

          {overview.endpoints.map((ep) => (
            <div className="kv-row" key={`${ep.type}-${ep.url}`}>
              <div className="kv-left">
                <span className={`pill ${ep.type === "relay" ? "pill-ok" : "pill-muted"}`} style={{ flexShrink: 0 }}>
                  <Radio size={11} />
                  {ep.type}
                </span>
                <span className="kv-val mono" title={ep.url}>{ep.url}</span>
              </div>
              <div style={{ display: "flex", gap: 6, flexShrink: 0 }}>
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
          <span className="section-hint">
            安装来源：{overview.install_source}
            {overview.managed_pid ? ` · PID ${overview.managed_pid}` : ""}
            {overview.v1_ready ? " · CLI v1" : ""}
          </span>
        </div>
        <div className="panel">
          <div className="kv-row">
            <div className="kv-left">
              <FolderOpen size={14} style={{ color: "var(--text-muted)", flexShrink: 0 }} />
              <span className="kv-key">mgy 程序路径</span>
              <span className="kv-val mono" title={overview.mgy_path || "未配置"}>{overview.mgy_path || "未配置"}</span>
            </div>
            {overview.mgy_path && (
              <button
                className="btn btn-sm btn-ghost"
                style={{ flexShrink: 0 }}
                onClick={() => copyText("mgy_path", overview.mgy_path)}
              >
                {copiedKey === "mgy_path" ? <Check size={13} /> : <Copy size={13} />}
              </button>
            )}
          </div>
          <div className="kv-row">
            <div className="kv-left">
              <FolderOpen size={14} style={{ color: "var(--text-muted)", flexShrink: 0 }} />
              <span className="kv-key">数据目录</span>
              <span className="kv-val mono" title={overview.data_dir}>{overview.data_dir}</span>
            </div>
            <button
              className="btn btn-sm btn-ghost"
              style={{ flexShrink: 0 }}
              onClick={() => copyText("data_dir", overview.data_dir)}
            >
              {copiedKey === "data_dir" ? <Check size={13} /> : <Copy size={13} />}
            </button>
          </div>
          <div className="kv-row">
            <div className="kv-left">
              <FolderOpen size={14} style={{ color: "var(--text-muted)", flexShrink: 0 }} />
              <span className="kv-key">配置文件</span>
              <span className="kv-val mono" title={overview.env_path}>{overview.env_path}</span>
            </div>
            <button
              className="btn btn-sm btn-ghost"
              style={{ flexShrink: 0 }}
              onClick={() => copyText("env_path", overview.env_path)}
            >
              {copiedKey === "env_path" ? <Check size={13} /> : <Copy size={13} />}
            </button>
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
                        className="btn btn-sm btn-danger"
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
