import { useEffect, useMemo, useRef, useState } from "react";
import { Check, Copy, Pause, Play, Trash2 } from "lucide-react";
import { desktopApi } from "../lib/api";
import type { LogEntry } from "../lib/types";

interface Props {
  logs: LogEntry[];
  onClear: () => void;
}

export function LogsPage({ logs, onClear }: Props) {
  const [levelFilter, setLevelFilter] = useState<"all" | "warn" | "error">("all");
  const [query, setQuery] = useState("");
  const [autoScroll, setAutoScroll] = useState(true);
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
    if (!autoScroll || !viewportRef.current) return;
    viewportRef.current.scrollTop = viewportRef.current.scrollHeight;
  }, [filtered, autoScroll]);

  const handleCopySanitized = async () => {
    try {
      const text = await desktopApi.exportLogs();
      await navigator.clipboard.writeText(text);
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1800);
    } catch {
      // Ignore
    }
  };

  return (
    <div>
      <div className="logs-toolbar">
        <input
          className="input input-sm"
          style={{ width: 230 }}
          placeholder="搜索关键词..."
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

        <div style={{ marginLeft: "auto", display: "flex", gap: 6 }}>
          <button
            className="btn btn-sm"
            onClick={() => setAutoScroll((v) => !v)}
          >
            {autoScroll ? <Pause size={13} /> : <Play size={13} />}
            {autoScroll ? "暂停滚屏" : "继续滚屏"}
          </button>
          <button className="btn btn-sm" onClick={() => void handleCopySanitized()}>
            {copied ? <Check size={13} /> : <Copy size={13} />}
            {copied ? "已复制脱敏日志" : "复制脱敏日志"}
          </button>
          <button className="btn btn-sm btn-ghost" onClick={onClear}>
            <Trash2 size={13} />
            清空
          </button>
        </div>
      </div>

      <div className="log-viewport" ref={viewportRef}>
        {filtered.length === 0 ? (
          <div style={{ color: "var(--log-muted)", padding: "24px 8px" }}>
            暂无受管网关输出日志。点击右上角「启动网关」由本桌面端托管运行 `mgy` 后，实时日志会在此滚动显示。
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
    </div>
  );
}
