import { useCallback, useEffect, useRef, useState } from "react";
import QRCode from "qrcode";
import {
  AlertTriangle,
  Check,
  CheckCircle2,
  Clock,
  Copy,
  QrCode,
  RefreshCw,
  ShieldCheck,
} from "lucide-react";
import { desktopApi } from "../lib/api";
import type {
  GatewayOverview,
  PairingSessionInfo,
  PairWaitResult,
  PairWaitStatus,
} from "../lib/types";

interface Props {
  overview: GatewayOverview | null;
  onStartGateway: () => void;
  onPaired: () => void;
}

export function PairPage({ overview, onStartGateway, onPaired }: Props) {
  const [session, setSession] = useState<PairingSessionInfo | null>(null);
  const [qrDataUrl, setQrDataUrl] = useState<string>("");
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [remainingSec, setRemainingSec] = useState<number>(0);
  const [copiedKey, setCopiedKey] = useState<string | null>(null);
  const [waitStatus, setWaitStatus] = useState<"idle" | "waiting" | PairWaitStatus>("idle");
  const [waitResult, setWaitResult] = useState<PairWaitResult | null>(null);

  // 递增代际号与挂载标记，防止切换页面、重生成或断线抖动造成 loading 卡死或陈旧回写
  const waitSeqRef = useRef(0);
  const mountedRef = useRef(true);
  const onPairedRef = useRef(onPaired);
  onPairedRef.current = onPaired;

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      waitSeqRef.current += 1;
      void desktopApi.cancelPairWait().catch(() => {});
    };
  }, []);

  useEffect(() => {
    if (!overview?.gateway_online) {
      waitSeqRef.current += 1;
      void desktopApi.cancelPairWait().catch(() => {});
      setLoading(false);
      setSession(null);
      setQrDataUrl("");
      setRemainingSec(0);
      setWaitStatus("idle");
      setWaitResult(null);
    }
  }, [overview?.gateway_online]);

  const startWaiting = useCallback((sessionId: string, timeoutSec: number, mySeq: number) => {
    const clamped = Math.max(15, Math.min(300, timeoutSec));
    setWaitStatus("waiting");
    setWaitResult(null);
    void desktopApi
      .waitPairingSession(sessionId, clamped)
      .then((res) => {
        if (!mountedRef.current || waitSeqRef.current !== mySeq || res.status === "cancelled") {
          return;
        }
        setWaitResult(res);
        setWaitStatus(res.status);
        if (res.status === "paired") {
          onPairedRef.current();
        }
      })
      .catch((e) => {
        if (!mountedRef.current || waitSeqRef.current !== mySeq) return;
        setWaitResult({
          status: "failed",
          device: null,
          message: String(e),
        });
        setWaitStatus("failed");
      });
  }, []);

  const issueCode = async () => {
    waitSeqRef.current += 1;
    const mySeq = waitSeqRef.current;

    setLoading(true);
    setError(null);
    setWaitStatus("idle");
    setWaitResult(null);

    try {
      await desktopApi.cancelPairWait().catch(() => {});
      if (!mountedRef.current || waitSeqRef.current !== mySeq) return;

      const s = await desktopApi.createPairingSession();
      if (!mountedRef.current || waitSeqRef.current !== mySeq) return;

      const dataUrl = await QRCode.toDataURL(s.uri, {
        width: 448,
        margin: 2,
        errorCorrectionLevel: "M",
        color: { dark: "#0f172a", light: "#ffffff" },
      });
      if (!mountedRef.current || waitSeqRef.current !== mySeq) return;

      setSession(s);
      setQrDataUrl(dataUrl);
      const expMs = Date.parse(s.expires_at);
      let initialSec = s.expires_in_seconds > 0 ? s.expires_in_seconds : 300;
      if (!Number.isNaN(expMs)) {
        const diff = Math.max(0, Math.floor((expMs - Date.now()) / 1000));
        if (diff > 0) initialSec = diff;
      }
      setRemainingSec(initialSec);

      if (s.supports_wait && s.session_id) {
        startWaiting(s.session_id, initialSec, mySeq);
      }
    } catch (e) {
      if (mountedRef.current && waitSeqRef.current === mySeq) {
        setError(String(e));
      }
    } finally {
      if (mountedRef.current) {
        setLoading(false);
      }
    }
  };

  const handleResumeWait = () => {
    if (!session?.session_id || remainingSec <= 0) return;
    waitSeqRef.current += 1;
    startWaiting(session.session_id, remainingSec, waitSeqRef.current);
  };

  useEffect(() => {
    if (!session || waitStatus === "paired") return;
    const timer = window.setInterval(() => {
      const expMs = Date.parse(session.expires_at);
      if (!Number.isNaN(expMs)) {
        setRemainingSec(Math.max(0, Math.floor((expMs - Date.now()) / 1000)));
      } else {
        setRemainingSec((prev) => Math.max(0, prev - 1));
      }
    }, 1000);
    return () => window.clearInterval(timer);
  }, [session, waitStatus]);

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

  // 普通等待超时且配对码仍在有效期内时，不置灰二维码、允许继续等待同一会话
  const isExpiredOrDone =
    waitStatus === "paired" || waitStatus === "expired" || remainingSec === 0;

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

      {waitStatus === "paired" && waitResult && (
        <div className="banner banner-ok">
          <div className="banner-body">
            <CheckCircle2 size={18} style={{ color: "var(--ok)", flexShrink: 0, marginTop: 1 }} />
            <div>
              <div className="banner-title" style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
                <span>
                  配对成功：{waitResult.device?.device_name || "新设备"}
                  {waitResult.device?.platform ? `（${waitResult.device.platform}）` : ""}
                </span>
                {waitResult.device?.e2ee_ready && (
                  <span className="pill pill-ok">
                    <ShieldCheck size={11} />
                    E2EE
                  </span>
                )}
              </div>
              <div className="banner-desc">
                {waitResult.message}，设备列表与数量已自动同步。
              </div>
            </div>
          </div>
          <button className="btn btn-sm" disabled={loading} onClick={() => void issueCode()}>
            配对下一台
          </button>
        </div>
      )}

      {waitStatus === "expired" && waitResult && (
        <div className="banner banner-warn">
          <div className="banner-body">
            <AlertTriangle size={18} style={{ color: "var(--warn)", flexShrink: 0, marginTop: 1 }} />
            <div>
              <div className="banner-title">当前配对码已过期</div>
              <div className="banner-desc">{waitResult.message}</div>
            </div>
          </div>
          <button className="btn btn-sm" disabled={loading} onClick={() => void issueCode()}>
            重新生成
          </button>
        </div>
      )}

      {waitStatus === "timeout" && waitResult && (
        <div className="banner banner-warn">
          <div className="banner-body">
            <Clock size={18} style={{ color: "var(--warn)", flexShrink: 0, marginTop: 1 }} />
            <div>
              <div className="banner-title">
                {remainingSec > 0 ? "等待回执超时，配对码仍有效" : "当前配对码已过期"}
              </div>
              <div className="banner-desc">{waitResult.message}</div>
            </div>
          </div>
          <div style={{ display: "flex", gap: 6, flexShrink: 0 }}>
            {remainingSec > 0 && session?.session_id && (
              <button className="btn btn-sm" disabled={loading} onClick={handleResumeWait}>
                继续等待扫码
              </button>
            )}
            <button className="btn btn-sm btn-ghost" disabled={loading} onClick={() => void issueCode()}>
              重新生成
            </button>
          </div>
        </div>
      )}

      {(waitStatus === "failed" || waitStatus === "gateway_offline") && waitResult && (
        <div className="banner banner-danger">
          <div className="banner-body">
            <AlertTriangle size={18} style={{ color: "var(--danger)", flexShrink: 0, marginTop: 1 }} />
            <div>
              <div className="banner-title">等待配对中断</div>
              <div className="banner-desc">{waitResult.message}</div>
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
            <button className="btn btn-primary" disabled={loading} onClick={() => void issueCode()}>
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
                style={{ opacity: isExpiredOrDone ? 0.25 : 1 }}
              />
            ) : null}
            <div
              style={{
                display: "flex",
                alignItems: "center",
                gap: 6,
                fontSize: 13,
                color:
                  waitStatus === "paired"
                    ? "var(--ok)"
                    : remainingSec === 0
                      ? "var(--danger)"
                      : "var(--text-secondary)",
                fontWeight: 500,
              }}
              className="tabular"
            >
              {waitStatus === "paired" ? (
                <>
                  <CheckCircle2 size={14} />
                  手机已确认配对
                </>
              ) : (
                <>
                  <Clock size={14} />
                  {remainingSec > 0
                    ? `有效期剩余 ${formatCountdown(remainingSec)}`
                    : "当前配对码已过期"}
                </>
              )}
            </div>
            {waitStatus === "waiting" && remainingSec > 0 && (
              <span className="pill pill-blue" style={{ textTransform: "none" }}>
                正在等待手机扫码确认...
              </span>
            )}
            <button
              className="btn btn-sm"
              style={{ width: "100%" }}
              disabled={loading}
              onClick={() => void issueCode()}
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
