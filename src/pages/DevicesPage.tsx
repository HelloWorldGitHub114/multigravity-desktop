import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { RefreshCw, ShieldCheck, Smartphone, Trash2 } from "lucide-react";
import { desktopApi } from "../lib/api";
import type { GatewayOverview, PairedDeviceView } from "../lib/types";

interface Props {
  overview: GatewayOverview | null;
  onGoToPair: () => void;
  onDevicesChanged: () => void;
}

export function DevicesPage({ overview, onGoToPair, onDevicesChanged }: Props) {
  const [devices, setDevices] = useState<PairedDeviceView[]>([]);
  const [listSource, setListSource] = useState<"online" | "offline" | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [confirmId, setConfirmId] = useState<string | null>(null);
  const [revokingId, setRevokingId] = useState<string | null>(null);
  const [confirmClearAll, setConfirmClearAll] = useState(false);
  const [clearingAll, setClearingAll] = useState(false);

  const loadSeqRef = useRef(0);

  const supportsDevicesV1 = Boolean(
    overview?.mgy_found && overview?.capabilities.includes("devices.v1"),
  );
  const canLoad = Boolean(supportsDevicesV1);

  const devicesFingerprint = useMemo(
    () => devices.map((d) => d.id).join(","),
    [devices],
  );

  // 数据目录、在线来源或设备集合发生变化时重置确认态，避免对旧集合误触发清空
  useEffect(() => {
    setConfirmClearAll(false);
    setConfirmId(null);
  }, [overview?.data_dir, listSource, devicesFingerprint]);

  const load = useCallback(async () => {
    loadSeqRef.current += 1;
    const mySeq = loadSeqRef.current;

    if (!canLoad) {
      setDevices([]);
      setListSource(null);
      return;
    }
    setLoading(true);
    setError(null);
    try {
      const res = await desktopApi.listDevices();
      if (loadSeqRef.current !== mySeq) return;
      setDevices(res.devices);
      setListSource(res.source);
    } catch (e) {
      if (loadSeqRef.current !== mySeq) return;
      setError(String(e));
      setListSource(null);
    } finally {
      if (loadSeqRef.current === mySeq) {
        setLoading(false);
      }
    }
  }, [canLoad]);

  useEffect(() => {
    void load();
  }, [load, overview?.gateway_online, overview?.data_dir]);

  const actionLocked = loading || clearingAll || revokingId !== null;

  const handleRevoke = async (id: string) => {
    setRevokingId(id);
    setError(null);
    try {
      await desktopApi.revokeDevice(id);
      setConfirmId(null);
      await load();
      onDevicesChanged();
    } catch (e) {
      setError(String(e));
    } finally {
      setRevokingId(null);
    }
  };

  const handleClearAll = async () => {
    setClearingAll(true);
    setError(null);
    try {
      await desktopApi.revokeAllDevices();
      setConfirmClearAll(false);
      setConfirmId(null);
      await load();
      onDevicesChanged();
    } catch (e) {
      setError(String(e));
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

  if (!canLoad) {
    return (
      <div className="panel">
        <div className="empty-state">
          <Smartphone size={30} style={{ color: "var(--text-muted)" }} />
          <div className="empty-title">
            {overview?.mgy_found ? "请升级官方 mgy" : "未找到官方 mgy"}
          </div>
          <div className="empty-desc">
            升级至支持 `devices.v1` 的官方 mgy 后，无论网关在线或离线均可直接查看并吊销已配对设备。
          </div>
        </div>
      </div>
    );
  }

  return (
    <div>
      {error && (
        <div className="banner banner-danger">
          <div className="banner-body">
            <div>
              <div className="banner-title">设备操作失败</div>
              <div className="banner-desc">{error}</div>
            </div>
          </div>
        </div>
      )}

      <div className="section-header">
        <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
          <h2 className="section-title tabular">已授权设备（{devices.length}）</h2>
          {listSource === "online" && (
            <span className="pill pill-ok" style={{ textTransform: "none" }}>
              在线同步
            </span>
          )}
          {listSource === "offline" && (
            <span className="pill pill-warn" style={{ textTransform: "none" }}>
              离线读取
            </span>
          )}
        </div>
        <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
          {devices.length > 0 && supportsDevicesV1 && (
            confirmClearAll ? (
              <>
                <button
                  className="btn btn-sm btn-danger"
                  disabled={actionLocked}
                  onClick={() => void handleClearAll()}
                >
                  {clearingAll ? "正在清空..." : "确认清空全部"}
                </button>
                <button
                  className="btn btn-sm btn-ghost"
                  disabled={clearingAll}
                  onClick={() => setConfirmClearAll(false)}
                >
                  取消
                </button>
              </>
            ) : (
              <button
                className="btn btn-sm btn-ghost"
                style={{ color: "var(--danger)" }}
                disabled={actionLocked}
                onClick={() => setConfirmClearAll(true)}
              >
                <Trash2 size={13} />
                清空全部
              </button>
            )
          )}
          <button className="btn btn-sm" disabled={actionLocked} onClick={() => void load()}>
            <RefreshCw size={13} />
            刷新列表
          </button>
        </div>
      </div>

      <div className="panel">
        {devices.length === 0 ? (
          <div className="empty-state">
            <Smartphone size={30} style={{ color: "var(--text-muted)" }} />
            <div className="empty-title">暂无已配对设备</div>
            <div className="empty-desc">
              前往「扫码配对」生成高清二维码，使用手机端扫描即可完成授权。
            </div>
            <button className="btn btn-primary btn-sm" onClick={onGoToPair}>
              去扫码配对
            </button>
          </div>
        ) : (
          <table className="data-table">
            <thead>
              <tr>
                <th>设备名称</th>
                <th>平台</th>
                <th>加密状态</th>
                <th>最近活跃</th>
                <th style={{ width: 150, textAlign: "right" }}>操作</th>
              </tr>
            </thead>
            <tbody>
              {devices.map((dev) => (
                <tr key={dev.id}>
                  <td>
                    <div style={{ fontWeight: 500 }}>{dev.name}</div>
                    <div
                      className="mono"
                      style={{ fontSize: 11, color: "var(--text-muted)", wordBreak: "break-all" }}
                    >
                      {dev.id}
                    </div>
                  </td>
                  <td>
                    <span className="pill pill-muted">{dev.platform}</span>
                  </td>
                  <td>
                    {dev.e2ee_ready ? (
                      <span className="pill pill-ok">
                        <ShieldCheck size={12} />
                        E2EE
                      </span>
                    ) : (
                      <span className="pill pill-muted">标准</span>
                    )}
                  </td>
                  <td className="tabular" style={{ color: "var(--text-secondary)" }}>
                    <div>{formatTime(dev.last_seen_at || dev.created_at)}</div>
                    {dev.last_seen_ip && (
                      <div className="mono" style={{ fontSize: 11, color: "var(--text-muted)" }}>
                        {dev.last_seen_ip}
                      </div>
                    )}
                  </td>
                  <td style={{ textAlign: "right" }}>
                    {confirmId === dev.id ? (
                      <div style={{ display: "inline-flex", gap: 6 }}>
                        <button
                          className="btn btn-sm btn-danger"
                          disabled={actionLocked}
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
                        style={{ color: "var(--danger)" }}
                        disabled={actionLocked}
                        onClick={() => setConfirmId(dev.id)}
                      >
                        <Trash2 size={13} />
                        吊销
                      </button>
                    )}
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        )}
      </div>
    </div>
  );
}
