import { useEffect, useMemo, useRef, useState } from "react";
import { ArrowDown, Check, Copy, Loader2, Play, Search, Trash2 } from "lucide-react";
import { desktopApi } from "../lib/api";
import { useI18n } from "../lib/i18n";
import type { LogEntry } from "../lib/types";

interface Props {
  logs: LogEntry[];
  gatewayOnline: boolean;
  busy: boolean;
  canStartGateway: boolean;
  startingGateway: boolean;
  onStartGateway: () => void;
  onClear: () => void;
}

export function LogsPage({
  logs,
  gatewayOnline,
  busy,
  canStartGateway,
  startingGateway,
  onStartGateway,
  onClear,
}: Props) {
  const { t } = useI18n();
  const [levelFilter, setLevelFilter] = useState<"all" | "warn" | "error">("all");
  const [query, setQuery] = useState("");
  const [stickToBottom, setStickToBottom] = useState(true);
  const [copied, setCopied] = useState(false);
  const viewportRef = useRef<HTMLDivElement | null>(null);

  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    return logs.filter((entry) => {
      if (levelFilter === "error" && entry.level !== "error") return false;
      if (levelFilter === "warn" && entry.level !== "warn" && entry.level !== "error") {
        return false;
      }
      if (q && !entry.message.toLowerCase().includes(q)) return false;
      return true;
    });
  }, [logs, levelFilter, query]);

  useEffect(() => {
    if (!stickToBottom || !viewportRef.current) return;
    viewportRef.current.scrollTop = viewportRef.current.scrollHeight;
  }, [filtered, stickToBottom]);

  const handleScroll = () => {
    const el = viewportRef.current;
    if (!el) return;
    const distance = el.scrollHeight - el.scrollTop - el.clientHeight;
    setStickToBottom(distance <= 24);
  };

  const jumpToLatest = () => {
    if (viewportRef.current) {
      viewportRef.current.scrollTop = viewportRef.current.scrollHeight;
    }
    setStickToBottom(true);
  };

  const handleCopySanitized = async () => {
    try {
      const text = await desktopApi.exportLogs();
      await navigator.clipboard.writeText(text);
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1600);
    } catch {
      // Ignore
    }
  };

  return (
    <div className="logs-page">
      <div className="logs-toolbar">
        <div className="search-wrap">
          <Search size={13} />
          <input
            className="input input-search"
            placeholder={t("logs.searchPlaceholder")}
            value={query}
            onChange={(e) => setQuery(e.target.value)}
          />
        </div>

        <div className="seg-ctrl" role="group" aria-label={t("logs.levelFilterAria")}>
          <button
            type="button"
            className={`seg-opt ${levelFilter === "all" ? "active" : ""}`}
            onClick={() => setLevelFilter("all")}
          >
            {t("logs.filter.all")}
          </button>
          <button
            type="button"
            className={`seg-opt ${levelFilter === "warn" ? "active" : ""}`}
            onClick={() => setLevelFilter("warn")}
          >
            {t("logs.filter.warn")}
          </button>
          <button
            type="button"
            className={`seg-opt ${levelFilter === "error" ? "active" : ""}`}
            onClick={() => setLevelFilter("error")}
          >
            {t("logs.filter.error")}
          </button>
        </div>

        <div style={{ marginInlineStart: "auto", display: "flex", gap: 4 }}>
          <button
            className="btn btn-sm btn-ghost"
            title={t("logs.action.copySanitized")}
            onClick={() => void handleCopySanitized()}
          >
            {copied ? (
              <Check size={13} className="pop-in" style={{ color: "var(--ok)" }} />
            ) : (
              <Copy size={13} />
            )}
            {copied ? t("common.copied") : t("logs.action.copySanitized")}
          </button>
          <button className="btn btn-sm btn-ghost" onClick={onClear}>
            <Trash2 size={13} />
            {t("logs.action.clear")}
          </button>
        </div>
      </div>

      <div className="log-viewport-wrap">
        <div className="log-viewport" ref={viewportRef} onScroll={handleScroll}>
          {filtered.length === 0 ? (
            <div
              style={{
                color: "var(--log-muted)",
                padding: "24px 8px",
                display: "flex",
                flexDirection: "column",
                alignItems: "flex-start",
                gap: 10,
              }}
            >
              <span>
                {gatewayOnline
                  ? t("logs.empty.online")
                  : t("logs.empty.offline")}
              </span>
              {!gatewayOnline && canStartGateway && (
                <button
                  className="btn btn-sm btn-primary"
                  disabled={busy}
                  onClick={onStartGateway}
                >
                  {startingGateway ? (
                    <Loader2 size={12} className="spin" />
                  ) : (
                    <Play size={10} className="btn-start-icon" />
                  )}
                  {startingGateway
                    ? t("gateway.action.starting")
                    : t("gateway.action.start")}
                </button>
              )}
            </div>
          ) : (
            filtered.map((entry) => (
              <div className="log-line" dir="ltr" key={entry.seq}>
                <span className="log-ts">{entry.timestamp}</span>
                <span className={`log-lvl-${entry.level}`}>
                  {entry.level.toUpperCase()}
                </span>
                <span>{entry.message}</span>
              </div>
            ))
          )}
        </div>

        {!stickToBottom && filtered.length > 0 && (
          <button
            className="btn btn-sm btn-primary logs-jump-btn"
            onClick={jumpToLatest}
          >
            <ArrowDown size={12} />
            {t("logs.action.jumpLatest")}
          </button>
        )}
      </div>
    </div>
  );
}
