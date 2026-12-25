import { nextTick, shallowReactive } from "vue";
import { createPollingLifecycle } from "./pollingLifecycle.ts";
import type { ApiClient, LogEntry, LogSource } from "./api";
export type { LogSource };
import { t } from "./i18n.ts";
import { copyText } from "fnos-console-ui/clipboard";

const LOG_PAGE_SIZE = 100;
const LOG_WINDOW_MAX = 2000;
const LOG_REFRESH_MS = 15000;

export interface SequencedLogEntry {
  entry: LogEntry;
  seq: number;
}
export type LogLineInput = LogEntry | SequencedLogEntry;

function logEntryValue(entry: LogLineInput): LogEntry {
  return typeof entry === "object" && entry !== null && "entry" in entry ? entry.entry : entry as LogEntry;
}

interface LogPanelOptions {
  api: Pick<ApiClient, "logs" | "clearLogs">;
  showToast(message: string): void;
  confirm(options: { title: string; message: string; type: "warn" | "primary" | "danger"; confirmText: string }): Promise<boolean>;
  errorMessage(error: unknown): string;
  visible(): boolean;
}

function logKey(entry: LogLineInput): string {
  const value = logEntryValue(entry);
  return typeof value === "string" ? `s:${value}` : `o:${JSON.stringify(value)}`;
}

// KMP O(n) 最长后缀-前缀重叠匹配，避免满窗口轮换时 O(n^2) 切片与序列化
function mergeLogWindow(existing: SequencedLogEntry[], incoming: LogEntry[], nextSeq: number) {
  if (!existing.length) {
    const lines = incoming.map(entry => ({ entry, seq: nextSeq++ })).slice(-LOG_WINDOW_MAX);
    return { lines, nextSeq, matched: 0 };
  }
  if (!incoming.length) return { lines: existing, nextSeq, matched: 0 };
  const maxOverlap = Math.min(existing.length, incoming.length);
  const pattern = new Array<string>(maxOverlap);
  for (let i = 0; i < maxOverlap; i += 1) pattern[i] = logKey(incoming[i]);

  const lps = new Int32Array(maxOverlap);
  for (let i = 1, len = 0; i < maxOverlap;) {
    if (pattern[i] === pattern[len]) {
      lps[i++] = ++len;
    } else if (len > 0) {
      len = lps[len - 1];
    } else {
      lps[i++] = 0;
    }
  }

  let matched = 0;
  const start = existing.length - maxOverlap;
  for (let i = start; i < existing.length; i += 1) {
    const key = logKey(existing[i]);
    while (matched > 0 && pattern[matched] !== key) matched = lps[matched - 1];
    if (pattern[matched] === key) matched += 1;
  }

  if (matched === 0) {
    const lines = incoming.map(entry => ({ entry, seq: nextSeq++ })).slice(-LOG_WINDOW_MAX);
    return { lines, nextSeq, matched };
  }
  if (matched === incoming.length) return { lines: existing, nextSeq, matched };
  const appended = incoming.slice(matched).map(entry => ({ entry, seq: nextSeq++ }));
  return { lines: [...existing, ...appended].slice(-LOG_WINDOW_MAX), nextSeq, matched };
}

export type LogLevelFilter = "all" | "warn" | "error";

export function logEntryText(entry: LogLineInput): string {
  const value = logEntryValue(entry);
  return typeof value === "string" ? value : value.message || JSON.stringify(value);
}

export function logSourceFileName(source: LogSource): string {
  return source === "supervisor" ? "supervisor.log" : "qwenpaw.log";
}

export function logLevel(text: string): "info" | "warn" | "error" | "success" {
  // Prefer an explicit level over words in the message. Accept common ISO and Python timestamps.
  const prefix = text.trimStart().replace(/^\[?\d{4}-\d{2}-\d{2}[T ]\d{2}:\d{2}:\d{2}(?:[.,]\d+)?(?:Z|[+-]\d{2}:?\d{2})?\]?\s*(?:[-|]\s*)?/, "");
  const marker = /^(?:\[\s*(TRACE|DEBUG|INFO|NOTICE|WARN(?:ING)?|ERROR|CRITICAL|FATAL)\s*\]|(TRACE|DEBUG|INFO|NOTICE|WARN(?:ING)?|ERROR|CRITICAL|FATAL)(?=\s|:|\||$))/i.exec(prefix);
  const level = (marker?.[1] ?? marker?.[2])?.toUpperCase();
  if (level) {
    if (level === "ERROR" || level === "CRITICAL" || level === "FATAL") return "error";
    if (level === "WARN" || level === "WARNING") return "warn";
    return "info";
  }
  // Unstructured tool output uses failure phrases. Numeric summaries such as "0 failed" stay informational.
  if (/\bfailed\s+to\b|\b(?:failure|exception)\b|\b[a-z][\w-]*\s+failed\b|失败|错误/i.test(text)) return "error";
  if (/\bwarning\b|警告/i.test(text)) return "warn";
  return /成功|\bsuccessfully\b/i.test(text) ? "success" : "info";
}

