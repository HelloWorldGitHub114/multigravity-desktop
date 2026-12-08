import { useCallback, useEffect, useState } from "react";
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
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [confirmId, setConfirmId] = useState<string | null>(null);
  const [revokingId, setRevokingId] = useState<string | null>(null);

  const load = useCallback(async () => {
    if (!overview?.gateway_online) {
      setDevices([]);
      return;
    }
    setLoading(true);
    setError(null);
    try {
      const list = await desktopApi.listDevices();
      setDevices(list);
    } catch (e) {
      setError(String(e));
    } finally {
      setLoading(false);
    }
  }, [overview?.gateway_online]);

  useEffect(() => {
    void load();
  }, [load]);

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

  const formatTime = (iso: string) => {
    if (!iso) return "—";
    const ms = Date.parse(iso);
    if (Number.isNaN(ms)) return iso;
    return new Date(ms).toLocaleString("zh-CN", { hour12: false });
  };

  if (!overview?.gateway_online) {
    return (
      <div className="panel">
        <div className="empty-state">
          <Smartphone size={30} style={{ color: "var(--text-muted)" }} />
          <div className="empty-title">网关未运行</div>
          <div className="empty-desc">启动本地网关后即可查看并在线吊销已配对设备。</div>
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
        <h2 className="section-title tabular">已授权设备（{devices.length}）</h2>
        <button className="btn btn-sm" disabled={loading} onClick={() => void load()}>
          <RefreshCw size={13} />
          刷新列表
        </button>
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
                    {formatTime(dev.last_seen_at || dev.created_at)}
                  </td>
                  <td style={{ textAlign: "right" }}>
                    {confirmId === dev.id ? (
                      <div style={{ display: "inline-flex", gap: 6 }}>
                        <button
                          className="btn btn-sm btn-danger"
                          disabled={revokingId === dev.id}
                          onClick={() => void handleRevoke(dev.id)}
                        >
                          确认吊销
                        </button>
                        <button
                          className="btn btn-sm btn-ghost"
                          onClick={() => setConfirmId(null)}
                        >
                          取消
                        </button>
                      </div>
                    ) : (
                      <button
                        className="btn btn-sm btn-ghost"
                        style={{ color: "var(--danger)" }}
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
