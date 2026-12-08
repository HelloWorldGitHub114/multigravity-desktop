import { useEffect, useState } from "react";
import QRCode from "qrcode";
import { Check, Clock, Copy, QrCode, RefreshCw } from "lucide-react";
import { desktopApi } from "../lib/api";
import type { GatewayOverview, PairingSessionInfo } from "../lib/types";

interface Props {
  overview: GatewayOverview | null;
  onStartGateway: () => void;
}

export function PairPage({ overview, onStartGateway }: Props) {
  const [session, setSession] = useState<PairingSessionInfo | null>(null);
  const [qrDataUrl, setQrDataUrl] = useState<string>("");
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [remainingSec, setRemainingSec] = useState<number>(0);
  const [copiedKey, setCopiedKey] = useState<string | null>(null);

  const issueCode = async () => {
    setLoading(true);
    setError(null);
    try {
      const s = await desktopApi.createPairingSession();
      setSession(s);
      const dataUrl = await QRCode.toDataURL(s.uri, {
        width: 448,
        margin: 2,
        errorCorrectionLevel: "M",
        color: { dark: "#0f172a", light: "#ffffff" },
      });
      setQrDataUrl(dataUrl);
      const expMs = Date.parse(s.expires_at);
      if (!Number.isNaN(expMs)) {
        setRemainingSec(Math.max(0, Math.floor((expMs - Date.now()) / 1000)));
      } else {
        setRemainingSec(300);
      }
    } catch (e) {
      setError(String(e));
    } finally {
      setLoading(false);
    }
  };

  useEffect(() => {
    if (!session) return;
    const timer = window.setInterval(() => {
      const expMs = Date.parse(session.expires_at);
      if (!Number.isNaN(expMs)) {
        setRemainingSec(Math.max(0, Math.floor((expMs - Date.now()) / 1000)));
      } else {
        setRemainingSec((prev) => Math.max(0, prev - 1));
      }
    }, 1000);
    return () => window.clearInterval(timer);
  }, [session]);

  const copyVal = async (key: string, val: string) => {
    try {
      await navigator.clipboard.writeText(val);
      setCopiedKey(key);
      window.setTimeout(() => setCopiedKey(null), 1600);
    } catch {
      // Ignore
    }
  };

  const formatCountdown = (sec: number) => {
    const m = Math.floor(sec / 60);
    const s = sec % 60;
    return `${String(m).padStart(2, "0")}:${String(s).padStart(2, "0")}`;
  };

  if (!overview?.gateway_online) {
    return (
      <div className="panel">
        <div className="empty-state">
          <QrCode size={32} style={{ color: "var(--text-muted)" }} />
          <div className="empty-title">请先启动本地网关</div>
          <div className="empty-desc">
            配对码需要由运行中的本地网关实时签发，启动网关后即可生成高清扫码卡片。
          </div>
          <button className="btn btn-primary" onClick={onStartGateway}>
            启动网关
          </button>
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
              <div className="banner-title">生成配对码失败</div>
              <div className="banner-desc">{error}</div>
            </div>
          </div>
        </div>
      )}

      {!session ? (
        <div className="panel">
          <div className="empty-state">
            <QrCode size={34} style={{ color: "var(--accent)" }} />
            <div className="empty-title">生成一次性高清配对二维码</div>
            <div className="empty-desc">
              使用 Multigravity 手机 App 扫码即可自动完成配对与端到端加密握手。每个配对码默认有效 5 分钟，仅驻留内存，不会写入运行日志。
            </div>
            <button className="btn btn-primary" disabled={loading} onClick={issueCode}>
              <QrCode size={15} />
              {loading ? "正在生成..." : "立即生成配对二维码"}
            </button>
          </div>
        </div>
      ) : (
        <div className="pair-layout">
          <div className="qr-frame">
            {qrDataUrl ? (
              <img
                className="qr-img"
                src={qrDataUrl}
                alt="Multigravity 配对二维码"
                style={{ opacity: remainingSec === 0 ? 0.25 : 1 }}
              />
            ) : null}
            <div
              style={{
                display: "flex",
                alignItems: "center",
                gap: 6,
                fontSize: 13,
                color: remainingSec === 0 ? "var(--danger)" : "var(--text-secondary)",
                fontWeight: 500,
              }}
              className="tabular"
            >
              <Clock size={14} />
              {remainingSec > 0 ? `有效期剩余 ${formatCountdown(remainingSec)}` : "当前配对码已过期"}
            </div>
            <button
              className="btn btn-sm"
              style={{ width: "100%" }}
              disabled={loading}
              onClick={issueCode}
            >
              <RefreshCw size={13} />
              {loading ? "正在刷新..." : "重新生成新配对码"}
            </button>
          </div>

          <div style={{ minWidth: 0 }}>
            <div className="section">
              <div className="section-header" style={{ marginBottom: 4 }}>
                <h2 className="section-title">一次性配对码</h2>
              </div>
              <div className="section-hint" style={{ marginBottom: 10 }}>
                打开手机 App 扫描左侧二维码，或手动复制下方配对码完成配对
              </div>
              <div className="pair-code-box mono">
                <span>{session.code}</span>
              </div>
              <div className="pair-actions">
                <button
                  className="btn"
                  onClick={() => copyVal("code", session.code)}
                >
                  {copiedKey === "code" ? <Check size={14} /> : <Copy size={14} />}
                  {copiedKey === "code" ? "已复制配对码" : "复制配对码"}
                </button>
                <button
                  className="btn"
                  onClick={() => copyVal("uri", session.uri)}
                >
                  {copiedKey === "uri" ? <Check size={14} /> : <Copy size={14} />}
                  {copiedKey === "uri" ? "已复制配对链接" : "复制完整链接"}
                </button>
              </div>
            </div>

            <div className="section">
              <div className="section-header">
                <h2 className="section-title">可用连接地址</h2>
              </div>
              <div className="panel">
                {session.endpoints.length === 0 ? (
                  <div className="kv-row">
                    <div className="kv-left">
                      <span className="kv-key">本机地址</span>
                      <span className="kv-val mono" title={overview.workbench_url}>
                        {overview.workbench_url}
                      </span>
                    </div>
                  </div>
                ) : (
                  session.endpoints.map((ep) => (
                    <div className="kv-row" key={`${ep.type}-${ep.url}`}>
                      <div className="kv-left">
                        <span className="pill pill-muted" style={{ flexShrink: 0 }}>
                          {ep.type}
                        </span>
                        <span className="kv-val mono" title={ep.url}>
                          {ep.url}
                        </span>
                      </div>
                      <button
                        className="btn btn-sm btn-ghost"
                        style={{ flexShrink: 0 }}
                        onClick={() => copyVal(ep.url, ep.url)}
                      >
                        {copiedKey === ep.url ? <Check size={13} /> : <Copy size={13} />}
                        {copiedKey === ep.url ? "已复制" : "复制"}
                      </button>
                    </div>
                  ))
                )}
              </div>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}
