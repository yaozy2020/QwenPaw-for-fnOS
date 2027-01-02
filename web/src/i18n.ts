import {
  createI18n,
  detectBrowserLocale as sharedDetectBrowserLocale,
  formatMessage,
  normalizeLocale as sharedNormalizeLocale,
  readLocaleMode as sharedReadLocaleMode,
  readStoredLocale as sharedReadStoredLocale,
  resolveInitialLocale as sharedResolveInitialLocale,
  writeStoredLocale as sharedWriteStoredLocale,
  type Locale,
  type LocaleMode,
} from "fnos-console-ui/i18n";

/**
 * 管理页多语言。
 *
 * 词典由本项目维护，语言检测、存储、插值与回退规则由 fnos-console-ui/i18n 承担。
 * 管理页使用独立存储键；手动选定语言时，同步同源对话页的语言偏好。
 */
import { zhCN, type MessageKey } from "./locales/zh-CN.ts";
import { en } from "./locales/en.ts";

export type { Locale, LocaleMode };
export type { MessageKey };

// 共享层的存储函数带 key 参数，本项目的键是固定的，这里包一层保持原签名。
export function normalizeLocale(value: unknown): Locale | null {
  return sharedNormalizeLocale(value);
}

export function detectBrowserLocale(
  languages?: readonly string[] | null,
  language?: string | null,
): Locale {
  return sharedDetectBrowserLocale(languages, language);
}

export function readStoredLocale(storage?: Pick<Storage, "getItem"> | null): Locale | null {
  return sharedReadStoredLocale(storage, LOCALE_STORAGE_KEY);
}

export function writeStoredLocale(
  locale: Locale | null,
  storage?: Pick<Storage, "setItem" | "removeItem"> | null,
): void {
  sharedWriteStoredLocale(locale, storage, LOCALE_STORAGE_KEY);
}

export function readLocaleMode(storage?: Pick<Storage, "getItem"> | null): LocaleMode {
  return sharedReadLocaleMode(storage, LOCALE_STORAGE_KEY);
}

export function resolveInitialLocale(
  storage?: Pick<Storage, "getItem"> | null,
  languages?: readonly string[] | null,
  language?: string | null,
): Locale {
  return sharedResolveInitialLocale(storage, languages, language, LOCALE_STORAGE_KEY);
}

export { formatMessage };

export const LOCALE_STORAGE_KEY = "qwenpaw_locale_v1";

const backendCodeKeys: Readonly<Record<string, MessageKey>> = {
  operation_in_progress: "backend.operation_in_progress",
  recovery_pending: "backend.recovery_pending",
  install_busy: "backend.install_busy",
  stale_task: "backend.stale_task",
  kernel_not_installed: "backend.kernel_not_installed",
  service_started: "backend.service_started",
  service_already_running: "backend.service_already_running",
  service_stopped: "backend.service_stopped",
  service_restarted: "backend.service_restarted",
  logs_cleared: "backend.logs_cleared",
  install_started: "backend.install_started",
  kernel_uninstalled: "backend.kernel_uninstalled",
  native_auth_uninitialized: "backend.native_auth_uninitialized",
  native_auth_mismatch: "backend.native_auth_mismatch",
  native_auth_unconfirmed: "backend.native_auth_unconfirmed",
  native_auth_no_ack: "backend.native_auth_no_ack",
  mirror_saved: "backend.mirror_saved",
  port_in_use: "backend.port_in_use",
  invalid_port_range: "backend.invalid_port_range",
  supervisor_port_in_use: "backend.supervisor_port_in_use",
  kernel_port_in_use: "backend.kernel_port_in_use",
  web_proxy_disabled: "backend.web_proxy_disabled",
  web_proxy_auth_required: "backend.web_proxy_auth_required",
  web_proxy_auth_unavailable: "backend.web_proxy_auth_unavailable",
  web_proxy_port_changed: "backend.web_proxy_port_changed",
  csrf_refreshed: "backend.csrf_refreshed",
  native_auth_adopted_restart_required: "backend.native_auth_adopted_restart_required",
};

const i18n = createI18n({
  storageKey: LOCALE_STORAGE_KEY,
  dictionaries: { "zh-CN": zhCN, en },
  backendCodes: backendCodeKeys,
});

export const {
  localeMode,
  currentLocale,
  syncLocaleFromStorage,
  syncLocaleFromSystem,
  syncDocumentLocale,
} = i18n;

export function setLocaleMode(mode: LocaleMode, persist = true): Locale {
  const locale = i18n.setLocaleMode(mode, persist);
  if (persist && mode !== "system") {
    try {
      localStorage.setItem("language", mode === "zh-CN" ? "zh" : "en");
    } catch {
      return locale;
    }
  }
  return locale;
}

export function toggleLocale(): Locale {
  return setLocaleMode(currentLocale.value === "zh-CN" ? "en" : "zh-CN");
}

/** 翻译当前语言。键不存在时回退到中文，完全不存在时返回键本身。 */
export function t(key: MessageKey, params?: Record<string, string | number>): string {
  return i18n.t(key, params);
}

/** 翻译指定语言。用于后端消息等不需要跟随当前语言的场景。 */
export function tFor(locale: Locale, key: MessageKey, params?: Record<string, string | number>): string {
  return i18n.tFor(locale, key, params);
}

/** 把后端返回的错误码映射到本地文案。 */
export function localizeBackendMessage(
  code: unknown,
  fallback?: string,
  locale: Locale = currentLocale.value,
  params?: Record<string, string | number>,
): string {
  if (typeof code === "string" && Object.prototype.hasOwnProperty.call(backendCodeKeys, code)) {
    return tFor(locale, backendCodeKeys[code], params);
  }
  return fallback || "";
}
