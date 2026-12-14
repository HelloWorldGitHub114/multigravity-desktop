import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { AlertTriangle, RefreshCw, ShieldCheck, Smartphone, Trash2 } from "lucide-react";
import { desktopApi } from "../lib/api";
import type { GatewayOverview, PairedDeviceView } from "../lib/types";

interface Props {
  overview: GatewayOverview | null;
  onGoToPair: () => void;
  onGoToUpdate: () => void;
  onDevicesChanged: () => void;
}

export function DevicesPage({
  overview,
  onGoToPair,
  onGoToUpdate,
  onDevicesChanged,
}: Props) {
  const [devices, setDevices] = useState<PairedDeviceView[]>([]);
  const [listSource, setListSource] = useState<"online" | "offline" | null>(null);
  const [listWarnings, setListWarnings] = useState<string[]>([]);
  const [listStale, setListStale] = useState(false);
  const [loading, setLoading] = useState(false);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);
  const [confirmId, setConfirmId] = useState<string | null>(null);
  const [revokingId, setRevokingId] = useState<string | null>(null);
  const [confirmClearAll, setConfirmClearAll] = useState(false);
  const [clearingAll, setClearingAll] = useState(false);

  const loadSeqRef = useRef(0);
  const confirmedClearIdsRef = useRef<string[] | null>(null);
  const supportsDevicesV1 = Boolean(
    overview?.mgy_found && overview?.capabilities.includes("devices.v1"),
  );

  const devicesFingerprint = useMemo(
    () =>
      devices
        .map((d) => d.id)
        .slice()
        .sort()
        .join(","),
    [devices],
  );

  useEffect(() => {
    setConfirmClearAll(false);
    confirmedClearIdsRef.current = null;
    setConfirmId(null);
  }, [
    overview?.data_dir,
    overview?.gateway_id,
    overview?.managed_pid,
    overview?.paired_device_count,
    listSource,
    devicesFingerprint,
  ]);

  const load = useCallback(async () => {
    loadSeqRef.current += 1;
    const mySeq = loadSeqRef.current;

    if (!supportsDevicesV1) {
      setDevices([]);
      setListSource(null);
      setListWarnings([]);
      setListStale(false);
      return;
    }
    setLoading(true);
    setLoadError(null);
    try {
      const res = await desktopApi.listDevices();
      if (loadSeqRef.current !== mySeq) return;
      setDevices(res.devices);
      setListSource(res.source);
      setListWarnings(res.warnings ?? []);
      setListStale(false);
    } catch (e) {
      if (loadSeqRef.current !== mySeq) return;
      // 刷新失败时保留原有只读来源与告警标记，并锁定吊销操作直到下一次成功拉取
      setLoadError(String(e));
      setListStale(true);
    } finally {
      if (loadSeqRef.current === mySeq) {
        setLoading(false);
      }
    }
  }, [supportsDevicesV1]);

  useEffect(() => {
    void load();
  }, [
    load,
    overview?.gateway_online,
    overview?.control_endpoint_unavailable,
    overview?.data_dir,
    overview?.gateway_id,
    overview?.managed_pid,
    overview?.paired_device_count,
  ]);

  const controlEndpointUnavailable =
    listWarnings.includes("no_loopback_control_endpoint") ||
    Boolean(overview?.control_endpoint_unavailable);
  const isReadOnlyOffline = listSource === "offline" && controlEndpointUnavailable;
  const actionLocked = loading || clearingAll || revokingId !== null;
  const revokeLocked = actionLocked || isReadOnlyOffline || listStale || listSource === null;

  const handleRevoke = async (id: string) => {
    setRevokingId(id);
    setActionError(null);
    try {
      await desktopApi.revokeDevice(id);
      setConfirmId(null);
      await load();
      onDevicesChanged();
    } catch (e) {
      setActionError(String(e));
    } finally {
      setRevokingId(null);
    }
  };

  const handleClearAll = async () => {
    const expectedIds = confirmedClearIdsRef.current;
    if (!expectedIds || expectedIds.length === 0) {
      setConfirmClearAll(false);
      confirmedClearIdsRef.current = null;
      return;
    }
    const expectedFingerprint = expectedIds.slice().sort().join(",");
    setClearingAll(true);
    setActionError(null);
    try {
      // 执行前先拉取实时设备快照核对 ID 集合；真正执行时仅按已确认 ID 逐台吊销，绝不波及并发新配对设备
      const latest = await desktopApi.listDevices();
      const latestFingerprint = latest.devices
        .map((d) => d.id)
        .slice()
        .sort()
        .join(",");
      if (latestFingerprint !== expectedFingerprint) {
        setDevices(latest.devices);
        setListSource(latest.source);
        setListWarnings(latest.warnings ?? []);
        setListStale(false);
        setConfirmClearAll(false);
        confirmedClearIdsRef.current = null;
        setConfirmId(null);
        setActionError("设备列表已发生变化，已刷新最新列表并取消本次清空，请核对后再确认。");
        return;
      }
      const res = await desktopApi.revokeDevices(expectedIds);
      setConfirmClearAll(false);
      confirmedClearIdsRef.current = null;
      setConfirmId(null);
      await load();
      onDevicesChanged();
      if (res.failed.length > 0) {
        const failedSummary = res.failed
          .map((item) => `${item.device_id}（${item.error}）`)
          .join("；");
        setActionError(
          `已吊销 ${res.revoked_count} 台设备，仍有 ${res.failed.length} 台失败：${failedSummary}`,
        );
      }
    } catch (e) {
      setActionError(String(e));
    } finally {
      setClearingAll(false);
    }
  };

  const formatTime = (iso: string) => {
    if (!iso) return "—";
    const ms = Date.parse(iso);
    if (Number.isNaN(ms)) return iso;
    return new Date(ms).toLocaleString("zh-CN", { hour12: false });
  };

  if (!supportsDevicesV1) {
    return (
      <div className="list-card">
        <div className="empty-state">
          <div className="empty-icon">
            <Smartphone size={22} />
          </div>
          <div className="empty-title">
            {overview?.mgy_found ? "当前 mgy 版本不支持设备管理" : "未找到官方 mgy"}
          </div>
          <div className="empty-desc">
            升级至最新版官方 mgy 后，无论网关在线或离线均可直接查看并吊销已配对设备。
          </div>
          <button className="btn btn-primary btn-sm" onClick={onGoToUpdate}>
            前往更新
          </button>
        </div>
      </div>
    );
  }

  return (
    <div>
      {actionError && (
        <div className="banner banner-danger">
          <div className="banner-body">
            <div>
              <div className="banner-title">设备操作失败</div>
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

      {loadError && (
        <div className="banner banner-danger">
          <div className="banner-body">
            <div>
              <div className="banner-title">加载设备列表失败</div>
              <div className="banner-desc">{loadError}</div>
            </div>
          </div>
        </div>
      )}

      {isReadOnlyOffline && (
        <div className="banner banner-warn">
          <div className="banner-body">
            <AlertTriangle
              size={16}
              style={{ color: "var(--warn)", flexShrink: 0, marginTop: 1 }}
            />
            <div>
              <div className="banner-title">当前网关控制端点不可用，设备列表处于只读状态</div>
              <div className="banner-desc">
                网关实例正在运行但未监听本机回环地址，为避免与内存中的会话凭据不一致，已暂时禁用吊销操作；请先停止网关或将监听地址改为全网卡/本机后再管理设备。
              </div>
            </div>
          </div>
        </div>
      )}

      <div className="section-header">
        <div style={{ display: "flex", alignItems: "center", gap: 10, flexWrap: "wrap" }}>
          <h2 className="section-title tabular">已授权设备（{devices.length}）</h2>
          {listSource === "offline" && (
            <span className="section-hint">
              {isReadOnlyOffline
                ? "控制端点不可用，仅只读显示本地记录"
                : "网关未运行，显示本地记录"}
            </span>
          )}
        </div>
        <div style={{ display: "flex", alignItems: "center", gap: 4, flexWrap: "wrap" }}>
          {devices.length > 0 &&
            (confirmClearAll ? (
              <>
                <button
                  className="btn btn-sm btn-danger-solid"
                  disabled={revokeLocked}
                  onClick={() => void handleClearAll()}
                >
                  {clearingAll ? "正在清空…" : "确认清空全部"}
                </button>
                <button
                  className="btn btn-sm btn-ghost"
                  disabled={clearingAll}
                  onClick={() => {
                    setConfirmClearAll(false);
                    confirmedClearIdsRef.current = null;
                  }}
                >
                  取消
                </button>
              </>
            ) : (
              <button
                className="btn btn-sm btn-ghost"
                style={{ color: "var(--danger-text)" }}
                disabled={revokeLocked}
                title={isReadOnlyOffline ? "控制端点不可用时无法吊销设备" : undefined}
                onClick={() => {
                  confirmedClearIdsRef.current = devices.map((d) => d.id);
                  setConfirmClearAll(true);
                }}
              >
                <Trash2 size={13} />
                清空全部
              </button>
            ))}
          <button
            className="btn btn-sm btn-ghost btn-icon"
            title="刷新列表"
            aria-label="刷新列表"
            disabled={actionLocked}
            onClick={() => void load()}
          >
            <RefreshCw size={13} className={loading ? "spin" : undefined} />
          </button>
        </div>
      </div>

      <div className="list-card">
        {devices.length === 0 ? (
          <div className="empty-state">
            <div className="empty-icon">
              <Smartphone size={22} />
            </div>
            <div className="empty-title">暂无已配对设备</div>
            <div className="empty-desc">
              前往「扫码配对」生成二维码，使用手机 App 扫描即可完成授权。
            </div>
            <button className="btn btn-primary btn-sm" onClick={onGoToPair}>
              去扫码配对
            </button>
          </div>
        ) : (
          <>
            <div className="dev-row dev-head">
              <span>设备名称</span>
              <span>平台</span>
              <span>加密</span>
              <span>最近活跃</span>
              <span style={{ textAlign: "right" }}>操作</span>
            </div>
            {devices.map((dev) => (
              <div className="dev-row" key={dev.id}>
                <div style={{ minWidth: 0 }}>
                  <div
                    style={{
                      fontWeight: 500,
                      color: "var(--text-primary)",
                      overflowWrap: "anywhere",
                    }}
                    title={dev.name}
                  >
                    {dev.name}
                  </div>
                  <div
                    className="mono"
                    style={{ fontSize: 11, color: "var(--text-muted)", wordBreak: "break-all" }}
                  >
                    {dev.id}
                  </div>
                </div>
                <div>
                  <span className="chip">{dev.platform}</span>
                </div>
                <div>
                  {dev.e2ee_ready ? (
                    <span className="chip chip-ok">
                      <ShieldCheck size={12} />
                      E2EE
                    </span>
                  ) : (
                    <span style={{ color: "var(--text-muted)", fontSize: 12 }}>未加密</span>
                  )}
                </div>
                <div className="tabular" style={{ fontSize: 12, color: "var(--text-secondary)" }}>
                  <div>{formatTime(dev.last_seen_at || dev.created_at)}</div>
                  {dev.last_seen_ip && (
                    <div className="mono" style={{ fontSize: 11, color: "var(--text-muted)" }}>
                      {dev.last_seen_ip}
                    </div>
                  )}
                </div>
                <div style={{ textAlign: "right", whiteSpace: "nowrap" }}>
                  {confirmId === dev.id ? (
                    <div style={{ display: "inline-flex", gap: 6 }}>
                      <button
                        className="btn btn-sm btn-danger-solid"
                        disabled={revokeLocked}
                        onClick={() => void handleRevoke(dev.id)}
                      >
                        确认吊销
                      </button>
                      <button
                        className="btn btn-sm btn-ghost"
                        disabled={revokingId === dev.id}
                        onClick={() => setConfirmId(null)}
                      >
                        取消
                      </button>
                    </div>
                  ) : (
                    <button
                      className="btn btn-sm btn-ghost"
                      style={{ color: "var(--danger-text)" }}
                      disabled={revokeLocked}
                      title={isReadOnlyOffline ? "控制端点不可用时无法吊销设备" : undefined}
                      onClick={() => setConfirmId(dev.id)}
                    >
                      <Trash2 size={13} />
                      吊销
                    </button>
                  )}
                </div>
              </div>
            ))}
          </>
        )}
      </div>
    </div>
  );
}
