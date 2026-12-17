import { NativeMessage } from "../lib/NativeMessage";
import { useCallback, useEffect, useRef, useState } from "react";
import QRCode from "qrcode";
import {
  AlertTriangle,
  Check,
  CheckCircle2,
  Clock,
  Copy,
  Loader2,
  Play,
  QrCode,
  RefreshCw,
  ShieldCheck,
} from "lucide-react";
import { desktopApi } from "../lib/api";
import { useI18n } from "../lib/i18n";
import type {
  GatewayOverview,
  PairingSessionInfo,
  PairWaitResult,
  PairWaitStatus,
} from "../lib/types";

interface Props {
  overview: GatewayOverview | null;
  busy: boolean;
  canStartGateway: boolean;
  startingGateway: boolean;
  getWindowSessionId: () => Promise<number>;
  onStartGateway: () => void;
  onPaired: () => void;
}

// 跨页签挂载单调递增的配对尝试编号，确保旧页签卸载时延迟执行的取消请求绝不误杀新建立的配对等待
let globalPairAttemptSeq = 0;

export function PairPage({
  overview,
  busy,
  canStartGateway,
  startingGateway,
  getWindowSessionId,
  onStartGateway,
  onPaired,
}: Props) {
  const { t } = useI18n();
  const [session, setSession] = useState<PairingSessionInfo | null>(null);
  const [qrDataUrl, setQrDataUrl] = useState<string>("");
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<"interrupted" | { detail: string } | null>(null);
  const [remainingSec, setRemainingSec] = useState<number>(0);
  const [copiedKey, setCopiedKey] = useState<string | null>(null);
  const [waitStatus, setWaitStatus] = useState<"idle" | "waiting" | PairWaitStatus>("idle");
  const [waitResult, setWaitResult] = useState<PairWaitResult | null>(null);

  const waitSeqRef = useRef(0);
  const activeAttemptIdRef = useRef(0);
  const mountedRef = useRef(true);
  const prevInstanceKeyRef = useRef<string | null>(null);
  const onPairedRef = useRef(onPaired);
  onPairedRef.current = onPaired;

  const cancelScopedAttempt = useCallback(
    async (attemptId: number) => {
      if (attemptId <= 0) return;
      const ws = await getWindowSessionId().catch(() => 0);
      if (ws <= 0) return;
      await desktopApi.cancelPairWait(ws, attemptId).catch(() => {});
    },
    [getWindowSessionId],
  );

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      waitSeqRef.current += 1;
      const attemptId = activeAttemptIdRef.current;
      activeAttemptIdRef.current = 0;
      void cancelScopedAttempt(attemptId);
    };
  }, [cancelScopedAttempt]);

  const instanceKey = `${overview?.gateway_online ? "1" : "0"}|${overview?.managed_pid ?? ""}|${overview?.gateway_id ?? ""}`;

  useEffect(() => {
    const prev = prevInstanceKeyRef.current;
    prevInstanceKeyRef.current = instanceKey;
    if (!overview?.gateway_online || (prev !== null && prev !== instanceKey)) {
      waitSeqRef.current += 1;
      const attemptId = activeAttemptIdRef.current;
      activeAttemptIdRef.current = 0;
      void cancelScopedAttempt(attemptId);
      setLoading(false);
      setSession(null);
      setQrDataUrl("");
      setRemainingSec(0);
      setWaitStatus("idle");
      setWaitResult(null);
    }
  }, [overview?.gateway_online, instanceKey, cancelScopedAttempt]);

  const startWaiting = useCallback(
    (sessionId: string, timeoutSec: number, mySeq: number, explicitAttemptId?: number) => {
      const clamped = Math.max(15, Math.min(300, timeoutSec));
      const attemptId = explicitAttemptId ?? ++globalPairAttemptSeq;
      activeAttemptIdRef.current = attemptId;
      setWaitStatus("waiting");
      setWaitResult(null);
      void getWindowSessionId()
        .then((windowSession) => {
          if (!mountedRef.current || waitSeqRef.current !== mySeq) {
            return null;
          }
          return desktopApi.waitPairingSession(
            sessionId,
            clamped,
            windowSession,
            attemptId,
          );
        })
        .then((res) => {
          if (!res || !mountedRef.current || waitSeqRef.current !== mySeq) {
            return;
          }
          if (res.status === "cancelled") {
            setSession(null);
            setQrDataUrl("");
            setRemainingSec(0);
            setWaitStatus("idle");
            setWaitResult(null);
            setError("interrupted");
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
    },
    [getWindowSessionId],
  );

  const issueCode = async () => {
    waitSeqRef.current += 1;
    const mySeq = waitSeqRef.current;
    const prevAttempt = activeAttemptIdRef.current;
    const attemptId = ++globalPairAttemptSeq;
    activeAttemptIdRef.current = attemptId;

    setLoading(true);
    setError(null);
    setSession(null);
    setQrDataUrl("");
    setRemainingSec(0);
    setWaitStatus("idle");
    setWaitResult(null);

    try {
      await cancelScopedAttempt(prevAttempt);
      if (!mountedRef.current || waitSeqRef.current !== mySeq) return;

      const ws = await getWindowSessionId();
      if (!mountedRef.current || waitSeqRef.current !== mySeq) return;

      const s = await desktopApi.createPairingSession(ws, attemptId);
      if (!mountedRef.current || waitSeqRef.current !== mySeq) return;

      const dataUrl = await QRCode.toDataURL(s.uri, {
        width: 448,
        margin: 2,
        errorCorrectionLevel: "M",
        color: { dark: "#111115", light: "#ffffff" },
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
        startWaiting(s.session_id, initialSec, mySeq, attemptId);
      }
    } catch (e) {
      if (mountedRef.current && waitSeqRef.current === mySeq) {
        setError({ detail: String(e) });
      }
    } finally {
      if (mountedRef.current && waitSeqRef.current === mySeq) {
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
    const isControlUnavailable = Boolean(overview?.control_endpoint_unavailable);
    return (
      <div className="list-card">
        <div className="empty-state">
          <div className="empty-icon">
            <QrCode size={22} />
          </div>
          <div className="empty-title">
            {isControlUnavailable
              ? t("pair.offline.controlUnavailableTitle")
              : t("pair.offline.stoppedTitle")}
          </div>
          <div className="empty-desc">
            {isControlUnavailable
              ? t("pair.offline.controlUnavailableDesc")
              : t("pair.offline.stoppedDesc")}
          </div>
          {!isControlUnavailable && (
            <button
              className="btn btn-primary"
              disabled={busy || !canStartGateway}
              onClick={onStartGateway}
            >
              {startingGateway ? (
                <Loader2 size={13} className="spin" />
              ) : (
                <Play size={11} className="btn-start-icon" />
              )}
              {startingGateway ? t("gateway.action.starting") : t("gateway.action.start")}
            </button>
          )}
        </div>
      </div>
    );
  }

  const isExpiredOrDone =
    waitStatus === "paired" || waitStatus === "expired" || remainingSec === 0;
  const primaryActionLabel = loading
    ? t("pair.action.generating")
    : waitStatus === "paired"
      ? t("pair.action.pairNext")
      : isExpiredOrDone
        ? t("pair.action.regenerate")
        : t("pair.action.refresh");
  const promoteAction = waitStatus === "paired" || isExpiredOrDone;

  return (
    <div>
      {error && (
        <div className="banner banner-danger">
          <div className="banner-body">
            <div>
              <div className="banner-title">{t("pair.error.title")}</div>
              <div className="banner-desc">
                {error === "interrupted" ? t("pair.waitInterrupted") : (
                  <NativeMessage hint="native.pair" detail={error.detail} />
                )}
              </div>
            </div>
          </div>
        </div>
      )}

      {waitStatus === "paired" && waitResult && (
        <div className="banner banner-ok">
          <div className="banner-body">
            <CheckCircle2 size={16} style={{ color: "var(--ok)", flexShrink: 0, marginTop: 1 }} />
            <div>
              <div
                className="banner-title"
                style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}
              >
                <span>
                  {waitResult.device?.platform
                    ? t("pair.paired.titleWithPlatform", {
                        name: waitResult.device?.device_name || t("pair.paired.defaultDevice"),
                        platform: waitResult.device.platform,
                      })
                    : t("pair.paired.title", {
                        name: waitResult.device?.device_name || t("pair.paired.defaultDevice"),
                      })}
                </span>
                {waitResult.device?.e2ee_ready && (
                  <span className="chip chip-ok">
                    <ShieldCheck size={11} />
                    E2EE
                  </span>
                )}
              </div>
              <div className="banner-desc">
                {t("pair.paired.desc")}
              </div>
            </div>
          </div>
        </div>
      )}

      {waitStatus === "expired" && waitResult && (
        <div className="banner banner-warn">
          <div className="banner-body">
            <AlertTriangle size={16} style={{ color: "var(--warn)", flexShrink: 0, marginTop: 1 }} />
            <div>
              <div className="banner-title">{t("pair.expired.title")}</div>
              <div className="banner-desc">{t("native.pairExpired")}</div>
            </div>
          </div>
        </div>
      )}

      {waitStatus === "timeout" && waitResult && (
        <div className="banner banner-warn">
          <div className="banner-body">
            <Clock size={16} style={{ color: "var(--warn)", flexShrink: 0, marginTop: 1 }} />
            <div>
              <div className="banner-title">
                {remainingSec > 0
                  ? t("pair.timeout.stillValidTitle")
                  : t("pair.expired.title")}
              </div>
              <div className="banner-desc">{t(remainingSec > 0 ? "native.pairTimeout" : "native.pairExpired")}</div>
            </div>
          </div>
          {remainingSec > 0 && session?.session_id && (
            <button className="btn btn-sm" disabled={loading} onClick={handleResumeWait}>
              {t("pair.timeout.resumeBtn")}
            </button>
          )}
        </div>
      )}

      {(waitStatus === "failed" || waitStatus === "gateway_offline") && waitResult && (
        <div className="banner banner-danger">
          <div className="banner-body">
            <AlertTriangle size={16} style={{ color: "var(--danger)", flexShrink: 0, marginTop: 1 }} />
            <div>
              <div className="banner-title">{t("pair.failed.title")}</div>
              <div className="banner-desc">{waitStatus === "gateway_offline"
                ? t("pair.offline.stoppedTitle")
                : <NativeMessage hint="native.pair" detail={waitResult.message} />}</div>
            </div>
          </div>
        </div>
      )}

      {!session ? (
        <div className="list-card">
          <div className="empty-state">
            <div className="empty-icon">
              <QrCode size={22} />
            </div>
            <div className="empty-title">{t("pair.ready.title")}</div>
            <div className="empty-desc">{t("pair.ready.desc")}</div>
            <button className="btn btn-primary" disabled={loading} onClick={() => void issueCode()}>
              {loading ? <Loader2 size={13} className="spin" /> : <QrCode size={13} />}
              {loading ? t("pair.action.generating") : t("pair.ready.generateBtn")}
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
                alt={t("pair.qrAlt")}
                style={{ opacity: isExpiredOrDone ? 0.24 : 1 }}
              />
            ) : null}
            <div
              style={{
                display: "flex",
                alignItems: "center",
                gap: 6,
                fontSize: 12,
                color:
                  waitStatus === "paired"
                    ? "var(--ok-text)"
                    : remainingSec === 0
                      ? "var(--danger-text)"
                      : "var(--text-secondary)",
                fontWeight: 500,
              }}
              className="tabular"
            >
              {waitStatus === "paired" ? (
                <>
                  <CheckCircle2 size={13} />
                  {t("pair.status.confirmed")}
                </>
              ) : waitStatus === "waiting" && remainingSec > 0 ? (
                <>
                  <span className="dot dot-ok dot-live" />
                  {t("pair.status.waiting", { time: formatCountdown(remainingSec) })}
                </>
              ) : (
                <>
                  <Clock size={13} />
                  {remainingSec > 0
                    ? t("pair.status.remaining", { time: formatCountdown(remainingSec) })
                    : t("pair.expired.title")}
                </>
              )}
            </div>
            <button
              className={`btn btn-sm ${promoteAction ? "btn-primary" : ""}`}
              style={{ width: "100%" }}
              disabled={loading}
              onClick={() => void issueCode()}
            >
              {loading ? <Loader2 size={13} className="spin" /> : <RefreshCw size={13} />}
              {primaryActionLabel}
            </button>
          </div>

          <div style={{ minWidth: 0 }}>
            <div className="section">
              <div className="section-header">
                <h2 className="section-title">{t("pair.code.title")}</h2>
                <span className="section-hint">{t("pair.code.hint")}</span>
              </div>
              <div className="pair-code-box mono">
                <span>{session.code}</span>
                <button
                  className="btn btn-sm btn-ghost"
                  onClick={() => copyVal("code", session.code)}
                >
                  {copiedKey === "code" ? (
                    <Check size={13} className="pop-in" style={{ color: "var(--ok)" }} />
                  ) : (
                    <Copy size={13} />
                  )}
                  {copiedKey === "code" ? t("common.copied") : t("common.copy")}
                </button>
              </div>
              <div className="pair-actions">
                <button
                  className="btn btn-sm btn-ghost"
                  onClick={() => copyVal("uri", session.uri)}
                >
                  {copiedKey === "uri" ? (
                    <Check size={13} className="pop-in" style={{ color: "var(--ok)" }} />
                  ) : (
                    <Copy size={13} />
                  )}
                  {copiedKey === "uri" ? t("pair.uri.copied") : t("pair.uri.copy")}
                </button>
              </div>
            </div>

            <div className="section">
              <div className="section-header">
                <h2 className="section-title">{t("pair.guide.title")}</h2>
              </div>
              <div className="list-card">
                <div className="kv-row" style={{ color: "var(--text-secondary)", fontSize: 12.5 }}>
                  {t("pair.guide.step1")}
                </div>
                <div className="kv-row" style={{ color: "var(--text-secondary)", fontSize: 12.5 }}>
                  {t("pair.guide.step2")}
                </div>
              </div>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}
