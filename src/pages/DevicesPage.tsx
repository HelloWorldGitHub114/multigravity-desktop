import { NativeMessage } from "../lib/NativeMessage";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { AlertTriangle, RefreshCw, ShieldCheck, Smartphone, Trash2 } from "lucide-react";
import { desktopApi } from "../lib/api";
import { useI18n } from "../lib/i18n";
import type { GatewayOverview, PairedDeviceView, RevokeDeviceFailure } from "../lib/types";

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
  const { locale, t } = useI18n();
  const [devices, setDevices] = useState<PairedDeviceView[]>([]);
  const [listSource, setListSource] = useState<"online" | "offline" | null>(null);
  const [listWarnings, setListWarnings] = useState<string[]>([]);
  const [listStale, setListStale] = useState(false);
  const [loading, setLoading] = useState(false);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [actionError, setActionError] = useState<
    | { kind: "changed" }
    | { kind: "partial"; revoked: number; failures: RevokeDeviceFailure[] }
    | { kind: "native"; detail: string }
    | null
  >(null);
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
      setActionError({ kind: "native", detail: String(e) });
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
        setActionError({ kind: "changed" });
        return;
      }
      const res = await desktopApi.revokeDevices(expectedIds);
      setConfirmClearAll(false);
      confirmedClearIdsRef.current = null;
      setConfirmId(null);
      await load();
      onDevicesChanged();
      if (res.failed.length > 0) {
        setActionError({ kind: "partial", revoked: res.revoked_count, failures: res.failed });
      }
    } catch (e) {
      setActionError({ kind: "native", detail: String(e) });
    } finally {
      setClearingAll(false);
    }
  };

  const formatTime = (iso: string) => {
    if (!iso) return "—";
    const ms = Date.parse(iso);
    if (Number.isNaN(ms)) return iso;
    return new Date(ms).toLocaleString(locale, {
      hour12: false,
    });
  };

  if (!supportsDevicesV1) {
    return (
      <div className="list-card">
        <div className="empty-state">
          <div className="empty-icon">
            <Smartphone size={22} />
          </div>
          <div className="empty-title">
            {overview?.mgy_found
              ? t("devices.unsupported.titleOld")
              : t("devices.unsupported.titleMissing")}
          </div>
          <div className="empty-desc">{t("devices.unsupported.desc")}</div>
          <button className="btn btn-primary btn-sm" onClick={onGoToUpdate}>
            {t("common.goToUpdate")}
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
              <div className="banner-title">{t("devices.error.actionTitle")}</div>
              <div className="banner-desc">
                {actionError.kind === "native" && (
                  <NativeMessage hint="native.devices" detail={actionError.detail} />
                )}
                {actionError.kind === "changed" && t("devices.clearAllChanged")}
                {actionError.kind === "partial" && t("devices.revokePartialSummary", {
                  revoked: actionError.revoked,
                  failed: actionError.failures.length,
                  summary: actionError.failures
                    .map((item) => t("devices.revokePartialItem", { id: item.device_id, error: item.error }))
                    .join(t("devices.revokePartialSep")),
                })}
              </div>
            </div>
          </div>
          <button
            className="btn btn-sm btn-ghost"
            onClick={() => setActionError(null)}
          >
            {t("common.close")}
          </button>
        </div>
      )}

      {loadError && (
        <div className="banner banner-danger">
          <div className="banner-body">
            <div>
              <div className="banner-title">{t("devices.error.loadTitle")}</div>
              <div className="banner-desc"><NativeMessage hint="native.devices" detail={loadError} /></div>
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
              <div className="banner-title">{t("devices.readOnly.title")}</div>
              <div className="banner-desc">{t("devices.readOnly.desc")}</div>
            </div>
          </div>
        </div>
      )}

      <div className="section-header">
        <div style={{ display: "flex", alignItems: "center", gap: 10, flexWrap: "wrap" }}>
          <h2 className="section-title tabular">
            {t("devices.section.title", { count: devices.length })}
          </h2>
          {listSource === "offline" && (
            <span className="section-hint">
              {isReadOnlyOffline
                ? t("devices.section.offlineReadOnly")
                : t("devices.section.offlineHint")}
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
                  {clearingAll
                    ? t("devices.action.clearingAll")
                    : t("devices.action.confirmClearAll")}
                </button>
                <button
                  className="btn btn-sm btn-ghost"
                  disabled={clearingAll}
                  onClick={() => {
                    setConfirmClearAll(false);
                    confirmedClearIdsRef.current = null;
                  }}
                >
                  {t("common.cancel")}
                </button>
              </>
            ) : (
              <button
                className="btn btn-sm btn-ghost"
                style={{ color: "var(--danger-text)" }}
                disabled={revokeLocked}
                title={
                  isReadOnlyOffline ? t("devices.action.revokeDisabledTitle") : undefined
                }
                onClick={() => {
                  confirmedClearIdsRef.current = devices.map((d) => d.id);
                  setConfirmClearAll(true);
                }}
              >
                <Trash2 size={13} />
                {t("devices.action.clearAll")}
              </button>
            ))}
          <button
            className="btn btn-sm btn-ghost btn-icon"
            title={t("devices.action.refresh")}
            aria-label={t("devices.action.refresh")}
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
            <div className="empty-title">{t("devices.empty.title")}</div>
            <div className="empty-desc">{t("devices.empty.desc")}</div>
            <button className="btn btn-primary btn-sm" onClick={onGoToPair}>
              {t("devices.empty.goToPair")}
            </button>
          </div>
        ) : (
          <>
            <div className="dev-row dev-head">
              <span>{t("devices.col.name")}</span>
              <span>{t("devices.col.platform")}</span>
              <span>{t("devices.col.encryption")}</span>
              <span>{t("devices.col.lastSeen")}</span>
              <span style={{ textAlign: "end" }}>{t("devices.col.actions")}</span>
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
                    <span style={{ color: "var(--text-muted)", fontSize: 12 }}>
                      {t("devices.unencrypted")}
                    </span>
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
                <div className="device-actions">
                  {confirmId === dev.id ? (
                    <div className="device-confirm">
                      <button
                        className="btn btn-sm btn-danger-solid"
                        disabled={revokeLocked}
                        onClick={() => void handleRevoke(dev.id)}
                      >
                        {t("devices.action.confirmRevoke")}
                      </button>
                      <button
                        className="btn btn-sm btn-ghost"
                        disabled={revokingId === dev.id}
                        onClick={() => setConfirmId(null)}
                      >
                        {t("common.cancel")}
                      </button>
                    </div>
                  ) : (
                    <button
                      className="btn btn-sm btn-ghost"
                      style={{ color: "var(--danger-text)" }}
                      disabled={revokeLocked}
                      title={
                        isReadOnlyOffline
                          ? t("devices.action.revokeDisabledTitle")
                          : undefined
                      }
                      onClick={() => setConfirmId(dev.id)}
                    >
                      <Trash2 size={13} />
                      {t("devices.action.revoke")}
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
