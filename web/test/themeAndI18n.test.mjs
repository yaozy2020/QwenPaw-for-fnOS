import test from "node:test";
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import vm from "node:vm";
import {
  THEME_STORAGE_KEY,
  UI_STYLE_STORAGE_KEY,
  nextThemeMode,
  parseThemeMode,
  parseUiStyle,
  readThemeMode,
  readUiStyle,
  resolveTheme,
  themeColorFor,
  writeThemeMode,
  writeUiStyle,
} from "../src/theme.ts";
import {
  LOCALE_STORAGE_KEY,
  detectBrowserLocale,
  formatMessage,
  localizeBackendMessage,
  normalizeLocale,
  readLocaleMode,
  readStoredLocale,
  resolveInitialLocale,
  tFor,
  writeStoredLocale,
} from "../src/i18n.ts";
import { formatUptime } from "../src/statusStore.ts";

function memoryStorage(initial = {}) {
  const map = new Map(Object.entries(initial));
  return {
    getItem: (key) => (map.has(key) ? map.get(key) : null),
    setItem: (key, value) => { map.set(key, String(value)); },
    removeItem: (key) => { map.delete(key); },
  };
}

test("theme: default mode is system and resolves against OS prefers-color-scheme", () => {
  const storage = memoryStorage();
  assert.equal(readThemeMode(storage), "system");
  assert.equal(parseThemeMode("invalid"), "system");
  assert.equal(resolveTheme("system", false), "light");
  assert.equal(resolveTheme("system", true), "dark");
  assert.equal(resolveTheme("light", true), "light");
  assert.equal(resolveTheme("dark", false), "dark");
  assert.equal(themeColorFor("light"), "#f5f5f5");
  assert.equal(themeColorFor("dark"), "#121212");
});

test("theme: header toggle flips directly between light and dark without cycling system", () => {
  // OS light: system -> dark <-> light
  assert.equal(nextThemeMode("system", false), "dark");
  assert.equal(nextThemeMode("dark", false), "light");
  assert.equal(nextThemeMode("light", false), "dark");

  // OS dark: system -> light <-> dark
  assert.equal(nextThemeMode("system", true), "light");
  assert.equal(nextThemeMode("light", true), "dark");
  assert.equal(nextThemeMode("dark", true), "light");
});

test("theme: writeThemeMode persists manual choices and clears storage for system", () => {
  const storage = memoryStorage();
  writeThemeMode("dark", storage);
  assert.equal(storage.getItem(THEME_STORAGE_KEY), "dark");
  assert.equal(readThemeMode(storage), "dark");

  writeThemeMode("system", storage);
  assert.equal(storage.getItem(THEME_STORAGE_KEY), null);
  assert.equal(readThemeMode(storage), "system");

  const blocked = {
    getItem() { throw new Error("blocked"); },
    setItem() { throw new Error("blocked"); },
    removeItem() { throw new Error("blocked"); },
  };
  assert.equal(readThemeMode(blocked), "system");
  assert.doesNotThrow(() => writeThemeMode("dark", blocked));
});

test("theme: uiStyle defaults to Miuix, persists both styles, and resolves Miuix theme-color", () => {
  const storage = memoryStorage();
  assert.equal(readUiStyle(storage), "miuix");
  assert.equal(parseUiStyle("miuix"), "miuix");
  assert.equal(parseUiStyle("fnos"), "fnos");
  assert.equal(parseUiStyle("unknown"), "miuix");
  // 旧版本的 default 代表飞牛；枚举语义由共享层定义，
  // 存量偏好由 readUiStyle 在读取时迁移。
  assert.equal(parseUiStyle("default"), "miuix");
  assert.equal(readUiStyle({ getItem: () => "default" }), "fnos");
  assert.equal(themeColorFor("light", "miuix"), "#f5f5f5");
  assert.equal(themeColorFor("dark", "miuix"), "#121212");
  assert.equal(themeColorFor("light", "fnos"), "#f5f6f8");
  assert.equal(themeColorFor("dark", "fnos"), "#141518");

  writeUiStyle("miuix", storage);
  assert.equal(storage.getItem(UI_STYLE_STORAGE_KEY), "miuix");
  assert.equal(readUiStyle(storage), "miuix");

  writeUiStyle("fnos", storage);
  assert.equal(storage.getItem(UI_STYLE_STORAGE_KEY), "fnos");
  assert.equal(readUiStyle(storage), "fnos");

  const blocked = {
    getItem() { throw new Error("blocked"); },
    setItem() { throw new Error("blocked"); },
    removeItem() { throw new Error("blocked"); },
  };
  assert.equal(readUiStyle(blocked), "miuix");
  assert.doesNotThrow(() => writeUiStyle("miuix", blocked));
});

