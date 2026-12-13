import { useEffect, useMemo, useRef, useState } from "react";
import { ArrowDown, Check, Copy, Loader2, Play, Search, Trash2 } from "lucide-react";
import { desktopApi } from "../lib/api";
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
            placeholder="筛选关键词…"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
          />
        </div>

        <div className="seg-ctrl" role="group" aria-label="日志级别筛选">
          <button
            type="button"
            className={`seg-opt ${levelFilter === "all" ? "active" : ""}`}
            onClick={() => setLevelFilter("all")}
          >
            全部
          </button>
          <button
            type="button"
            className={`seg-opt ${levelFilter === "warn" ? "active" : ""}`}
            onClick={() => setLevelFilter("warn")}
          >
            警告+
          </button>
          <button
            type="button"
            className={`seg-opt ${levelFilter === "error" ? "active" : ""}`}
            onClick={() => setLevelFilter("error")}
          >
            仅错误
          </button>
        </div>

        <div style={{ marginLeft: "auto", display: "flex", gap: 4 }}>
          <button
            className="btn btn-sm btn-ghost"
            title="复制脱敏日志"
            onClick={() => void handleCopySanitized()}
          >
            {copied ? (
              <Check size={13} className="pop-in" style={{ color: "var(--ok)" }} />
            ) : (
              <Copy size={13} />
            )}
            {copied ? "已复制" : "复制脱敏日志"}
          </button>
          <button className="btn btn-sm btn-ghost" onClick={onClear}>
            <Trash2 size={13} />
            清空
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
                  ? "当前没有匹配的受管网关日志。"
                  : "本地网关未运行，启动后实时日志将在此显示。"}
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
                  {startingGateway ? "正在启动…" : "启动网关"}
                </button>
              )}
            </div>
          ) : (
            filtered.map((entry) => (
              <div className="log-line" key={entry.seq}>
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
            回到最新
          </button>
        )}
      </div>
    </div>
  );
}