export function matchesLogFilter(entry: LogLineInput, level: LogLevelFilter, query: string, normalized = false): boolean {
  const text = logEntryText(entry);
  const severity = logLevel(text);
  if (level === "error" && severity !== "error") return false;
  if (level === "warn" && severity !== "error" && severity !== "warn") return false;
  const keyword = normalized ? query : query.trim().toLowerCase();
  if (keyword && !text.toLowerCase().includes(keyword)) return false;
  return true;
}

export function createLogPanel({ api, showToast, confirm, errorMessage, visible }: LogPanelOptions) {
  let nextLogSeq = 0;
  let liveLogFetchSeq = 0;
  let destroyed = false;
  let followLatest = true;
  let disconnectDom: (() => void) | null = null;
  const view = shallowReactive({
    source: "kernel" as LogSource,
    lines: [] as SequencedLogEntry[],
    exportBusy: false,
    hasError: false,
    get error(): string { return this.hasError ? t("logs.readError") : ""; },
    level: 'all' as LogLevelFilter,
    query: '',
    autoScroll: true,
    autoRefresh: true,
  });

  let inLogs: boolean | undefined;

  function render(lines: SequencedLogEntry[]): void {
    // mergeLogWindow preserves the array when the visible window is unchanged.
    if (view.lines === lines) return;
    const terminal = document.getElementById("logTerminal");
    if (terminal) followLatest = terminal.scrollHeight - terminal.clientHeight - terminal.scrollTop <= 24;
    view.lines = lines;
    if (terminal && view.autoScroll && followLatest) void nextTick(() => {
      if (!destroyed && followLatest) terminal.scrollTop = terminal.scrollHeight;
    });
  }

  async function refresh(manualFallback = false): Promise<void> {
    const canRead = () => !destroyed && !document.hidden && (visible() || manualFallback);
    if (!canRead()) return;
    const mySeq = ++liveLogFetchSeq;
    const source = view.source;
    const requestedTail = view.lines.length ? LOG_PAGE_SIZE : LOG_WINDOW_MAX;
    try {
      const result = await api.logs(requestedTail, source);
      if (!canRead() || mySeq !== liveLogFetchSeq || view.source !== source) return;
      const data = result.data;
      if (result.ok && data.success && Array.isArray(data.logs)) {
        let merged = mergeLogWindow(view.lines, data.logs, nextLogSeq);
        if (requestedTail === LOG_PAGE_SIZE && data.logs.length === LOG_PAGE_SIZE && merged.matched === 0) {
          const complete = await api.logs(LOG_WINDOW_MAX, source);
          if (!canRead() || mySeq !== liveLogFetchSeq || view.source !== source) return;
          if (!complete.ok || !complete.data.success || !Array.isArray(complete.data.logs)) {
            view.hasError = true;
            return;
          }
          merged = mergeLogWindow(view.lines, complete.data.logs, nextLogSeq);
        }
        view.hasError = false;
        nextLogSeq = merged.nextSeq;
        render(merged.lines);
      } else view.hasError = true;
    } catch {
      if (mySeq === liveLogFetchSeq && canRead()) view.hasError = true;
    }
  }

  async function clear(): Promise<void> {
    if (destroyed) return;
    const source = view.source;
    const ok = await confirm({
      title: t("logs.clearTitle"),
      message: t("logs.clearMsg", { file: logSourceFileName(source) }),
      type: "danger",
      confirmText: t("logs.clearConfirm"),
    });
    if (!ok || destroyed || view.source !== source) return;
    try {
      const result = await api.clearLogs(source);
      if (destroyed || view.source !== source) return;
      if (!result.ok || result.data.success !== true) throw new Error(result.data.message || t("logs.clearFailedStatus", { status: result.status }));
      ++liveLogFetchSeq;
      view.hasError = false;
      followLatest = true;
      render([]);
      showToast(t("logs.clearedToast"));
    } catch (error) {
      if (!destroyed && view.source === source) showToast(t("logs.clearFailed", { error: errorMessage(error) }));
    }
  }

  async function exportLogs(filteredEntries?: LogLineInput[]): Promise<void> {
    if (view.exportBusy) return;
    const source = view.source;
    view.exportBusy = true;
    try {
      let entries: LogLineInput[];
      if (filteredEntries !== undefined) {
        entries = filteredEntries;
      } else {
        const result = await api.logs(LOG_WINDOW_MAX, source);
        if (!result.ok || !result.data.success || !Array.isArray(result.data.logs)) {
          throw new Error(result.data.message || t("logs.readFailedStatus", { status: result.status }));
        }
        entries = result.data.logs;
      }
      if (!entries.length) {
        showToast(t(filteredEntries === undefined ? "logs.noLogsToExport" : "logs.nothingToExport"));
        return;
      }
      const content = entries.map(logEntryText).join("\n") + "\n";
      const url = URL.createObjectURL(new Blob([content], { type: "text/plain;charset=utf-8" }));
      const link = document.createElement("a");
      link.href = url;
      const base = source === "supervisor" ? "supervisor" : "qwenpaw";
      const prefix = filteredEntries !== undefined ? `${base}-filtered` : base;
      link.download = `${prefix}-${new Date().toISOString().replace(/[:.]/g, "-")}.log`;
      link.hidden = true;
      document.body.appendChild(link);
      link.click();
      link.remove();
      window.setTimeout(() => URL.revokeObjectURL(url), 1000);
      showToast(t("logs.exportedToast", { count: entries.length }));
    } catch (error) {
      showToast(t("logs.exportFailed", { error: errorMessage(error) }));
    } finally {
      view.exportBusy = false;
    }
  }

  const polling = createPollingLifecycle({ refresh, intervalMs: LOG_REFRESH_MS });

  function watching(): boolean {
    return !destroyed && view.autoRefresh && visible() && !document.hidden;
  }

  function viewChanged(): void {
    if (destroyed) return;
    const next = visible();
    if (next === inLogs) return;
    inLogs = next;
    ++liveLogFetchSeq;
    if (!next) { polling.stop(); return; }
    if (view.autoRefresh) polling.start();
    void polling.refresh();
  }

  function setAutoRefresh(enable: boolean): void {
    view.autoRefresh = enable;
    if (enable && visible()) polling.start();
    else polling.stop();
  }

  function setSource(source: LogSource): void {
    if (destroyed || (source !== "kernel" && source !== "supervisor") || view.source === source) return;
    view.source = source;
    ++liveLogFetchSeq;
    view.hasError = false;
    render([]);
    followLatest = true;
    void refresh();
  }

  async function copyLogs(entries?: LogLineInput[]): Promise<void> {
    const source = entries ?? (
      view.level === "all" && !view.query.trim()
        ? view.lines
        : view.lines.filter(entry => matchesLogFilter(entry, view.level, view.query))
    );
    if (!source.length) {
      showToast(t("logs.nothingToCopy"));
      return;
    }
    const text = source.map(logEntryText).join("\n");
    const copyResult = await copyText(text);
    if (copyResult.status === "copied") {
      showToast(t("logs.copiedToast", { count: source.length }));
      return;
    }
    try {
      // failed：保留原 error 走既有 copyFailed，不尝试选区回退。
      if (copyResult.status === "failed") throw copyResult.error;
      const area = document.createElement("textarea");
        area.value = text;
        area.setAttribute("readonly", "");
        area.style.position = "fixed";
        area.style.opacity = "0";
        document.body.appendChild(area);
        area.select();
        const copied = document.execCommand("copy");
        area.remove();
        if (!copied) throw new Error(t("logs.clipboardUnsupported"));
      showToast(t("logs.copiedToast", { count: source.length }));
    } catch (error) {
      showToast(t("logs.copyFailed", { error: errorMessage(error) }));
    }
  }

  function setAutoScroll(enabled: boolean): void {
    view.autoScroll = enabled;
    const terminal = document.getElementById("logTerminal");
    if (enabled && terminal) {
      followLatest = true;
      terminal.scrollTop = terminal.scrollHeight;
    }
  }

  function connect(): void {
    if (destroyed) return;
    disconnectDom?.();
    const terminal = document.getElementById("logTerminal");
    const onScroll = () => {
      if (!terminal) return;
      followLatest = terminal.scrollHeight - terminal.clientHeight - terminal.scrollTop <= 24;
    };
    terminal?.addEventListener("scroll", onScroll, { passive: true });
    let observer: ResizeObserver | null = null;
    if (terminal && typeof ResizeObserver === "function") {
      observer = new ResizeObserver(() => {
        if (followLatest && view.autoScroll && terminal.clientHeight > 0) {
          terminal.scrollTop = terminal.scrollHeight;
        }
      });
      observer.observe(terminal);
    }
    disconnectDom = () => {
      terminal?.removeEventListener("scroll", onScroll);
      observer?.disconnect();
    };
  }
  return {
    view, connect, refresh, watching,
    notifyChange: () => { if (watching()) void polling.refresh(); },
    viewChanged,
    clear,
    destroy: () => {
      destroyed = true;
      ++liveLogFetchSeq;
      disconnectDom?.();
      disconnectDom = null;
      polling.destroy();
    },
    setAutoRefresh,
    setAutoScroll,
    setSource,
    exportLogs,
    copyLogs,
  };
}
