import { useSyncExternalStore } from "react";
import { languageNames, type DownloadProgressPayload, type LanguageMode, type Locale } from "./types";

type Dictionary = typeof import("./locales/en.json");
export type MessageKey = keyof Dictionary;
const STORAGE_KEY = "mgy-desktop-lang";

// 每份词典都是本地构建资源，启动时只解析当前语言。
const loaders: Record<Locale, () => Promise<{ default: Dictionary }>> = {
  "zh-CN": () => import("./locales/zh-CN.json"),
  "zh-Hant": () => import("./locales/zh-Hant.json"),
  "en": () => import("./locales/en.json"),
  "ja": () => import("./locales/ja.json"),
  "tr": () => import("./locales/tr.json"),
  "vi": () => import("./locales/vi.json"),
  "ko": () => import("./locales/ko.json"),
  "pt-BR": () => import("./locales/pt-BR.json"),
  "ru": () => import("./locales/ru.json"),
  "es": () => import("./locales/es.json"),
  "de": () => import("./locales/de.json"),
  "fr": () => import("./locales/fr.json"),
  "id": () => import("./locales/id.json"),
  "th": () => import("./locales/th.json"),
  "it": () => import("./locales/it.json"),
  "pl": () => import("./locales/pl.json"),
  "ar": () => import("./locales/ar.json"),
  "uk": () => import("./locales/uk.json"),
  "he": () => import("./locales/he.json"),
  "ms": () => import("./locales/ms.json"),
};

export function isLanguageMode(value: unknown): value is LanguageMode {
  return value === "system" || (typeof value === "string" && Object.hasOwn(languageNames, value));
}

export function resolveLocale(mode: LanguageMode): Locale {
  if (mode !== "system") return mode;
  const [base, ...parts] = (navigator.language || "en").toLowerCase().split(/[.@]/)[0].split(/[-_]/);
  if (base === "zh") {
    const traditional = parts.some((p) => ["hant", "cht", "traditional"].includes(p));
    const simplified = parts.some((p) => ["hans", "chs", "simplified"].includes(p));
    const region = parts.some((p) => ["tw", "hk", "mo"].includes(p));
    return traditional || (!simplified && region) ? "zh-Hant" : "zh-CN";
  }
  if (base === "pt" || base === "ptbr") return "pt-BR";
  if (base === "iw") return "he";
  if (base === "in") return "id";
  return isLanguageMode(base) && base !== "system" ? base : "en";
}

function readInitialLanguageMode(): LanguageMode {
  try {
    const saved = localStorage.getItem(STORAGE_KEY);
    if (isLanguageMode(saved)) return saved;
  } catch {
    // 禁用本地存储时，窗口加载后仍可从桌面偏好恢复。
  }
  return "system";
}

let currentSnapshot: { locale: Locale; languageMode: LanguageMode };
let dictionary: Dictionary;
let generation = 0;
const listeners = new Set<() => void>();

export function getLanguageMode(): LanguageMode {
  return currentSnapshot.languageMode;
}

export function getLocale(): Locale {
  return currentSnapshot.locale;
}

export async function setLanguageModeState(mode: LanguageMode): Promise<Locale | null> {
  const request = ++generation;
  const locale = resolveLocale(mode);
  if (currentSnapshot?.locale === locale && currentSnapshot.languageMode === mode) return locale;
  let next: Dictionary;
  try {
    next = (await loaders[locale]()).default;
  } catch (error) {
    if (request !== generation) return null;
    throw error;
  }
  // 连续切换时只提交最后一次选择，避免旧词典覆盖新界面。
  if (request !== generation) return null;
  dictionary = next;
  currentSnapshot = { locale, languageMode: mode };
  document.documentElement.lang = locale;
  document.documentElement.dir = locale === "ar" || locale === "he" ? "rtl" : "ltr";
  try {
    localStorage.setItem(STORAGE_KEY, mode);
  } catch {
    // 持久化以 Rust 端的用户配置为准。
  }
  for (const listener of listeners) listener();
  return locale;
}

export async function initializeLanguage() {
  const mode = readInitialLanguageMode();
  try {
    await setLanguageModeState(mode);
  } catch {
    await setLanguageModeState("en");
  }
}

export function subscribeI18n(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

export function t(
  key: MessageKey,
  vars?: Record<string, string | number>,
): string {
  const template = dictionary[key];
  if (!vars) return template;
  return template.replace(/\{(\w+)\}/g, (match, name: string) =>
    Object.prototype.hasOwnProperty.call(vars, name)
      ? isolateValue(vars[name])
      : match,
  );
}

// RTL 文本中的版本号、文件路径与用户输入单独定向，复制操作仍使用原始值。
function isolateValue(value: string | number) {
  const text = String(value);
  return document.documentElement.dir === "rtl" ? `\u2068${text}\u2069` : text;
}

function getI18nSnapshot() {
  return currentSnapshot;
}

export function useI18n() {
  const snap = useSyncExternalStore(
    subscribeI18n,
    getI18nSnapshot,
    getI18nSnapshot,
  );
  return {
    locale: snap.locale,
    languageMode: snap.languageMode,
    t,
  };
}

export function formatInstallSourceLabel(src: string): string {
  switch (src.toLowerCase()) {
    case "standalone":
      return t("installSource.standalone");
    case "winget":
      return "Winget";
    case "homebrew":
      return "Homebrew";
    default:
      return src || t("installSource.unknown");
  }
}

export function formatDownloadProgressText(
  progress: DownloadProgressPayload | null,
  fallback: string,
): string {
  if (!progress) return fallback;
  if (progress.phase === "fetching_meta") return t("download.fetchingMeta");
  if (progress.phase === "verifying") return t("download.verifying");
  if (progress.phase === "extracting") return t("download.extracting");
  const mb = (progress.downloaded_bytes / (1024 * 1024)).toFixed(1);
  if (progress.total_bytes && progress.total_bytes > 0) {
    const totalMb = (progress.total_bytes / (1024 * 1024)).toFixed(1);
    const pct = Math.min(
      100,
      Math.round((progress.downloaded_bytes / progress.total_bytes) * 100),
    );
    return t("download.progressWithTotal", { mb, totalMb, pct });
  }
  return t("download.progress", { mb });
}

export function formatDownloadStatusLine(
  progress: DownloadProgressPayload | null,
  subject: string,
): string {
  if (!progress) return t("download.statusFallback", { subject });
  if (progress.phase === "fetching_meta") {
    return t("download.statusFetchingMeta", { subject });
  }
  if (progress.phase === "verifying") {
    return t("download.statusVerifying", { subject });
  }
  if (progress.phase === "extracting") {
    return t("download.statusExtracting", { subject });
  }
  const mb = (progress.downloaded_bytes / (1024 * 1024)).toFixed(1);
  if (progress.total_bytes && progress.total_bytes > 0) {
    const totalMb = (progress.total_bytes / (1024 * 1024)).toFixed(1);
    const pct = Math.min(
      100,
      Math.round((progress.downloaded_bytes / progress.total_bytes) * 100),
    );
    return t("download.statusProgressWithTotal", {
      subject,
      mb,
      totalMb,
      pct,
    });
  }
  return t("download.statusProgress", { subject, mb });
}
