import { computed } from "vue";
import {
  createTheme,
  parseUiStyle as sharedParseUiStyle,
  type Theme,
  type ThemeMode,
  type UiStyle,
} from "fnos-console-ui/theme";

/**
 * 管理页深浅色与界面风格。
 *
 * 主题与风格的状态、读写规则由 fnos-console-ui/theme 承担；本模块保留
 * QwenPaw 的对外 API 与存储键，并负责把旧的风格偏好迁移到共享层的枚举。
 */
export type { Theme, ThemeMode, UiStyle };

export const THEME_STORAGE_KEY = "qwenpaw_theme_v2";
export const LEGACY_THEME_STORAGE_KEY = "qwenpaw_theme";
export const UI_STYLE_STORAGE_KEY = "qwenpaw_ui_style_v1";

/**
 * 旧版本只认 default / miuix，default 即飞牛原生风格。
 * 共享层把枚举收敛为 miuix / fnos，存量偏好在存储层迁移。
 */
const LEGACY_STYLE_MIGRATION: Record<string, UiStyle> = {
  default: "fnos",
  miuix: "miuix",
};

export function parseThemeMode(value: unknown): ThemeMode {
  return value === "light" || value === "dark" ? value : "system";
}

/**
 * 解析风格值。枚举语义由共享层定义，本项目不另作判断；
 * 旧值的迁移在存储写入时完成，见 migrateStoredUiStyle。
 */
export function parseUiStyle(value: unknown): UiStyle {
  return sharedParseUiStyle(value);
}

export function readThemeMode(storage?: Pick<Storage, "getItem"> | null): ThemeMode {
  try {
    return parseThemeMode(storage?.getItem(THEME_STORAGE_KEY) ?? null);
  } catch {
    return "system";
  }
}

export function writeThemeMode(mode: ThemeMode, storage?: Pick<Storage, "setItem" | "removeItem"> | null): void {
  try {
    if (mode === "system") storage?.removeItem(THEME_STORAGE_KEY);
    else storage?.setItem(THEME_STORAGE_KEY, mode);
  } catch {
    /* Storage may be blocked; keep the choice in memory for this session. */
  }
}

export function readUiStyle(storage?: Pick<Storage, "getItem"> | null): UiStyle {
  try {
    const raw = storage?.getItem(UI_STYLE_STORAGE_KEY) ?? null;
    const migrated = typeof raw === "string" ? LEGACY_STYLE_MIGRATION[raw] : undefined;
    return migrated ?? parseUiStyle(raw);
  } catch {
    return "miuix";
  }
}

export function writeUiStyle(style: UiStyle, storage?: Pick<Storage, "setItem" | "removeItem"> | null): void {
  try {
    storage?.setItem(UI_STYLE_STORAGE_KEY, style);
  } catch {
    /* Storage may be blocked; keep the choice in memory for this session. */
  }
}

export function resolveTheme(mode: ThemeMode, systemDark: boolean): Theme {
  return mode === "system" ? (systemDark ? "dark" : "light") : mode;
}

/**
 * Header toggle flips directly between light and dark based on the currently
 * resolved theme; returning to "system" (follow OS) lives in Settings.
 */
export function nextThemeMode(mode: ThemeMode, systemDark: boolean): Theme {
  return resolveTheme(mode, systemDark) === "dark" ? "light" : "dark";
}

export function themeColorFor(theme: Theme, style: UiStyle = "miuix"): string {
  if (style === "miuix") return theme === "dark" ? "#131315" : "#f4f3f0";
  return theme === "dark" ? "#141518" : "#f6f7f9";
}

function safeThemeStorage(): Storage | null {
  try {
    return typeof window !== "undefined" ? window.localStorage : null;
  } catch {
    return null;
  }
}

/**
 * 把存量风格偏好写回存储，使共享层读到的是新枚举。
 * 旧值 default 代表飞牛原生，迁到 fnos；未知的值按 Miuix 处理。
 */
function migrateStoredUiStyle(storage: Storage | null): void {
  if (!storage) return;
  try {
    const raw = storage.getItem(UI_STYLE_STORAGE_KEY);
    if (raw === null) return;
    const migrated = LEGACY_STYLE_MIGRATION[raw];
    if (!migrated || migrated === raw) return;
    storage.setItem(UI_STYLE_STORAGE_KEY, migrated);
  } catch {
    /* Storage may be blocked; keep the choice in memory for this session. */
  }
}

const themeStorage = safeThemeStorage();
migrateStoredUiStyle(themeStorage);

const theme = createTheme({
  keys: {
    theme: THEME_STORAGE_KEY,
    uiStyle: UI_STYLE_STORAGE_KEY,
    legacyTheme: LEGACY_THEME_STORAGE_KEY,
  },
  initialStyle: "miuix",
  themeColor: themeColorFor,
  storage: themeStorage,
});

export const themeMode = computed(() => theme.themeMode.value);
export const currentTheme = computed(() => theme.currentTheme.value);
export const uiStyle = computed(() => theme.uiStyle.value);

export function syncDocumentTheme(
  resolved: Theme = currentTheme.value,
  mode: ThemeMode = themeMode.value,
  style: UiStyle = uiStyle.value,
): void {
  theme.syncDocumentTheme(resolved, mode, style);
}

export function setThemeMode(mode: ThemeMode, persist = true): Theme {
  return theme.setThemeMode(mode, persist);
}

export function toggleTheme(persist = true): Theme {
  return theme.toggleTheme(persist);
}

export function syncThemeFromStorage(): Theme {
  return theme.syncThemeFromStorage();
}

export function syncThemeFromSystem(isDark: boolean): Theme {
  return theme.syncThemeFromSystem(isDark);
}

export function setUiStyle(style: UiStyle, persist = true): UiStyle {
  return theme.setUiStyle(style, persist);
}

export function syncUiStyleFromStorage(): UiStyle {
  return theme.syncUiStyleFromStorage();
}