function runHeadThemeScript(html, { storedTheme, storedStyle, systemDark }) {
  const script = html.match(/<script>([\s\S]*?)<\/script>/)?.[1];
  assert.ok(script, "inline head script exists");
  const attrs = {};
  let metaColor = "";
  const storage = memoryStorage({
    ...(storedTheme === null ? {} : { [THEME_STORAGE_KEY]: storedTheme }),
    ...(storedStyle === null ? {} : { [UI_STYLE_STORAGE_KEY]: storedStyle }),
  });
  const sandbox = {
    localStorage: storage,
    document: {
      documentElement: { setAttribute: (key, value) => { attrs[key] = String(value); } },
      querySelector: () => ({ setAttribute: (_, value) => { metaColor = String(value); } }),
      title: "",
    },
    window: { matchMedia: () => ({ matches: systemDark }) },
    navigator: { languages: ["zh-CN"], language: "zh-CN" },
  };
  vm.runInNewContext(script, sandbox);
  return { attrs, metaColor, storage };
}

test("theme: fnOS style label omits 原生 in zh-CN and Native in en", () => {
  assert.equal(tFor("zh-CN", "config.uiStyleFnos"), "飞牛");
  assert.equal(tFor("en", "config.uiStyleFnos"), "fnOS");
  assert.equal(tFor("zh-CN", "config.uiStyleMiuix"), "Miuix");
});

