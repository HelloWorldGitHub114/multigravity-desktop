import { useEffect, useMemo, useRef, useState } from "react";
import { ArrowDown, Check, Copy, Trash2 } from "lucide-react";
import { desktopApi } from "../lib/api";
import type { LogEntry } from "../lib/types";

interface Props {
  logs: LogEntry[];
  gatewayOnline: boolean;
  onClear: () => void;
}

export function LogsPage({ logs, gatewayOnline, onClear }: Props) {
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

  // 向上滚动自动暂停跟滚，回到底部自动恢复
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
        <input
          className="input input-sm"
          style={{ width: 220 }}
          placeholder="搜索关键词…"
          value={query}
          onChange={(e) => setQuery(e.target.value)}
        />
        <select
          className="input input-sm"
          value={levelFilter}
          onChange={(e) => setLevelFilter(e.target.value as "all" | "warn" | "error")}
        >
          <option value="all">全部级别</option>
          <option value="warn">仅警告及以上</option>
          <option value="error">仅错误</option>
        </select>

        <div style={{ marginLeft: "auto", display: "flex", gap: 4 }}>
          <button
            className="btn btn-sm btn-ghost btn-icon"
            title={copied ? "已复制脱敏日志" : "复制脱敏日志"}
            aria-label="复制脱敏日志"
            onClick={() => void handleCopySanitized()}
          >
            {copied ? <Check size={13} style={{ color: "var(--ok)" }} /> : <Copy size={13} />}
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
            <div style={{ color: "var(--log-muted)", padding: "24px 8px" }}>
              {gatewayOnline
                ? "当前没有匹配的受管网关日志。"
                : "网关未运行，在右上角启动后实时日志会在此显示。"}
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