async function readThemeCssBgTokens() {
  const css = await readFile(new URL("../src/styles/theme.css", import.meta.url), "utf8");
  const bgByCombo = {};
  for (const style of ["miuix", "fnos"]) {
    for (const theme of ["light", "dark"]) {
      const selector = `html[data-ui-style="${style}"][data-theme="${theme}"]`;
      const block = css.match(new RegExp(selector.replace(/[.*+?^${}()|[\]\\"]/g, "\\$&") + "\\s*\\{([^}]*)\\}"))?.[1];
      assert.ok(block, `theme.css block exists for ${selector}`);
      const bg = block.match(/--bg:\s*(#[0-9a-fA-F]{6})\b/)?.[1]?.toLowerCase();
      assert.ok(bg, `theme.css defines hex --bg for ${selector}`);
      bgByCombo[`${style}:${theme}`] = bg;
    }
  }
  return bgByCombo;
}

test("theme: themeColorFor matches theme.css --bg tokens for all four style/theme combinations", async () => {
  const bgByCombo = await readThemeCssBgTokens();
  for (const style of ["miuix", "fnos"]) {
    for (const theme of ["light", "dark"]) {
      assert.equal(themeColorFor(theme, style), bgByCombo[`${style}:${theme}`], `${style}/${theme}`);
    }
  }
});

test("theme: pre-bundle index head script matches runtime theme and CSS-gated uiStyle tokens", async () => {
  const html = await readFile(new URL("../src/index.html", import.meta.url), "utf8");
  const bgByCombo = await readThemeCssBgTokens();
  assert.equal(html.match(/<meta name="theme-color" content="([^"]+)">/)?.[1], bgByCombo["miuix:light"]);
  for (const storedStyle of [null, "miuix", "fnos", "default", "unknown"]) {
    for (const storedTheme of [null, "light", "dark"]) {
      for (const systemDark of [false, true]) {
        const { attrs, metaColor, storage } = runHeadThemeScript(html, { storedTheme, storedStyle, systemDark });
        const expectedStyle = readUiStyle(storage);
        const expectedTheme = resolveTheme(readThemeMode(storage), systemDark);
        assert.equal(attrs["data-ui-style"], expectedStyle, `storedStyle=${storedStyle}`);
        assert.ok(attrs["data-ui-style"] === "miuix" || attrs["data-ui-style"] === "fnos");
        assert.equal(attrs["data-theme"], expectedTheme);
        assert.equal(metaColor, themeColorFor(expectedTheme, expectedStyle));
        assert.equal(metaColor, bgByCombo[`${expectedStyle}:${expectedTheme}`]);
      }
    }
  }
});

test("theme: pre-bundle auth-callback script matches runtime theme and style tokens", async () => {
  const html = await readFile(new URL("../src/auth-callback.html", import.meta.url), "utf8");
  const bgByCombo = await readThemeCssBgTokens();
  const source = html.match(/<script>([\s\S]*?)<\/script>/)?.[1];
  assert.ok(source);
  assert.equal(html.match(/<meta name="theme-color" content="([^"]+)">/)?.[1], bgByCombo["miuix:light"]);
  for (const storedStyle of [null, "miuix", "fnos", "default", "unknown"]) {
    for (const storedTheme of [null, "light", "dark"]) {
      for (const systemDark of [false, true]) {
        const attrs = {};
        let metaColor = "";
        const storage = memoryStorage({
          ...(storedStyle === null ? {} : { [UI_STYLE_STORAGE_KEY]: storedStyle }),
          ...(storedTheme === null ? {} : { [THEME_STORAGE_KEY]: storedTheme }),
        });
        const documentElement = { setAttribute: (key, value) => { attrs[key] = String(value); }, lang: "" };
        const elements = Object.fromEntries(
          ["title", "message", "path", "close"].map(id => [id, { textContent: "", hidden: true, addEventListener() {} }]),
        );
        const win = {
          localStorage: storage,
          location: { search: "?status=error&error=access_denied", origin: "https://nas.example" },
          matchMedia: () => ({ matches: systemDark, addEventListener() {} }),
          addEventListener() {},
          navigator: { language: "zh-CN" },
        };
        const doc = {
          documentElement,
          querySelector: () => ({ setAttribute: (_, value) => { metaColor = String(value); } }),
          getElementById: id => elements[id],
          title: "",
        };
        new Function("window", "document", "location", source)(win, doc, win.location);
        const expectedStyle = readUiStyle(storage);
        assert.equal(attrs["data-ui-style"], expectedStyle, `storedStyle=${storedStyle}`);
        assert.ok(attrs["data-ui-style"] === "miuix" || attrs["data-ui-style"] === "fnos");
        assert.equal(attrs["data-theme"], resolveTheme(readThemeMode(storage), systemDark));
        assert.equal(metaColor, themeColorFor(attrs["data-theme"], attrs["data-ui-style"]));
        assert.equal(metaColor, bgByCombo[`${attrs["data-ui-style"]}:${attrs["data-theme"]}`]);
      }
    }
  }
});

test("i18n: locale detection, storage precedence, and interpolation", () => {
  assert.equal(normalizeLocale("zh-Hans-CN"), "zh-CN");
  assert.equal(normalizeLocale("en-GB"), "en");
  assert.equal(normalizeLocale("fr-FR"), null);

  assert.equal(detectBrowserLocale(["en-US", "zh-CN"], "zh-CN"), "en");
  assert.equal(detectBrowserLocale(["ja-JP", "zh-TW"], "en-US"), "zh-CN");
  assert.equal(detectBrowserLocale([], "fr-FR"), "zh-CN");

  const storage = memoryStorage();
  assert.equal(readLocaleMode(storage), "system");
  assert.equal(resolveInitialLocale(storage, ["en-US"], "en-US"), "en");
  writeStoredLocale("zh-CN", storage);
  assert.equal(storage.getItem(LOCALE_STORAGE_KEY), "zh-CN");
  assert.equal(readLocaleMode(storage), "zh-CN");
  assert.equal(readStoredLocale(storage), "zh-CN");
  assert.equal(resolveInitialLocale(storage, ["en-US"], "en-US"), "zh-CN");
  writeStoredLocale(null, storage);
  assert.equal(readLocaleMode(storage), "system");
  assert.equal(readStoredLocale(storage), null);

  assert.equal(formatMessage("v{version} ({count})", { version: "2.3.0", count: 3 }), "v2.3.0 (3)");
  assert.equal(tFor("zh-CN", "overview.uptimePrefix", { uptime: "10秒" }), "已运行 10秒");
  assert.equal(tFor("en", "overview.uptimePrefix", { uptime: "10s" }), "Up 10s");
});

test("i18n: formatUptime supports zh-CN and en locales", () => {
  assert.equal(formatUptime(45, "zh-CN"), "45秒");
  assert.equal(formatUptime(45, "en"), "45s");
  assert.equal(formatUptime(125, "zh-CN"), "2分 5秒");
  assert.equal(formatUptime(125, "en"), "2m 5s");
  assert.equal(formatUptime(90061, "zh-CN"), "1天 01:01");
  assert.equal(formatUptime(90061, "en"), "1d 01:01");
});

test("i18n: localizeBackendMessage translates known codes and falls back to raw message", () => {
  assert.equal(localizeBackendMessage("service_started", "QwenPaw 已启动", "en"), "QwenPaw started");
  assert.equal(localizeBackendMessage("service_started", "QwenPaw 已启动", "zh-CN"), "QwenPaw 已启动");
  assert.equal(localizeBackendMessage("port_in_use", "端口已被内核或管理器使用", "en"), "Port is already used by the kernel or supervisor");
  assert.equal(localizeBackendMessage("csrf_refreshed", "Forbidden", "zh-CN"), "页面安全凭证已刷新，请重新执行操作");
  assert.equal(localizeBackendMessage("csrf_refreshed", "Forbidden", "en"), "Security credential refreshed. Please retry the action.");
  assert.equal(localizeBackendMessage("native_auth_adopted_restart_required", "Forbidden", "zh-CN"), "当前内核由管理服务重启后接管，请先在概览重启 QwenPaw 服务，再重置密码");
  assert.equal(localizeBackendMessage("unknown_code", "custom detail", "en"), "custom detail");
  assert.equal(localizeBackendMessage(undefined, "raw error", "en"), "raw error");
});
