import test, { before, after } from "node:test";
import assert from "node:assert/strict";
import { existsSync } from "node:fs";
import { mkdir, readFile } from "node:fs/promises";
import { join } from "node:path";
import { buildPanel } from "../build-panel.mjs";
import { chromium, expect } from "@playwright/test";
import { resolveChromiumExecutable, projectBuildRoot } from "../local-paths.mjs";

async function pickVersion(page, version) {
  await page.locator('#targetVersion').click();
  await page.locator(`#versionOptions [data-version="${version}"]`).click();
}

async function openLogTools(page) {
  const tools = page.locator('#logTools');
  if (!await tools.evaluate(element => element.open)) await tools.locator('summary').click();
}

const prefix = "/app/qwenpaw/";
const origin = "http://qwenpaw.test";
const chromiumExecutable = resolveChromiumExecutable();
const browserUnavailable = chromiumExecutable && existsSync(chromiumExecutable)
  ? null
  : "Playwright Chromium is not installed; run the frontend browser tests in an environment with Chromium";
if (browserUnavailable && (process.env.STRICT_CI === "1" || process.env.CI || process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE)) {
  throw new Error(`${browserUnavailable}: ${chromiumExecutable}`);
}
let html;
let browser;
const screenshotDirectory = process.env.QWENPAW_UI_ARTIFACT_DIR
  || (process.platform === "win32"
    ? "C:/Users/Docker/AppData/Local/QwenPawDevTools/perf13-ui"
    : join(projectBuildRoot, "validation", "screenshots"));

const browserTest = (name, fn) => browserUnavailable
  ? test(name, { skip: browserUnavailable }, fn)
  : test(name, fn);

before(async () => {
  if (browserUnavailable) return;
  await mkdir(screenshotDirectory, { recursive: true });
  ({ html } = await buildPanel('dev', { testHooks: true }));
  browser = await chromium.launch({ executablePath: chromiumExecutable, headless: true, args: ["--no-sandbox"] });
});

after(async () => { await browser?.close(); });

async function fixture(t, options = {}) {
  const state = {
    status: { success: true, installed: false, running: false, install: { running: false } },
    proxy: { success: true, port: 43126, public: false },
    proxyStatus: 200,
    versions: { success: true, latest_stable: "2.0.0", recommended_version: "2.0.0", versions: [
      { version: "2.1.0b1", is_beta: true }, { version: "2.0.0", is_beta: false }, { version: "1.9.0", is_beta: false },
    ] },
    install: { success: true, upgrading: false, running: false, seq: 41, instance: "worker-a", phase: "idle" },
    logs: ["原始服务日志"],
    supervisorLogs: ["[Supervisor] +0s token file ready", "[Supervisor] +1s failed to sync mirror", "[Supervisor] +2s listening ready"],
    installLogs: ["本任务日志"],
    clearStatus: 200,
    posts: [], logQueries: [], liveLogQueries: [], logSources: [], clearedSources: [], requestPaths: [], statusPolls: 0, statusRequests: 0, portChecksSeen: [], portChecks: {},
    ...options,
  };
  const context = await browser.newContext({ locale: options.locale ?? "zh-CN", viewport: options.viewport, deviceScaleFactor: options.deviceScaleFactor, javaScriptEnabled: options.javaScriptEnabled, userAgent: options.userAgent });
  t.after(() => context.close());
  await context.addCookies([{ name: "qwenpaw_csrf", value: "test-token", url: origin }]);
  const page = await context.newPage();
  page.setDefaultTimeout(6000);
  // 布局断言按风格分别验证；未指定时保持默认的 Miuix。
  if (options.uiStyle) {
    await page.addInitScript((style) => {
      localStorage.setItem('qwenpaw_ui_style_v1', style);
    }, options.uiStyle);
  }
  if (options.initScript) await page.addInitScript(options.initScript, options.initScriptArgs);
  await page.route("**/*", async route => {
    const req = route.request();
    const url = new URL(req.url());
    if (url.pathname === prefix) return route.fulfill({ contentType: "text/html", body: html });
    if (url.pathname === `${prefix}web/`) return route.fulfill({ contentType: "text/html", body: "<html><body>QwenPaw Web</body></html>" });
    if (url.pathname === `${prefix}web/api/workspace/project-directory/dirs`) {
      if (req.method() === "GET") state.projectReads = (state.projectReads || 0) + 1;
      if (req.method() !== "GET") (state.projectWrites ??= []).push(req.method());
      if (req.method() === "PUT") state.projectDirs = req.postDataJSON().project_dirs;
      if (req.method() === "DELETE") state.projectDirs = [];
      return route.fulfill({ json: { project_dirs: state.projectDirs || [] } });
    }
    if (!url.pathname.startsWith(`${prefix}api/`)) return route.abort();
    const path = url.pathname.slice(`${prefix}api/`.length);
    state.requestPaths.push({ method: req.method(), path });
    if (req.method() === "POST") {
      state.posts.push({ path, body: path === 'kernel/admin-password' ? null : req.postDataJSON(), csrf: req.headers()["x-csrf-token"] });
      if (path === "kernel/install") {
        const { task, version } = req.postDataJSON();
        if (task.seq !== state.install.seq || task.instance !== state.install.instance) {
          return route.fulfill({ status: 409, json: { success: false, code: 'stale_task' } });
        }
        state.install = { ...task, seq: task.seq + 1, success: true, upgrading: true, running: true, expected: version, phase: 'installing' };
        if (state.dropInstallReceipt) return route.abort('failed');
        return route.fulfill({ json: { ...task, success: true, seq: state.install.seq } });
      }
      if (path === 'stop' && state.controlHeld) await state.controlHeld;
      if (path === "kernel/admin-password") {
        if (state.resetHeld) await state.resetHeld;
        if (state.resetReply) return route.fulfill(state.resetReply);
      }
      if (path === "authorized-dirs/check") return route.fulfill({ json: { success: true, path: req.postDataJSON().path, readable: true, writable: true } });
      if (path === "logs/clear") {
        const source = url.searchParams.get("source") || "kernel";
        state.clearedSources.push(source);
        if (state.clearStatus === 200) {
          if (source === "supervisor") state.supervisorLogs = [];
          else state.logs = [];
        }
        return route.fulfill({ status: state.clearStatus, json: { success: state.clearStatus === 200, message: "删除失败" } });
      }
      if (path === "web-proxy/port") return route.fulfill({ json: { success: true, port: req.postDataJSON().port } });
      return route.fulfill({ json: { success: true } });
    }
    if (path === 'authorized-dirs/available') return route.fulfill({ json: {
      success: true, paths: state.available ?? [], startup: state.startup ?? [],
      confirm_startup: state.confirmStartup === true, issues: state.issues ?? [],
    } });
    if (path === 'kernel/environment' && state.environmentReply) {
      if (state.environmentHeld) await state.environmentHeld;
      return route.fulfill(state.environmentReply);
    }
    if (path === "kernel/versions" && state.versionsHeld) await state.versionsHeld;
    if (path === "status") {
      state.statusRequests++;
      const statusCode = state.statusCode || 200;
      const status = structuredClone(state.status);
      if (status.install) Object.assign(status.install, { seq: state.install.seq, instance: state.install.instance });
      if (state.statusHeld) {
        const held = state.statusHeld;
        state.statusHeld = null;
        await held;
      }
      return route.fulfill({ status: statusCode, json: status });
    }
    if (path === "web-proxy/port") {
      const reply = { status: state.proxyStatus, json: structuredClone(state.proxy) };
      if (state.proxyHeld) await state.proxyHeld;
      return route.fulfill(reply);
    }
    if (path === "kernel/versions") return route.fulfill({ json: state.versions });
    if (path === "kernel/install-status") { state.statusPolls++; return route.fulfill({ json: state.install }); }
    if (path === "kernel/install-log") {
      state.logQueries.push({ seq: url.searchParams.get("seq"), instance: url.searchParams.get("instance") });
      return route.fulfill({ json: { success: true, logs: state.installLogs } });
    }
    if (path === "logs") {
      const tail = Number(url.searchParams.get("tail"));
      const source = url.searchParams.get("source") || "kernel";
      state.liveLogQueries.push(tail);
      state.logSources.push(source);
      const logs = structuredClone(source === "supervisor" ? state.supervisorLogs : state.logs);
      if (state.logsHeld) await state.logsHeld;
      return route.fulfill({ json: { success: true, logs: logs.slice(-tail) } });
    }
    if (path === "mirror") return route.fulfill({ json: { success: true, mirror: state.mirror ?? "" } });
    if (path === "port/check") {
      const port = Number(url.searchParams.get("port"));
      const target = url.searchParams.get("target");
      state.portChecksSeen.push({ method: req.method(), port, target });
      const custom = state.portChecks?.[`${target}:${port}`];
      if (custom) {
        if (custom.networkError) return route.abort("internetdisconnected");
        return route.fulfill({ status: custom.status ?? 200, json: custom.body });
      }
      return route.fulfill({ json: { ok: true, success: true, valid: true, port } });
    }
    return route.fulfill({ status: 404, json: { success: false } });
  });
  return { page, state };
}

async function openInstall(page) {
  await expect(page.locator("#btnUpgradeAction")).toBeEnabled();
  await page.locator("#btnUpgradeAction").click();
  await page.locator("#modalConfirmBtn").click();
  await expect(page.locator("#upgradeModal")).toHaveClass(/active/);
}

browserTest('local environment checks only on demand, handles missing tools and retries without writes', async t => {
  let release;
  const { page, state } = await fixture(t, {
    viewport: { width: 390, height: 844 },
    environmentHeld: new Promise(resolve => { release = resolve; }),
    environmentReply: { json: { venv: false, tools: [
      { name: 'python3', status: 'ready', source: 'fnos', version: '3.12.4' },
      { name: 'git', status: 'ready', source: 'system', version: '2.47.0' },
      { name: 'go', status: 'missing' },
      { name: 'java', status: 'timeout', source: 'fnos' },
    ] } },
  });
  const requests = () => state.requestPaths.filter(r => r.path === 'kernel/environment');
  await page.goto(origin + prefix);
  await expect(page.locator('#kernelInstallTip')).toBeVisible();
  const panel = page.locator('#version .environment');
  const summary = panel.locator('summary');
  await expect(summary).toHaveText('本机环境');
  assert.equal(requests().length, 0);
  await summary.click();
  await expect(panel.locator('button')).toBeDisabled();
  release();
  await expect(panel).toContainText('未找到内核虚拟环境的 Python');
  await expect(panel.locator('dl')).toContainText('飞牛套件');
  await expect(panel.locator('dl')).toContainText('系统');
  await expect(panel.locator('dl')).toContainText('未检测到');
  await expect(panel.locator('dl')).toContainText('检测超时');
  assert.equal(await panel.evaluate(el => el.scrollWidth > el.clientWidth), false);
  await panel.screenshot({ path: join(screenshotDirectory, 'environment-mobile.png') });
  state.environmentReply = { status: 429, json: { error: 'busy' } };
  await panel.getByText('重新检测').click();
  await expect(panel).toContainText('请稍后重试');
  await expect(panel.locator('dl')).toHaveCount(0);
  state.environmentReply = { json: { venv: true, tools: [{ name: 'python3', source: 'venv', status: 'ready', version: '3.12.4' }] } };
  await panel.getByText('重新检测').click();
  await expect(panel.locator('dl')).toContainText('内核环境');
  await expect(panel.locator('dl')).toContainText('3.12.4');
  await summary.click();
  await expect(panel.locator('dl')).not.toBeVisible();
  assert.deepEqual(requests().map(r => r.method), ['GET', 'GET', 'GET']);
  assert.deepEqual(state.posts, []);
});

browserTest('homepage has one labeled version picker without expanding a detail view', async t => {
  const {page, state} = await fixture(t, { status: runningStatus });
  await page.goto(origin + prefix);
  const select = page.locator('#targetVersion');
  await expect(select).toHaveAttribute('aria-haspopup', 'listbox');
  await expect(select).toBeVisible();
  await expect(select).toBeDisabled();
  assert.equal(state.requestPaths.filter(r => r.path === 'kernel/versions').length, 0);
  await page.getByRole('button', {name: '检查更新', exact: true }).click();
  await select.click();
  const rows = page.getByRole('option');
  await expect(rows.locator('.history-version')).toHaveText(['v2.1.0b1', 'v2.0.0', 'v1.9.0']);
  await expect(rows.nth(0)).toContainText('测试版');
  await expect(rows.nth(1)).toContainText('正式版');
  await expect(rows.nth(1)).toContainText('随包适配补丁');
  await expect(rows.nth(1)).toContainText('当前安装');
  await expect(rows.nth(1)).toBeFocused();
  await page.keyboard.press('Escape');
  await expect(select).toBeFocused();
  await select.click();
  await page.locator('#versionTitle').click();
  await expect(select).toHaveAttribute('aria-expanded', 'false');
  await pickVersion(page, '1.9.0');
  await expect(select).toBeFocused();
  assert.equal(state.posts.filter(r => r.path === 'kernel/install').length, 0);
  await expect(page.locator('#downgradeWarnBar')).toBeVisible();
  await expect(page).toHaveURL(/#overview$/);
});

browserTest('maintenance controls mount on first visit and keep the open recovery guide on return', async t => {
  const { page } = await fixture(t, { status: runningStatus });
  await page.goto(origin + prefix);
  await expect(page.locator('#overviewPid')).toHaveText('421');
  assert.equal(await page.locator('#btnChangeServicePort, #authorizedDirsList').count(), 0);
  await page.locator('[data-section="authorization"]').click();
  await expect(page.locator('#authorizedDirsList')).toContainText('尚未绑定项目目录');
  assert.equal(await page.locator('#btnChangeServicePort').count(), 0);
  const guide = page.locator('#authorization details');
  await guide.locator('summary').click();
  await page.locator('[data-section="configuration"]').click();
  await expect(page.locator('#valPort')).toHaveText('18088');
  await page.goBack();
  await expect(page.locator('#authorization')).toBeVisible();
  await expect(guide).toHaveJSProperty('open', true);
});

browserTest('checking install protection submits one protected job after confirmation', async t => {
  const {page, state} = await fixture(t);
  await page.goto(origin + prefix);
  const backup = page.getByLabel('安装前备份已有数据');
  await expect(backup).not.toBeChecked(); await backup.check();
  await openInstall(page);
  const installs = state.posts.filter(p => p.path === 'kernel/install');
  assert.equal(installs.length, 1);
  const { task, ...body } = installs[0].body;
  assert.deepEqual(body, {version:'2.0.0',mirror:'',backup:true});
  assert.deepEqual(task, { seq: 41, instance: 'worker-a', request_id: state.install.request_id });
  assert.match(task.request_id, /^[0-9a-f]{32}$/);
});

async function pollNow(page, state) {
  const before = state.statusPolls;
  await page.evaluate(() => window.dispatchEvent(new Event("pageshow")));
  await expect.poll(() => state.statusPolls).toBeGreaterThan(before);
}

async function box(locator) {
  const bounds = await locator.boundingBox();
  assert.ok(bounds, "element is rendered");
  return bounds;
}

const desktop = { width: 1440, height: 900 };

browserTest('fnOS console title follows the current section and locale', async t => {
  const { page } = await fixture(t, {
    userAgent: 'Mozilla/5.0 FNAppType/Android FNAppVer/1.38.2',
    viewport: { width: 390, height: 844 },
  });
  page.on('pageerror', error => console.error('title regression pageerror:', error.message));
  await page.goto(origin + prefix);
  await expect(page).toHaveTitle('概览 · QwenPaw');
  await page.locator('[data-section="configuration"]').click();
  await expect(page).toHaveTitle('配置 · QwenPaw');
  await page.locator('#localeToggleBtn').click();
  await expect(page).toHaveTitle('Settings · QwenPaw');
  await page.locator('[data-section="authorization"]').click();
  await expect(page).toHaveTitle('Access & Backup · QwenPaw');
  await page.locator('[data-section="logs"]').click();
  await expect(page).toHaveTitle('Logs · QwenPaw');
});

const runningStatus = {
  success: true, installed: true, running: true, pid: 421,
  startAt: Math.floor(Date.now() / 1000) - 3600, cpu: 1.5, memKB: 102400,
  version: "2.0.0", port: 18088, authEnabled: true, authStatus: "protected", install: { running: false },
};

function installStatusEventHost() {
  window.testHidden = false;
  Object.defineProperty(document, "hidden", { configurable: true, get: () => window.testHidden });
  window.setTestHidden = hidden => {
    window.testHidden = hidden;
    document.dispatchEvent(new Event("visibilitychange"));
  };
  const originalSetInterval = window.setInterval;
  const originalClearInterval = window.clearInterval;
  window.intervalCallbacks = new Map();
  window.setInterval = (callback, delay, ...args) => {
    const id = originalSetInterval(callback, delay, ...args);
    window.intervalCallbacks.set(id, { callback, delay });
    return id;
  };
  window.clearInterval = id => {
    window.intervalCallbacks.delete(id);
    originalClearInterval(id);
  };
  window.fireInterval = delay => {
    for (const timer of window.intervalCallbacks.values()) {
      if (timer.delay === delay) timer.callback();
    }
  };
  class FakeEventSource {
    static instances = [];
    listeners = new Map();
    constructor(url) { this.url = url; FakeEventSource.instances.push(this); }
    addEventListener(type, listener) { this.listeners.set(type, listener); }
    emit(type, data) { this.listeners.get(type)?.({ data }); }
    close() { this.closed = true; }
  }
  window.EventSource = FakeEventSource;
}

async function emitSnapshot(page, snapshot, index = 0) {
  await page.evaluate(({ snapshot, index }) => {
    window.EventSource.instances[index].emit("snapshot", JSON.stringify(snapshot));
  }, { snapshot, index });
}

browserTest("panel: mobile overview reads no logs and opens full history on demand", async t => {
  const { page, state } = await fixture(t, { viewport: { width: 390, height: 844 }, status: runningStatus });
  await page.goto(origin + prefix);
  await expect(page.locator("#overviewLogPreview")).toHaveCount(0);
  assert.deepEqual(state.liveLogQueries, []);
  await expect(page.locator("#logTerminal .log-chunk")).toHaveCount(0);
  await page.locator("#mobileSectionNav [href='#logs']").click();
  await expect(page.locator("#logTerminal")).toContainText("原始服务日志");
  assert.deepEqual(state.liveLogQueries, [2000]);
  await page.locator("#mobileSectionNav [href='#configuration']").click();
  await page.evaluate(() => window.fetchLogs());
  assert.deepEqual(state.liveLogQueries, [2000]);
});

browserTest("log source switch keeps filter, SSE, export and clear on the selected source", async t => {
  const { page, state } = await fixture(t, {
    viewport: { width: 1280, height: 900 },
    initScript: installStatusEventHost,
  });
  await page.goto(origin + prefix + "#logs");
  await expect(page.locator(".log-file-name")).toHaveText("qwenpaw.log");
  await expect(page.locator("#logTerminal")).toContainText("原始服务日志");
  await openLogTools(page);
  const sourceGroup = page.getByRole("group", { name: "日志来源" });
  const kernelButton = sourceGroup.locator('[data-source="kernel"]');
  const panelButton = sourceGroup.locator('[data-source="supervisor"]');
  await expect(kernelButton).toHaveAttribute("aria-pressed", "true");
  await expect(panelButton).toHaveAttribute("aria-pressed", "false");

  await panelButton.click();
  await expect(panelButton).toHaveAttribute("aria-pressed", "true");
  await expect(kernelButton).toHaveAttribute("aria-pressed", "false");
  await expect(page.locator(".log-file-name")).toHaveText("supervisor.log");
  await expect(page.locator("#logTerminal")).toContainText("failed to sync mirror");
  await expect(page.locator("#logTerminal")).not.toContainText("原始服务日志");
  assert.equal(state.logSources.at(-1), "supervisor");

  await openLogTools(page);
  await page.locator("#logSearchInput").fill("failed");
  await expect(page.locator("#logFilterCount")).toContainText("1 / 3");
  const pendingFiltered = page.waitForEvent("download");
  await page.locator("#exportLogsBtn").click();
  const filteredDownload = await pendingFiltered;
  assert.match(filteredDownload.suggestedFilename(), /^supervisor-filtered-.*\.log$/);
  assert.equal(await readFile(await filteredDownload.path(), "utf8"), "[Supervisor] +1s failed to sync mirror\n");
  await page.locator("#clearLogFilterBtn").click();
  await expect(page.locator("#logFilterCount")).toHaveCount(0);

  const before = state.logSources.length;
  await page.evaluate(() => {
    const streams = window.EventSource.instances.filter(stream => !stream.closed && String(stream.url).includes("watch=logs"));
    for (const stream of streams) stream.emit("log-change", "1");
  });
  await expect.poll(() => state.logSources.length).toBeGreaterThan(before);
  assert.equal(state.logSources.at(-1), "supervisor");

  await page.locator("#clearLogsBtn").click();
  await expect(page.locator("#modalTitle")).toHaveText("删除服务日志");
  await expect(page.locator("#customModal")).toContainText("supervisor.log");
  await page.locator("#modalConfirmBtn").click();
  await expect.poll(() => state.supervisorLogs.length).toBe(0);
  await expect(page.locator("#logTerminal")).not.toContainText("token file ready");
  assert.deepEqual(state.logs, ["原始服务日志"]);
  assert.deepEqual(state.clearedSources, ["supervisor"]);

  await kernelButton.click();
  await expect(page.locator(".log-file-name")).toHaveText("qwenpaw.log");
  await expect(page.locator("#logTerminal")).toContainText("原始服务日志");

  await page.setViewportSize({ width: 390, height: 844 });
  await expect(panelButton).toBeVisible();
  const panelBounds = await panelButton.boundingBox();
  assert(panelBounds && panelBounds.x >= 0 && panelBounds.x + panelBounds.width <= 390, JSON.stringify(panelBounds));
  state.supervisorLogs.push("[Supervisor] narrow viewport ready");
  await panelButton.click();
  await expect(page.locator("#logTerminal")).toContainText("narrow viewport ready");
});

browserTest("panel: missing EventSource keeps navigation and fallback status updates", async t => {
  const { page, state } = await fixture(t, { viewport: { width: 390, height: 844 }, status: runningStatus, initScript: () => { delete window.EventSource; } });
  const errors = [];
  page.on("pageerror", error => errors.push(error.message));
  await page.goto(origin + prefix);
  await expect(page.locator("html")).toHaveAttribute("data-mobile-section", "overview");
  state.status = { ...runningStatus, running: false };
  await page.evaluate(() => document.dispatchEvent(new Event("visibilitychange")));
  await expect(page.locator("#statusCardMount .status-text")).toHaveText("已停止");
  assert.deepEqual(errors, []);
});

browserTest("header and overview distinguish starting, unconfirmed and ready processes", async t => {
  const { page, state } = await fixture(t, {
    viewport: { width: 390, height: 844 }, status: { ...runningStatus, startup: "starting" },
  });
  await page.goto(origin + prefix);
  const header = page.locator("#btnWebConsole");
  const badge = page.locator("#statusBadge");
  const card = page.locator("#statusCardMount .status-text");
  await expect(card).toHaveText("正在启动");
  await expect(badge).toContainText("正在启动");
  await expect(header).toHaveAttribute("href", "#overview");
  await expect(page.locator(".overview-web-cta")).toHaveCount(0);
  for (const [startup, text] of [["unconfirmed", "尚未确认就绪"], ["ready", "运行中"]]) {
    state.status = { ...runningStatus, startup };
    await page.evaluate(() => window.fetchStatus());
    await expect(card).toHaveText(text);
    await expect(badge).toContainText(text);
    await expect(header).toHaveAttribute("href", "/app/qwenpaw/web/");
    await expect(page.locator(".overview-web-cta")).toBeVisible();
  }
});

browserTest("overview hides stopped metrics and authorization waits for startup on the same process", async t => {
  const { page, state } = await fixture(t, { status: { ...runningStatus, running: false } });
  await page.goto(origin + prefix);
  await expect(page.locator('#btnStartService')).toBeVisible();
  await expect(page.locator('#statusCardMount .stat-grid')).toBeHidden();
  state.status = { ...runningStatus, startup: 'starting' };
  await page.evaluate(() => window.fetchStatus());
  await page.locator('[data-section="authorization"]').click();
  await expect(page.locator('#authorizedDirsStatus')).toContainText('正在启动');
  await expect(page.locator('#openBackupBtn')).toBeDisabled();
  assert.equal(state.projectReads ?? 0, 0);
  state.status.startup = 'ready';
  await page.evaluate(() => window.fetchStatus());
  await expect(page.locator('#openBackupBtn')).toBeEnabled();
  await expect(page.locator('#addAuthorizedDirBtn')).toBeEnabled();
  await page.evaluate(() => window.fetchStatus());
  assert.equal(state.projectReads, 1);
});

browserTest("panel: paused autostart explains manual recovery without disabling Start", async t => {
  const { page, state } = await fixture(t, { status: { ...runningStatus, running: false, autostartPaused: true } });
  await page.goto(origin + prefix);
  await expect(page.locator("#statusCardMount")).toContainText("请检查日志和磁盘剩余空间后手动启动");
  await expect(page.locator("#btnStartService")).toBeEnabled();
  state.status = runningStatus;
  await page.evaluate(() => window.fetchStatus());
  await expect(page.locator("#statusCardMount")).not.toContainText("已暂停自动启动");
});

browserTest("panel: recovery stays visible and blocks new lifecycle actions until cleared", async t => {
  const { page, state } = await fixture(t, { status: { ...runningStatus, running: false, install: { running: false, recovery_required: true, recovery_error: "无法核验进程身份" } } });
  await page.goto(origin + prefix);
  await expect(page.locator("#statusCardMount .status-text")).toHaveText("需要恢复");
  await expect(page.locator("#statusCardMount")).toContainText("无法核验进程身份");
  await expect(page.locator("#btnStartService")).not.toBeVisible();
  await expect(page.locator("#btnUpgradeAction")).toBeDisabled();
  state.status = { ...runningStatus, running: false };
  await page.evaluate(() => window.fetchStatus());
  await expect(page.locator("#btnStartService")).toBeVisible();
  await page.getByRole('button', {name:'检查更新', exact: true }).click();
  await expect(page.locator("#btnUpgradeAction")).toBeEnabled();
});

browserTest("panel: destructive confirmation defaults to cancel", async t => {
  const { page, state } = await fixture(t, { status: runningStatus });
  await page.goto(origin + prefix + "#version");
  await page.locator("#btnUninstallKernel").click();
  await expect(page.locator("#modalTitle")).toHaveText("仅卸载 QwenPaw 内核");
  await expect(page.locator("#modalCancelBtn")).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(page.locator("#btnUninstallKernel")).toBeFocused();
  assert.deepEqual(state.posts, []);
});

browserTest("revealed notices keep the icon beside the message", async t => {
  const { page } = await fixture(t, { viewport: desktop, versions: { success: false, message: "mirror down" } });
  await page.goto(origin + prefix + "#version");
  for (const selector of ["#kernelInstallTip", "#versionSourceStatus"]) {
    await expect(page.locator(selector)).toBeVisible();
    await expect(page.locator(selector)).toHaveCSS("display", "flex");
  }
  const tip = page.locator("#kernelInstallTip");
  const icon = await box(tip.locator("svg"));
  const text = await box(tip.locator("span").first());
  assert.ok(icon.x + icon.width <= text.x, "icon sits to the left of the message");
  assert.ok(icon.y >= text.y && icon.y < text.y + 24, "icon shares the first line of the message");
});

browserTest("downgrade warning and kernel removal keep their layouts when revealed", async t => {
  const { page } = await fixture(t, { viewport: desktop, status: runningStatus });
  await page.goto(origin + prefix + "#version");
  await expect(page.locator("#btnUninstallKernel")).toBeVisible();
  const uninstallDisplay = await page.locator("#btnUninstallKernel").evaluate(el => getComputedStyle(el).display);
  assert.equal(uninstallDisplay, await page.locator("#btnUpgradeAction").evaluate(el => getComputedStyle(el).display));
  assert.notEqual(uninstallDisplay, "block");
  await expect(page.locator("#targetVersion")).toContainText("2.0.0");
  await expect(page.locator("#downgradeWarnBar")).toBeHidden();
  await page.evaluate(() => window.pickVersion("1.9.0"));
  const downgrade = page.locator("#btnUpgradeAction");
  await expect(downgrade).toHaveText("降级至 v1.9.0");
  const settledFill = () => downgrade.evaluate(async el => {
    await Promise.all(el.getAnimations().map(animation => animation.finished));
    return getComputedStyle(el).backgroundColor;
  });
  const fill = await settledFill();
  await downgrade.hover();
  await expect(downgrade).toHaveCSS("filter", "brightness(0.94)");
  assert.equal(await settledFill(), fill);
  await expect(page.locator("#downgradeWarnBar")).toBeVisible();
  await expect(page.locator("#downgradeWarnBar")).toHaveCSS("display", "flex");
  await page.evaluate(() => window.pickVersion("2.0.0"));
  await expect(page.locator("#downgradeWarnBar")).toBeHidden();
});

browserTest("empty version responses never create selectable ghost cards or pin the selection", async t => {
  const { page, state } = await fixture(t, {
    viewport: desktop,
    versions: { success: true, latest_stable: "", versions: [] },
  });
  await page.goto(origin + prefix + "#version");
  await expect(page.locator("#targetVersion")).toBeDisabled();
  await expect(page.getByRole("option")).toHaveCount(0);
  await expect(page.locator('#versionSourceStatus')).toContainText('当前下载源没有可选版本');
  await expect(page.locator("#btnUpgradeAction")).toBeDisabled();
  await page.evaluate(() => window.pickVersion(""));
  state.versions = { success: true, latest_stable: "2.0.0", recommended_version: "2.0.0", versions: [{ version: "2.0.0", is_beta: false }] };
  await page.evaluate(() => window.checkOnlineVersions());
  await expect(page.locator("#targetVersion")).toContainText("2.0.0");
  await page.locator("#targetVersion").click();
  await expect(page.getByRole("option", {selected:true})).toContainText("2.0.0");
  await expect(page.locator("#btnUpgradeAction")).toBeEnabled();
});

browserTest("without a listed recommendation the version management install requires an explicit pick", async t => {
  const { page, state } = await fixture(t, { viewport: desktop, versions: {
    success: true, latest_stable: "9.0.0", recommended_version: "8.0.0", versions: [{ version: "9.0.0", is_beta: false }],
  } });
  await page.goto(origin + prefix + "#version");
  await expect(page.locator("#versionSourceStatus")).toContainText("当前下载源未列出本安装包带有适配补丁的版本");
  // 安装动作只在常驻的版本管理卡里；初装引导不再自带安装按钮。
  await expect(page.locator("#overviewInstallButton")).toHaveCount(0);
  await expect(page.locator("#btnUpgradeAction")).toBeDisabled();
  await pickVersion(page, "9.0.0");
  await page.locator("#btnUpgradeAction").click();
  await expect(page.locator("#customModal")).toContainText("本安装包没有此版本的适配补丁");
  assert.equal(state.posts.filter(x => x.path === "kernel/install").length, 0);
});

browserTest("a version refresh without beta removes the stale beta card", async t => {
  const { page, state } = await fixture(t, { viewport: desktop });
  await page.goto(origin + prefix + "#version");
  await page.locator("#targetVersion").click();
  await expect(page.getByRole("listbox")).toContainText("2.1.0b1");
  state.versions = { success: true, latest_stable: "2.0.0", recommended_version: "2.0.0", versions: [{ version: "2.0.0", is_beta: false }] };
  await page.evaluate(() => window.checkOnlineVersions());
  await expect(page.getByRole("listbox")).toHaveCount(0);
  await page.locator("#targetVersion").click();
  await expect(page.getByRole("listbox")).not.toContainText("2.1.0b1");
  await expect(page.getByRole("option")).toHaveCount(1);
});

browserTest("an App user opens Web in a clean full-screen overlay and returns via host back", async t => {
  const { page } = await fixture(t, { userAgent: 'Mobile FNAppType/iOS', status: runningStatus });
  await page.goto(origin + prefix + '#overview');
  await page.locator('#btnWebConsole').click();
  await expect(page.locator('#webEntryOverlay')).toBeVisible();
  await expect(page.locator('#webEntryBack')).toHaveCount(0);
  await page.goBack();
  await expect(page.locator('#webEntryOverlay')).toBeHidden();
  await expect(page.locator('#btnWebConsole')).toBeFocused();
  assert.equal(new URL(page.url()).hash, '#overview');
});

browserTest("a failed refresh keeps the last version list visible without permitting a stale install", async t => {
  const { page, state } = await fixture(t, { status: runningStatus });
  await page.goto(origin + prefix + '#version');
  await expect(page.locator('#targetVersion')).toContainText('2.0.0');
  state.versions = { success: false, message: '镜像未响应' };
  await page.getByRole('button', { name: '检查更新', exact: true }).click();
  await expect(page.locator('#versionSourceStatus')).toContainText('镜像未响应');
  await expect(page.locator('#targetVersion')).toContainText('2.0.0');
  await expect(page.locator('#btnUpgradeAction')).toBeDisabled();
});

browserTest("DSH overview keeps service and deployment cards together in four existing sections", async t => {
  for (const width of [390, 1440]) {
    const { page, state } = await fixture(t, { viewport: {width, height: 844}, status: runningStatus, uiStyle: 'fnos' });
    await page.goto(origin + prefix);
    const nav = page.getByRole("navigation", {name: "控制台分区"});
    await expect(nav.locator(".desktop-nav-label")).toHaveText(["概览", "配置", "授权与备份", "日志"]);
    await expect(nav.locator(".mobile-nav-label")).toHaveText(["概览", "配置", "授权", "日志"]);
    await expect(page.locator("#version")).toBeVisible();
    const service = await box(page.locator("#overview"));
    const version = await box(page.locator("#version"));
    const rail = await box(nav);
    if (width > 768) {
      assert.ok(rail.x + rail.width <= service.x && Math.abs(service.y - version.y) <= 1);
      assert.ok(version.x >= service.x + service.width);
      assert.ok(Math.abs(version.height - service.height) <= 1);
    } else {
      assert.equal(rail.x, 0);
      assert.equal(rail.width, width);
      assert.equal(rail.y + rail.height, 844);
      assert.ok(version.y >= service.y + service.height);
      for (const link of await nav.getByRole("link").all()) {
        const icon = await box(link.locator("svg"));
        const label = await box(link.locator(".mobile-nav-label"));
        assert.ok(icon.y + icon.height <= label.y);
      }
    }
    assert.ok(!state.requestPaths.some(({path}) => path === "kernel/versions"));
    await page.getByRole('button', {name:'检查更新', exact: true }).click();
    await expect(nav.locator('[aria-current="page"] .desktop-nav-label')).toHaveText("概览");
    await expect(page.locator("#overview")).toBeVisible();
    await expect(page.locator("#btnUpgradeAction")).toBeEnabled();
    await page.goto(origin + prefix + "#plugins");
    await expect(nav.locator('[aria-current="page"] .desktop-nav-label')).toHaveText("概览");
    await expect(page).toHaveURL(/#overview$/);
  }
});

browserTest("overview keeps the picker visible when returning from other sections", async t => {
  const { page } = await fixture(t, { viewport: desktop, status: runningStatus });
  await page.goto(origin + prefix);
  await expect(page.locator('#btnUpgradeAction')).toBeVisible();
  await page.locator('[data-section="logs"]').click();
  await expect(page.locator('#targetVersion')).toBeHidden();
  await page.goBack();
  await expect(page.locator('#targetVersion')).toBeVisible();
});

browserTest("keyboard browsing commits only after Enter and returns focus", async t => {
  const { page } = await fixture(t, { status: runningStatus });
  await page.goto(origin + prefix + '#version');
  const select = page.locator('#targetVersion');
  await expect(select).toContainText('2.0.0');
  await select.press('Enter');
  await page.keyboard.press('ArrowUp');
  await expect(page.getByRole('option').first()).toBeFocused();
  await expect(select).toContainText('2.0.0');
  await page.keyboard.press('Enter');
  await expect(select).toContainText('2.1.0b1');
  await expect(select).toBeFocused();
  await expect(page.locator('#btnUpgradeAction')).toContainText('2.1.0b1');
});

browserTest("healthy overview defers all unrelated maintenance reads on desktop and mobile", async t => {
  for (const width of [390, 1440]) {
    const {page, state} = await fixture(t, {viewport: {width, height: 900}, status: runningStatus});
    await page.goto(origin + prefix);
    await expect(page.locator("#version #valVersion")).toHaveText("2.0.0");
    await expect(page.locator("#mobileSectionNav")).toBeVisible();
    assert.deepEqual(state.liveLogQueries, []);
    await page.screenshot({path: join(screenshotDirectory, `overview-${width}.png`)});
    assert.equal(state.projectReads || 0, 0);
    assert.ok(!state.requestPaths.some(({path}) => ["kernel/versions", "mirror", "web-proxy/port"].includes(path)));
    await page.locator('[data-section="authorization"]').click();
    await expect(page.locator("#authorizedDirsList")).toContainText("尚未绑定项目目录");
    assert.equal(state.projectReads, 1);
    await page.screenshot({path: join(screenshotDirectory, `authorization-${width}.png`)});
    await page.locator('[data-section="configuration"]').click();
    await expect(page.locator("#valWebProxyPort")).toHaveText("43126");
    assert.equal(state.requestPaths.filter(({path}) => path === "web-proxy/port").length, 1);
    await page.screenshot({path: join(screenshotDirectory, `configuration-${width}.png`)});
    await page.locator('[data-section="overview"]').click();
    await page.getByRole('button', {name:'检查更新', exact: true }).click();
    await expect(page.locator("#btnUpgradeAction")).toBeEnabled();
    await page.goBack(); await page.goForward();
    await expect(page.locator("#version")).toBeVisible();
    assert.equal(state.requestPaths.filter(({path}) => path === "kernel/versions").length, 1);
  }
});

browserTest("overview attaches to an existing install without fetching versions or posting an install", async t => {
  const {page, state} = await fixture(t, {
    status: {success: true, installed: false, running: false, install: {running: true}},
    install: {success: true, upgrading: true, seq: 7, instance: "other-device", phase: "installing"},
  });
  await page.goto(origin + prefix);
  await expect(page.locator("#overviewInstaller")).toBeHidden();
  await page.locator("#overviewRunningInstall").click();
  await expect(page.locator("#upgradeModal")).toHaveClass(/active/);
  await expect.poll(() => state.logQueries).toContainEqual({seq: "7", instance: "other-device"});
  assert.equal(state.posts.length, 0);
  assert.ok(!state.requestPaths.some(({path}) => path === "kernel/versions"));
});

browserTest("mobile install dialog separates task state from recent diagnostic output", async t => {
  const { page } = await fixture(t, {
    viewport: { width: 390, height: 844 },
    status: { success: true, installed: true, running: true, install: { running: true } },
    install: { success: true, upgrading: true, running: true, seq: 7, instance: "other-device", phase: "starting" },
    installLogs: ["+ zstandard==0.25.0"],
  });
  await page.goto(origin + prefix);
  await page.locator("#overviewRunningInstall").click();
  await expect(page.locator("#upgradeModal")).toHaveClass(/active/);
  await expect(page.locator("#upTitle")).toHaveText("QwenPaw 安装任务");
  await expect(page.locator("#upSubTitle")).toContainText("关闭页面不会取消安装");
  await expect(page.locator("#upLogContext")).toContainText("阶段以任务状态为准");
  await expect(page.locator('#upSteps [data-step="starting"]')).toHaveAttribute("aria-current", "step");
  await expect(page.locator('#upSteps [data-step="downloading"]')).toHaveAttribute("data-status", "done");
  await expect(page.locator('#upSteps [data-step="installing"]')).toHaveAttribute("data-status", "done");
  const completedMark = await page.locator('#upSteps [data-step="downloading"] .step-mark').evaluate(element => getComputedStyle(element, "::before").content);
  assert.ok(completedMark.includes("✓"), "completed steps need a non-color cue");
  // 底部抽屉有入场动画：量位置前先等它结束。
  await page.locator("#upgradeModal .mx-dialog__panel").evaluate(element => Promise.all(element.getAnimations().map(animation => animation.finished)));
  const terminal = await box(page.locator("#upTerminal"));
  const modal = await box(page.locator("#upgradeModal .mx-dialog__panel"));
  assert.ok(terminal.height <= 220, `terminal height ${terminal.height}`);
  assert.ok(modal.y >= 0 && modal.y + modal.height <= 844, `modal bounds ${JSON.stringify(modal)}`);
  await page.screenshot({ path: join(screenshotDirectory, "install-dialog-mobile-390.png") });
});

async function assertInstallLogContrast(terminal) {
  const samples = await terminal.evaluate(element => {
    const channels = color => color.match(/[\d.]+/g).map(Number);
    const luminance = rgb => {
      const linear = rgb.map(channel => {
        const value = channel / 255;
        return value <= 0.04045 ? value / 12.92 : ((value + 0.055) / 1.055) ** 2.4;
      });
      return linear[0] * 0.2126 + linear[1] * 0.7152 + linear[2] * 0.0722;
    };
    const background = channels(getComputedStyle(element).backgroundColor);
    const backgroundLuminance = luminance(background.slice(0, 3));
    return [...element.querySelectorAll('.log-info, .log-warn, .log-error, .log-success, .log-empty')].map(line => {
      const color = getComputedStyle(line).color;
      const foreground = channels(color);
      const alpha = foreground[3] ?? 1;
      const blended = foreground.slice(0, 3).map((channel, index) => channel * alpha + background[index] * (1 - alpha));
      const foregroundLuminance = luminance(blended);
      const contrast = (Math.max(foregroundLuminance, backgroundLuminance) + 0.05)
        / (Math.min(foregroundLuminance, backgroundLuminance) + 0.05);
      return { kind: line.className, color, contrast };
    });
  });
  assert.ok(samples.length > 0, 'install terminal must render diagnostic text');
  for (const sample of samples) {
    assert.ok(sample.contrast >= 4.5, `${sample.kind} ${sample.color} contrast ${sample.contrast.toFixed(2)} must be at least 4.5`);
  }
  return samples;
}

for (const theme of ['light', 'dark']) {
  for (const uiStyle of ['fnos', 'miuix']) {
    browserTest(`install log contrast stays readable in ${theme} ${uiStyle}`, async t => {
      const { page, state } = await fixture(t, {
        installLogs: [],
        initScript: ({ theme, uiStyle }) => {
          localStorage.setItem('qwenpaw_theme_v2', theme);
          localStorage.setItem('qwenpaw_ui_style_v1', uiStyle);
        },
        initScriptArgs: { theme, uiStyle },
      });
      await page.goto(origin + prefix);
      await expect(page.locator('html')).toHaveAttribute('data-theme', theme);
      await expect(page.locator('html')).toHaveAttribute('data-ui-style', uiStyle);
      await openInstall(page);
      const terminal = page.locator('#upTerminal');
      await expect(terminal.locator('.log-empty')).toContainText('正在安装内核');
      await assertInstallLogContrast(terminal);
      state.installLogs = ['Downloaded onnxruntime', 'WARN retrying download', 'ERROR download failed', 'Successfully installed qwenpaw'];
      await pollNow(page, state);
      await expect(terminal.locator('.log-success')).toHaveText('Successfully installed qwenpaw');
      const samples = await assertInstallLogContrast(terminal);
      assert.deepEqual(samples.map(sample => sample.kind), ['log-info', 'log-warn', 'log-error', 'log-success']);
      assert.equal(new Set(samples.map(sample => sample.color)).size, 4, 'log levels must remain distinguishable');
      assert.equal(await terminal.evaluate(element => getComputedStyle(element).colorScheme), 'dark');
      await page.screenshot({ path: join(screenshotDirectory, `install-log-${theme}-${uiStyle}.png`) });
      await page.locator('#btnUpMinimize').click();
      await page.locator('[data-section="logs"]:visible').click();
      await expect(page.locator('#logTerminal')).toContainText('原始服务日志');
      const palette = await page.locator('#logTerminal .log-info').evaluate(element => ({
        local: getComputedStyle(element).getPropertyValue('--log-info').trim(),
        theme: getComputedStyle(document.documentElement).getPropertyValue('--log-info').trim(),
      }));
      assert.equal(palette.local, palette.theme, 'service logs must follow the page theme');
    });
  }
}

browserTest("mobile running overview presents a labelled conversation action and compact metrics", async t => {
  const { page } = await fixture(t, { viewport: { width: 360, height: 800 }, status: runningStatus });
  await page.goto(origin + prefix);
  const headerEntry = page.locator("#btnWebConsole");
  const entry = page.getByRole("link", { name: "进入 Web 对话" });
  await expect(entry).toHaveCount(1);
  await expect(entry).toBeVisible();
  await expect(headerEntry.locator("#webConsoleText")).toHaveText("进入 Web 对话");
  await expect(headerEntry.locator("#webConsoleMobileText")).toHaveText("对话");
  await expect(headerEntry.locator("#webConsoleMobileText")).toBeVisible();
  await expect(headerEntry).toHaveAttribute("aria-label", "进入 Web 对话");
  const header = await box(page.locator("header"));
  assert.ok(header.height <= 90, `header height ${header.height}`);
  assert.equal(await page.locator("header").evaluate(element => getComputedStyle(element).position), "static");
  assert.equal(await page.locator("#mobileSectionNav").evaluate(element => getComputedStyle(element).position), "fixed");
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), true);
  await expect(page.locator("#overviewTitle")).toHaveText("QwenPaw");
  await expect(page.locator("#versionTitle")).toHaveText("部署版本");
  await expect(page.locator("#statusCardMount .stat")).toHaveCount(4);
  await expect(page.locator("#statusCardMount .stat-label")).toHaveText(["CPU 使用率", "内存占用", "进程 PID", "运行时间"]);
  await expect(page.locator(".overview-details")).toBeHidden();
  await expect(page.locator(".overview-log-preview")).toHaveCount(0);
  const stop = await box(page.locator("#btnStopService"));
  const restart = await box(page.locator("#btnRestartService"));
  assert.ok(Math.abs(stop.y - restart.y) <= 1, "stop and restart share the primary action row");
  const title = await page.locator(".brand-info h1").evaluate(element => ({
    scroll: element.scrollWidth,
    client: element.clientWidth,
  }));
  assert.ok(title.scroll <= title.client, `brand title overflows its container: ${title.scroll}/${title.client}`);
  const popupPromise = page.waitForEvent("popup");
  const requestPromise = page.context().waitForEvent("request", {
    predicate: request => request.url() === `${origin}/app/qwenpaw/web/`,
  });
  await entry.click();
  const [popup, request] = await Promise.all([popupPromise, requestPromise]);
  assert.ok(popup);
  assert.equal(request.url(), `${origin}/app/qwenpaw/web/`);
  await popup.close();
});

browserTest("install steps follow only the owned task and mark where it stopped", async t => {
  const { page, state } = await fixture(t);
  await page.goto(origin + prefix);
  await openInstall(page);
  const step = name => page.locator(`#upSteps [data-step="${name}"]`);
  await expect(step("installing")).toHaveAttribute("aria-current", "step");
  await expect(step("downloading")).toHaveAttribute("data-status", "done");
  await expect(step("starting")).toHaveAttribute("data-status", "pending");
  await expect(page.locator("#btnUpMinimize")).toBeFocused();
  await page.keyboard.press("Tab");
  await expect(page.locator("#btnUpMinimize")).toBeFocused();

  state.install = { ...state.install, phase: "starting" };
  await pollNow(page, state);
  await expect(step("starting")).toHaveAttribute("aria-current", "step");
  await expect(step("installing")).toHaveAttribute("data-status", "done");

  state.install = { ...state.install, upgrading: false, running: false, phase: "failed" };
  await pollNow(page, state);
  await expect(page.locator("#upTitle")).toContainText("遇到问题");
  await expect(page.locator('#upDoneIcon path')).toHaveAttribute('d', 'M6 6l12 12M6 18L18 6');
  await expect(page.locator('#upSubTitle')).toContainText('查看日志');
  await expect(step("starting")).toHaveAttribute("data-status", "failed");
  await expect(step("installing")).toHaveAttribute("data-status", "done");
});

browserTest('stop waits for confirmation from the service, prevents duplicate clicks and refreshes immediately', async t => {
  let release;
  const { page, state } = await fixture(t, { status: runningStatus, initScript: installStatusEventHost,
    controlHeld: new Promise(resolve => { release = resolve; }) });
  await page.goto(origin + prefix);
  const stop = page.locator('#btnStopService');
  await stop.click();
  await page.locator('#modalConfirmBtn').click();
  try {
    await expect(stop).toBeDisabled();
    await expect(page.locator('#statusCheckedAt')).toContainText('正在停止服务');
    await expect(page.locator('#statusCardMount .status-text')).toHaveText('运行中');
    await stop.evaluate(el => el.click());
    assert.deepEqual(state.posts.map(p => p.path), ['stop']);
    state.status = { ...runningStatus, running: false, pid: '0', startAt: 0 };
  } finally { release(); }
  await expect(page.locator('#btnStartService')).toBeEnabled({ timeout: 1000 });
  await expect(page.locator('#statusCardMount .status-text')).toHaveText('已停止', { timeout: 1000 });
});

browserTest("overview keeps metric positions while connecting and expands the snapshot without a request", async t => {
  let release;
  const { page, state } = await fixture(t, {
    viewport: { width: 390, height: 844 }, status: runningStatus, initScript: installStatusEventHost,
    statusHeld: new Promise(resolve => { release = resolve; }),
  });
  await page.goto(origin + prefix);
  const metrics = page.locator("#statusCardMount .stat");
  const positions = () => metrics.evaluateAll(items => items.map(item => [item.offsetLeft, item.offsetTop]));
  let initial;
  try {
    await expect(metrics.locator(".stat-value")).toHaveText(["—", "—", "—", "—"]);
    await expect(page.locator(".service-details")).toBeHidden();
    initial = await positions();
  } finally { release(); }
  await expect(page.locator("#overviewPid")).toHaveText("421");
  assert.deepEqual(await positions(), initial);
  const summary = page.locator(".service-details summary");
  const requests = state.requestPaths.slice();
  await summary.focus();
  await page.keyboard.press("Enter");
  await expect(page.locator(".overview-details")).toBeVisible();
  await expect(page.locator(".overview-details dd")).toHaveText(["2.0.0", "18088", "已开启（需要密码）"]);
  await page.keyboard.press("Space");
  await expect(page.locator(".overview-details")).toBeHidden();
  assert.deepEqual(state.requestPaths, requests);
});

browserTest("running uptime ticks locally without another status request", async t => {
  const { page, state } = await fixture(t, {
    status: { ...runningStatus, startAt: Math.floor(Date.now() / 1000) - 3665 },
    initScript: installStatusEventHost,
  });
  await page.goto(origin + prefix);
  const uptime = page.locator("#statusUptime");
  await expect(uptime).toBeVisible();
  const metric = page.locator('#statusCardMount .stat').filter({hasText:'运行时间'}).locator('.stat-value');
  const initial = await metric.innerText();
  const requests = state.statusRequests;
  await expect.poll(() => metric.innerText(), { timeout: 3000 }).not.toBe(initial);
  assert.equal(await uptime.evaluate(el => el.title === `已运行 ${el.innerText}`), true);
  assert.equal(state.statusRequests, requests, "local ticking must not add a network request");
});

browserTest("leaving overview pauses uptime and returning restarts one timer", async t => {
  const { page } = await fixture(t, {
    status: runningStatus,
    initScript: () => {
      window.uptimeTimers = new Set();
      const create = window.setInterval;
      const clear = window.clearInterval;
      window.setInterval = (...args) => {
        const id = create(...args);
        if (args[1] === 1000) window.uptimeTimers.add(id);
        return id;
      };
      window.clearInterval = id => {
        window.uptimeTimers.delete(id);
        clear(id);
      };
    },
  });
  await page.goto(origin + prefix);
  await expect.poll(() => page.evaluate(() => window.uptimeTimers.size)).toBe(1);
  await page.locator('#mobileSectionNav [data-section="configuration"]').click();
  await expect.poll(() => page.evaluate(() => window.uptimeTimers.size)).toBe(0);
  await page.locator('#mobileSectionNav [data-section="overview"]').click();
  await expect.poll(() => page.evaluate(() => window.uptimeTimers.size)).toBe(1);
});

browserTest("mobile log terminal fills the page and preserves manual scrolling", async t => {
  const { page, state } = await fixture(t, {
    viewport: { width: 390, height: 844 },
    logs: Array.from({ length: 160 }, (_, index) => `日志 ${index + 1}`),
    uiStyle: 'fnos',
  });
  await page.goto(origin + prefix);
  await page.locator('#mobileSectionNav [data-section="logs"]').click();
  const terminal = page.locator("#logTerminal");
  await expect(terminal).toContainText("日志 160");
  await expect(page.locator(".terminal-footer")).toHaveCount(0);
  await expect(page.locator('#logTools')).not.toHaveAttribute('open', '');
  await expect(page.locator('#exportLogsBtn')).toBeVisible();
  await expect(page.locator('#autoScrollCheck')).toBeVisible();
  await expect(terminal).toHaveCSS('background-color', 'rgb(252, 251, 248)');
  const metrics = await terminal.evaluate(element => ({
    client: element.clientHeight,
    scroll: element.scrollHeight,
    top: element.scrollTop,
  }));
  assert.ok(metrics.client > 420, `terminal should use the available mobile space, got ${metrics.client}px`);
  assert.ok(metrics.scroll > metrics.client, "all log lines share one scrolling window");
  assert.ok(metrics.top + metrics.client >= metrics.scroll - 2, `latest logs start in view: ${JSON.stringify(metrics)}`);
  await openLogTools(page);
  await expect(page.getByLabel("关键字筛选")).toHaveAttribute("name", "log-query");
  const targetHeights = await page.locator(".terminal-controls .btn-sm, .log-level-btn, .log-search-input").evaluateAll(elements => elements.map(element => element.getBoundingClientRect().height));
  assert.ok(targetHeights.every(height => height + 0.01 >= 44), `mobile controls need 44px targets: ${targetHeights}`);

  await terminal.evaluate(element => { element.scrollTop = 0; });
  state.logs = [...state.logs, "日志 161"];
  await page.evaluate(() => window.fetchLogs());
  await expect(terminal).toContainText("日志 161");
  assert.equal(await terminal.evaluate(element => element.scrollTop), 0, "reading older logs must not jump to the bottom");
  await page.locator('#logTools summary').click();
  await page.screenshot({ path: join(screenshotDirectory, "qwenpaw-mobile-log-final.png"), fullPage: true });
});

browserTest("unchanged log windows preserve DOM nodes, selection and manual scroll without mutations", async t => {
  const logs = Array.from({ length: 160 }, (_, index) => index % 2 ? `日志 ${index + 1}` : { message: `日志 ${index + 1}` });
  const { page, state } = await fixture(t, { viewport: desktop, logs });
  await page.goto(origin + prefix + "#logs");
  const terminal = page.locator("#logTerminal");
  await expect(terminal).toContainText("日志 160");
  await terminal.evaluate(element => {
    element.scrollTop = 0;
    const firstLine = element.querySelector(".log-chunk > div");
    window.originalLogNode = firstLine;
    const selection = window.getSelection();
    const range = document.createRange();
    range.selectNodeContents(firstLine);
    selection.removeAllRanges();
    selection.addRange(range);
    window.logMutations = [];
    window.logObserver = new MutationObserver(records => window.logMutations.push(...records.map(record => record.type)));
    window.logObserver.observe(element, { subtree: true, childList: true, characterData: true });
  });
  state.logs = structuredClone(logs.slice(-100));
  await page.evaluate(async () => { for (let index = 0; index < 3; index++) await window.fetchLogs(); });
  const unchanged = await terminal.evaluate(element => ({
    sameNode: element.querySelector(".log-chunk > div") === window.originalLogNode,
    selection: window.getSelection().toString(), top: element.scrollTop,
    mutations: window.logMutations,
  }));
  assert.equal(unchanged.sameNode, true);
  assert.equal(unchanged.selection, "日志 1");
  assert.equal(unchanged.top, 0);
  assert.deepEqual(unchanged.mutations, []);
  assert.deepEqual(state.liveLogQueries, [2000, 100, 100, 100]);

  state.logs = [...logs.slice(-99), { message: "日志 161" }];
  await page.evaluate(() => window.fetchLogs());
  await expect(terminal).toContainText("日志 161");
  assert.equal(await terminal.evaluate(element => element.scrollTop), 0);
  await terminal.evaluate(element => { element.scrollTop = element.scrollHeight; });
  state.logs = [...logs.slice(-98), { message: "日志 161" }, "日志 162"];
  await page.evaluate(() => window.fetchLogs());
  await expect(terminal).toContainText("日志 162");
  assert.equal(await terminal.evaluate(element => element.scrollHeight - element.clientHeight - element.scrollTop <= 2), true);
});

browserTest("log windows remain bounded and rotation replaces unrelated history", async t => {
  const logs = Array.from({ length: 2000 }, (_, index) => `行 ${index + 1}`);
  const { page, state } = await fixture(t, { viewport: desktop, logs });
  await page.goto(origin + prefix + "#logs");
  const terminal = page.locator("#logTerminal");
  await expect(terminal.locator(".log-chunk > div")).toHaveCount(2000);
  state.logs = [...logs.slice(-99), "行 2001"];
  await page.evaluate(() => window.fetchLogs());
  await expect(terminal.locator(".log-chunk > div")).toHaveCount(2000);
  await expect(terminal.locator(".log-chunk > div").first()).toHaveText("行 2");
  await expect(terminal.locator(".log-chunk > div").last()).toHaveText("行 2001");
  state.logs = ["轮转后的日志"];
  await page.evaluate(() => window.fetchLogs());
  await expect(terminal.locator(".log-chunk > div")).toHaveCount(1);
  await expect(terminal).toHaveText("轮转后的日志");
  state.logs = [];
  await page.evaluate(() => window.fetchLogs());
  await expect(terminal.locator('.log-chunk > div')).toHaveCount(0);
  await openLogTools(page);
  await expect(page.locator('#copyLogsBtn')).toBeDisabled();
  state.logs = ['新文件第一行'];
  await page.evaluate(() => window.fetchLogs());
  await expect(terminal).toHaveText('新文件第一行');
  assert.equal(state.liveLogQueries.at(-1), 2000);
});

browserTest("a full disjoint log tail refetches the complete window before dropping history", async t => {
  const logs = Array.from({ length: 2000 }, (_, index) => `行 ${index + 1}`);
  const { page, state } = await fixture(t, { viewport: desktop, logs });
  await page.goto(origin + prefix + "#logs");
  const terminal = page.locator("#logTerminal");
  await expect(terminal.locator(".log-chunk > div")).toHaveCount(2000);
  state.logs = Array.from({ length: 2101 }, (_, index) => `行 ${index + 1}`);
  await page.evaluate(() => window.fetchLogs());
  await expect(terminal.locator(".log-chunk > div")).toHaveCount(2000);
  await expect(terminal.locator(".log-chunk > div").first()).toHaveText("行 102");
  await expect(terminal.locator(".log-chunk > div").last()).toHaveText("行 2101");
  assert.deepEqual(state.liveLogQueries, [2000, 100, 2000]);
});

browserTest("full log rotation preserves unchanged middle chunk DOM nodes", async t => {
  const logs = Array.from({ length: 2000 }, (_, index) => `行 ${index + 1}`);
  const { page, state } = await fixture(t, { viewport: desktop, logs });
  await page.goto(origin + prefix + "#logs");
  const terminal = page.locator("#logTerminal");
  await expect(terminal.locator(".log-chunk > div")).toHaveCount(2000);
  await terminal.evaluate(element => {
    window.stableLogChunk = element.querySelectorAll(".log-chunk")[20];
    window.logChunkMutations = [];
    window.logChunkObserver = new MutationObserver(records => {
      window.logChunkMutations.push(...records.map(record => record.type));
    });
    window.logChunkObserver.observe(window.stableLogChunk, { subtree: true, childList: true, characterData: true });
  });
  state.logs = [...logs.slice(-99), "行 2001"];
  await page.evaluate(() => window.fetchLogs());
  await expect(terminal.locator(".log-chunk > div")).toHaveCount(2000);
  const preserved = await terminal.evaluate(element => ({
    mutations: window.logChunkMutations,
    first: window.stableLogChunk.firstElementChild.textContent,
    last: window.stableLogChunk.lastElementChild.textContent,
  }));
  assert.deepEqual(preserved, { mutations: [], first: "行 1001", last: "行 1050" });
});

browserTest("offscreen log chunks skip rendering work without discarding history", async t => {
  const logs = Array.from({ length: 2000 }, (_, index) => `行 ${index + 1}`);
  const { page } = await fixture(t, { viewport: desktop, logs });
  await page.goto(origin + prefix + "#logs");
  const terminal = page.locator("#logTerminal");
  await expect(terminal.locator(".log-chunk")).toHaveCount(40);
  await expect(terminal.locator(".log-chunk > div")).toHaveCount(2000);
  await expect(terminal.locator(".log-chunk > div").last()).toHaveText("行 2000");
  const rendering = await terminal.locator(".log-chunk").first().evaluate(element => {
    const style = getComputedStyle(element);
    return { contentVisibility: style.contentVisibility, intrinsicSize: style.containIntrinsicSize };
  });
  assert.equal(rendering.contentVisibility, "auto");
  assert.match(rendering.intrinsicSize, /auto/);
  await expect(terminal.locator('.log-chunk').last()).toHaveCSS('content-visibility', 'visible');
});

browserTest("log clear discards held pre-clear responses, preserves failed clears and fetches a fresh window", async t => {
  const { page, state } = await fixture(t, { viewport: desktop });
  await page.goto(origin + prefix + "#logs");
  const terminal = page.locator("#logTerminal");
  await expect(terminal).toContainText("原始服务日志");
  state.clearStatus = 503;
  await page.evaluate(() => { window.pendingClear = window.clearTerminalLogs(); });
  await page.locator("#modalConfirmBtn").click();
  await page.evaluate(() => window.pendingClear);
  await expect(terminal).toContainText("原始服务日志");
  await expect(page.locator("#toast")).toContainText("删除日志失败");
  state.clearStatus = 200;
  let release;
  state.logs = ["清空前的慢响应"];
  state.logsHeld = new Promise(resolve => { release = resolve; });
  t.after(() => release());
  const requests = state.liveLogQueries.length;
  await page.evaluate(() => { window.pendingLogs = window.fetchLogs(); });
  await expect.poll(() => state.liveLogQueries.length).toBe(requests + 1);
  await page.evaluate(() => { window.pendingClear = window.clearTerminalLogs(); });
  await page.locator("#modalConfirmBtn").click();
  await page.evaluate(() => window.pendingClear);
  await expect(terminal).toContainText("当前无日志输出");
  release();
  state.logsHeld = null;
  await page.evaluate(() => window.pendingLogs);
  await expect(terminal).not.toContainText("清空前的慢响应");
  await expect(page.locator("#overviewLogPreview")).toHaveCount(0);
  state.logs = ["清空后的新日志"];
  await page.evaluate(() => window.fetchLogs());
  await expect(terminal).toHaveText("清空后的新日志");
  assert.equal(state.liveLogQueries.at(-1), 2000);
});

browserTest("slow log polling coalesces ticks and foreground recovery without parallel reads", async t => {
  const { page, state } = await fixture(t, { viewport: desktop, initScript: installStatusEventHost });
  await page.goto(origin + prefix + "#logs");
  await expect(page.locator("#logTerminal")).toContainText("原始服务日志");
  let release;
  state.logsHeld = new Promise(resolve => { release = resolve; });
  t.after(() => release());
  const requests = state.liveLogQueries.length;
  await page.evaluate(() => { for (let index = 0; index < 20; index++) window.fireInterval(15000); });
  await expect.poll(() => state.liveLogQueries.length).toBe(requests + 1);
  await page.evaluate(() => {
    window.setTestHidden(true);
    window.setTestHidden(false);
    for (let index = 0; index < 20; index++) window.fireInterval(15000);
  });
  assert.equal(state.liveLogQueries.length, requests + 1);
  state.logs = ["恢复后新日志"];
  state.logsHeld = null;
  release();
  await expect(page.locator("#logTerminal")).toHaveText("恢复后新日志");
  assert.equal(state.liveLogQueries.length, requests + 2, "all pending ticks collapse to one follow-up read");
});

browserTest("log export downloads the complete visible history window", async t => {
  const { page } = await fixture(t, {
    viewport: { width: 390, height: 844 },
    logs: Array.from({ length: 160 }, (_, index) => `导出日志 ${index + 1}`),
  });
  await page.goto(origin + prefix);
  await page.locator('#mobileSectionNav [data-section="logs"]').click();
  const pending = page.waitForEvent("download");
  await page.locator("#exportLogsBtn").click();
  const download = await pending;
  assert.match(download.suggestedFilename(), /^qwenpaw-.*\.log$/);
  const content = await readFile(await download.path(), "utf8");
  assert.match(content, /导出日志 1/);
  assert.match(content, /导出日志 160/);
});

browserTest("long logs scroll inside a bounded terminal that follows the newest line", async t => {
  const { page } = await fixture(t, { viewport: desktop, logs: Array.from({ length: 100 }, (_, index) => `日志 ${index + 1}`) });
  await page.goto(origin + prefix + "#logs");
  const terminal = page.locator("#logTerminal");
  await expect(terminal).toContainText("日志 100");
  const metrics = await terminal.evaluate(el => ({ client: el.clientHeight, scroll: el.scrollHeight, top: el.scrollTop }));
  assert.ok(metrics.client >= 320 && metrics.client <= 640, `terminal height ${metrics.client}`);
  assert.ok(metrics.scroll > metrics.client, "older lines stay reachable by scrolling");
  assert.ok(metrics.top + metrics.client >= metrics.scroll - 2, "terminal follows the newest line");
  assert.ok((await box(page.locator("#logs"))).height < desktop.height, "log card fits within one viewport");
});

browserTest("desktop secondary controls keep comfortable pointer targets", async t => {
  const { page } = await fixture(t, { viewport: desktop });
  await page.goto(origin + prefix);
  for (const name of ["修改端口", "修改反代端口", "检查更新"]) {
    await page.goto(origin + prefix + (name === "检查更新" ? "#version" : "#configuration"));
    const bounds = await box(page.getByRole("button", { name, exact: true }));
    assert.ok(bounds.height >= 28, `${name} height ${bounds.height}`);
  }
  const archive = await box(page.locator("#targetVersion"));
  assert.ok(archive.height >= 28 && archive.width >= 64, `archive toggle ${archive.width}x${archive.height}`);
  for (const selector of ["#webProxyPublic", "#autoScrollCheck", "#autoRefreshCheck"]) {
    await page.goto(origin + prefix + (selector === "#webProxyPublic" ? "#configuration" : "#logs"));
    if (selector === "#autoRefreshCheck") await openLogTools(page);
    const bounds = await box(page.locator(selector));
    assert.ok(bounds.width >= 16 && bounds.height >= 16, `${selector} ${bounds.width}x${bounds.height}`);
  }
});

browserTest("theme toggle flips light/dark directly while settings selector restores system mode", async t => {
  const { page } = await fixture(t, { initScript: () => localStorage.setItem("qwenpaw_theme_v2", "dark") });
  await page.emulateMedia({ colorScheme: "light" });
  await page.goto(origin + prefix + "#configuration");
  const toggle = page.locator("#themeToggleBtn");
  await expect(toggle).toHaveAttribute("aria-label", "夜晚模式，切换到白天模式");
  await expect(page.locator("#themeText")).toHaveText("夜晚");
  await toggle.click();
  await expect(page.locator("html")).toHaveAttribute("data-theme", "light");
  await expect(page.locator("html")).toHaveAttribute("data-theme-mode", "light");
  await expect(page.locator("#themeText")).toHaveText("白天");
  await expect(page.locator("#themeIconSun")).toBeVisible();
  await expect(toggle).toHaveAttribute("aria-label", "白天模式，切换到夜晚模式");
  await toggle.click();
  await expect(page.locator("html")).toHaveAttribute("data-theme", "dark");
  await expect(page.locator("html")).toHaveAttribute("data-theme-mode", "dark");
  await expect(page.locator("#themeText")).toHaveText("夜晚");
  await expect(page.locator("#themeIconMoon")).toBeVisible();

  await page.locator('#themeModeGroup [data-theme-option="system"]').click();
  await expect(page.locator("html")).toHaveAttribute("data-theme-mode", "system");
  await expect(page.locator("html")).toHaveAttribute("data-theme", "light");
  await expect(page.locator("#themeText")).toHaveText("白天");
  await expect(page.locator("#themeIconSun")).toBeVisible();
  assert.equal(await page.evaluate(() => localStorage.getItem("qwenpaw_theme_v2")), null);
  await page.emulateMedia({ colorScheme: "dark" });
  await expect(page.locator("html")).toHaveAttribute("data-theme", "dark");
  await expect(page.locator("#themeText")).toHaveText("夜晚");
  await expect(toggle).toHaveAttribute("aria-label", "夜晚模式，切换到白天模式");
});

browserTest("theme: unavailable matchMedia does not prevent the dashboard mounting", async t => {
  const { page } = await fixture(t, { status: runningStatus, initScript: () => { delete window.matchMedia; } });
  await page.goto(origin + prefix);
  await expect(page.locator('#statusBadge')).toContainText('运行中');
  await page.locator('#themeToggleBtn').click();
  await expect(page.locator('html')).toHaveAttribute('data-theme', 'dark');
  await expect(page.locator('#themeIconMoon')).toBeVisible();
});

browserTest("theme: a manual choice survives system changes when storage is blocked", async t => {
  const { page } = await fixture(t, { initScript: () => {
    Object.defineProperty(window, 'localStorage', { get() { throw new DOMException('Blocked', 'SecurityError'); } });
    window.systemThemeEvents = 0;
    window.matchMedia('(prefers-color-scheme: dark)').addEventListener('change', () => window.systemThemeEvents++);
  } });
  await page.emulateMedia({colorScheme:'light'});
  await page.goto(origin + prefix);
  await page.locator('#themeToggleBtn').click();
  await expect(page.locator('#themeText')).toHaveText('夜晚');
  await page.emulateMedia({colorScheme:'dark'});
  await page.waitForFunction(() => window.systemThemeEvents === 1);
  await page.emulateMedia({colorScheme:'light'});
  await page.waitForFunction(() => window.systemThemeEvents === 2);
  await expect(page.locator('html')).toHaveAttribute('data-theme', 'dark');
  await expect(page.locator('#themeToggleBtn')).toHaveAccessibleName('夜晚模式，切换到白天模式');
});

browserTest("theme: changing or clearing the preference in another tab updates the open panel", async t => {
  const { page } = await fixture(t);
  await page.emulateMedia({ colorScheme: 'light' });
  await page.goto(origin + prefix);
  await expect(page.locator('#themeIconSun')).toBeVisible();
  await expect(page.locator('html')).toHaveAttribute('data-theme-mode', 'system');
  const other = await page.context().newPage();
  await other.route(origin + prefix, route => route.fulfill({ contentType: 'text/html', body: '<title>Settings</title>' }));
  await other.goto(origin + prefix);
  await other.evaluate(() => localStorage.setItem('qwenpaw_theme_v2', 'dark'));
  await expect(page.locator('#themeIconMoon')).toBeVisible();
  await expect(page.locator('html')).toHaveAttribute('data-theme', 'dark');
  await other.evaluate(() => localStorage.removeItem('qwenpaw_theme_v2'));
  await expect(page.locator('#themeIconSun')).toBeVisible();
  await expect(page.locator('html')).toHaveAttribute('data-theme', 'light');
  await expect(page.locator('html')).toHaveAttribute('data-theme-mode', 'system');
  await page.emulateMedia({ colorScheme: 'dark' });
  await expect(page.locator('#themeIconMoon')).toBeVisible();
  await expect(page.locator('html')).toHaveAttribute('data-theme', 'dark');
  assert.equal(await page.evaluate(() => localStorage.getItem('qwenpaw_theme_v2')), null);
});

browserTest("theme: uiStyle switches between fnOS native and Miuix across light/dark and syncs across tabs", async t => {
  const { page } = await fixture(t, { status: runningStatus, uiStyle: 'fnos' });
  await page.emulateMedia({ colorScheme: 'light' });
  await page.goto(origin + prefix + '#configuration');
  await expect(page.locator('html')).toHaveAttribute('data-ui-style', 'fnos');
  await expect(page.locator('meta[name="theme-color"]')).toHaveAttribute('content', '#f5f6f8');
  await expect(page.locator('#uiStyleGroup [data-ui-style-option="fnos"]')).toHaveAttribute('aria-pressed', 'true');
  await expect(page.locator('#uiStyleGroup [data-ui-style-option="fnos"]')).toHaveText('飞牛');

  await page.locator('#uiStyleGroup [data-ui-style-option="miuix"]').click();
  await expect(page.locator('html')).toHaveAttribute('data-ui-style', 'miuix');
  await expect(page.locator('#uiStyleGroup [data-ui-style-option="miuix"]')).toHaveAttribute('aria-pressed', 'true');
  await expect(page.locator('meta[name="theme-color"]')).toHaveAttribute('content', '#f5f5f5');
  assert.equal(await page.evaluate(() => localStorage.getItem('qwenpaw_ui_style_v1')), 'miuix');

  await page.locator('#themeToggleBtn').click();
  await expect(page.locator('html')).toHaveAttribute('data-theme', 'dark');
  await expect(page.locator('html')).toHaveAttribute('data-ui-style', 'miuix');
  await expect(page.locator('meta[name="theme-color"]')).toHaveAttribute('content', '#121212');

  const other = await page.context().newPage();
  await other.route(origin + prefix, route => route.fulfill({ contentType: 'text/html', body: '<title>Sync</title>' }));
  await other.goto(origin + prefix);
  await other.evaluate(() => localStorage.removeItem('qwenpaw_ui_style_v1'));
  // 删掉存储键后回落到默认风格，共享层收敛后默认是 Miuix。
  // 此时页面已切到深色，Miuix 深色的主题色是 #121212。
  await expect(page.locator('html')).toHaveAttribute('data-ui-style', 'miuix');
  await expect(page.locator('meta[name="theme-color"]')).toHaveAttribute('content', '#121212');

  for (const style of ['miuix', 'fnos']) {
    await other.evaluate(s => localStorage.setItem('qwenpaw_ui_style_v1', s), style);
    for (const mode of ['light', 'dark']) {
      await other.evaluate(m => localStorage.setItem('qwenpaw_theme_v2', m), mode);
      await expect(page.locator('html')).toHaveAttribute('data-ui-style', style);
      await expect(page.locator('html')).toHaveAttribute('data-theme', mode);
      await expect.poll(() => page.evaluate(() => ({
        meta: document.querySelector('meta[name="theme-color"]')?.getAttribute('content')?.toLowerCase(),
        bg: getComputedStyle(document.documentElement).getPropertyValue('--bg').trim().toLowerCase(),
      }))).toEqual({ meta: style === 'miuix' ? (mode === 'dark' ? '#121212' : '#f5f5f5') : (mode === 'dark' ? '#141518' : '#f5f6f8'), bg: style === 'miuix' ? (mode === 'dark' ? '#121212' : '#f5f5f5') : (mode === 'dark' ? '#141518' : '#f5f6f8') });
    }
  }
});

browserTest("i18n: follows browser English locale, toggles languages live, and syncs across tabs", async t => {
  const { page } = await fixture(t, { locale: "en-US", status: runningStatus });
  await page.goto(origin + prefix);
  await expect(page.locator("html")).toHaveAttribute("lang", "en");
  await expect(page).toHaveTitle("Overview · QwenPaw");
  await expect(page.locator("#sectionTitle")).toHaveText("Overview");
  await expect(page.locator("#statusBadge")).toContainText("Running");
  await expect(page.locator("#localeText")).toHaveText("EN");
  await expect(page.locator("#themeText")).toHaveText("Light");

  await page.locator("#localeToggleBtn").click();
  await expect(page.locator("html")).toHaveAttribute("lang", "zh-CN");
  await expect(page).toHaveTitle("概览 · QwenPaw");
  await expect(page.locator("#sectionTitle")).toHaveText("概览");
  await expect(page.locator("#statusBadge")).toContainText("运行中");
  await expect(page.locator("#localeText")).toHaveText("中文");
  await expect(page.locator("#themeText")).toHaveText("白天");

  const other = await page.context().newPage();
  await other.route(origin + prefix, route => route.fulfill({ contentType: "text/html", body: "<title>Sync</title>" }));
  await other.goto(origin + prefix);
  await other.evaluate(() => localStorage.setItem("qwenpaw_locale_v1", "en"));
  await expect(page.locator("html")).toHaveAttribute("lang", "en");
  await expect(page.locator("#sectionTitle")).toHaveText("Overview");
});

browserTest("i18n: English mobile header fits all sections without overlap or overflow at 360px", async t => {
  const { page } = await fixture(t, { locale: "en-US", viewport: { width: 360, height: 844 }, status: runningStatus });
  await page.goto(origin + prefix);
  await expect(page.locator("#localeToggleBtn .locale-short")).toBeVisible();
  await expect(page.locator("#localeToggleBtn .locale-short")).toHaveText("EN");
  const controlSelectors = ["#localeToggleBtn", "#themeToggleBtn", "#aboutButton", "#btnWebConsole"];
  const intersects = (a, b) => a.x < b.x + b.width && a.x + a.width > b.x
    && a.y < b.y + b.height && a.y + a.height > b.y;
  for (const section of ["overview", "configuration", "authorization", "logs"]) {
    await page.locator(`#mobileSectionNav a[data-section="${section}"]`).click();
    const header = await box(page.locator("header"));
    const title = await box(page.locator(".brand-info h1"));
    const controls = await Promise.all(controlSelectors.map(selector => box(page.locator(selector))));
    for (const [index, control] of controls.entries()) {
      assert.equal(intersects(title, control), false, `${section}: ${controlSelectors[index]} overlaps title`);
      assert.ok(control.width >= 44 && control.height >= 44, `${section}: ${controlSelectors[index]} < 44px`);
    }
    assert.ok(header.height <= 90, `${section}: header wrapped (${header.height}px)`);
    assert.equal(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), true, `${section}: horizontal overflow`);
  }
});

browserTest("i18n: live locale switch updates transient error banners and active install dialog", async t => {
  const { page } = await fixture(t, {
    status: { ...runningStatus, install: { running: true } },
    install: { success: true, upgrading: true, running: true, seq: 42, instance: "worker-a", phase: "downloading" },
    installLogs: [],
    versions: { success: false, message: "mirror timeout" },
  });
  await page.goto(origin + prefix);
  await page.getByRole("button", { name: "检查更新", exact: true }).click();
  await expect(page.locator("#versionSourceStatus")).toContainText("当前下载源不可用");
  await page.locator("#localeToggleBtn").click();
  await expect(page.locator("#versionSourceStatus")).toContainText("The current download source is unavailable");

  await page.locator("#installRunningTip").click();
  await expect(page.locator("#upTitle")).toHaveText("QwenPaw Install Task");
  await expect(page.locator("#upTerminal")).toContainText("Downloading dependencies…");
  await page.locator("#btnUpMinimize").click();
  await page.locator("#localeToggleBtn").click();
  await page.locator("#taskCenterButton").click();
  await expect(page.locator("#upTitle")).toHaveText("QwenPaw 安装任务");
  await expect(page.locator("#upTerminal")).toContainText("正在下载依赖包…");
});

browserTest("i18n: settings language selector can return to follow system locale", async t => {
  const { page } = await fixture(t, { locale: "en-US", status: runningStatus });
  await page.goto(origin + prefix + "#configuration");
  await expect(page.locator("html")).toHaveAttribute("lang", "en");
  await expect(page.locator("html")).toHaveAttribute("data-locale-mode", "system");
  await expect(page.locator('#localeModeGroup [data-locale-option="system"]')).toHaveAttribute("aria-pressed", "true");

  await page.locator('#localeModeGroup [data-locale-option="zh-CN"]').click();
  await expect(page.locator("html")).toHaveAttribute("lang", "zh-CN");
  await expect(page.locator("html")).toHaveAttribute("data-locale-mode", "zh-CN");
  await expect(page.locator("#configurationTitle")).toHaveText("服务配置");
  assert.equal(await page.evaluate(() => localStorage.getItem("qwenpaw_locale_v1")), "zh-CN");

  await page.locator('#localeModeGroup [data-locale-option="system"]').click();
  await expect(page.locator("html")).toHaveAttribute("lang", "en");
  await expect(page.locator("html")).toHaveAttribute("data-locale-mode", "system");
  await expect(page.locator("#configurationTitle")).toHaveText("Service Settings");
  assert.equal(await page.evaluate(() => localStorage.getItem("qwenpaw_locale_v1")), null);
});

browserTest("about dialog exposes troubleshooting and official links with native focus handling", async t => {
  const { page } = await fixture(t, { viewport: desktop });
  await page.goto(origin + prefix);
  const trigger = page.locator("#aboutButton");
  await trigger.click();
  const dialog = page.locator("#aboutDialog");
  await expect(dialog).toBeVisible();
  await expect(dialog).toHaveJSProperty("open", true);
  await expect(dialog.locator("#aboutVersion")).toHaveText(/^当前版本 v\d+\.\d+\.\d+(?:-\d+)?$/);
  const patchFaq = dialog.locator(".faq details").filter({ hasText: "哪些内核版本带有飞牛统一网关补丁" });
  await patchFaq.locator("summary").press("Enter");
  await expect(patchFaq.locator("p")).toBeVisible();
  await expect(patchFaq.locator("p")).toContainText(/正式版.*2\.3\.1.*2\.3\.0\.post1.*2\.3\.1b2.*2\.3\.1b3.*不推荐、不预选/);
  await expect(dialog.locator(".about-links a").nth(0)).toHaveAttribute("href", "https://github.com/agentscope-ai/QwenPaw");
  await expect(dialog.locator(".about-links a").nth(1)).toHaveAttribute("href", "https://github.com/yaozy2020/QwenPaw-for-fnOS");
  for (const link of await dialog.locator(".about-links a").all()) {
    await expect(link).toHaveAttribute("target", "_blank");
    await expect(link).toHaveAttribute("rel", /noopener/);
  }
  await dialog.locator("summary").first().click();
  await expect(dialog.locator("details").first()).toHaveAttribute("open", "");
  await dialog.locator("#aboutCloseIconBtn").click();
  await expect(dialog).not.toBeVisible();
  await expect(trigger).toBeFocused();
  await trigger.click();
  await expect(dialog).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(dialog).not.toBeVisible();
  await expect(trigger).toBeFocused();
});

browserTest('FAQ copies only the feedback QQ group number and keeps focus', async t => {
  const {page} = await fixture(t, {viewport: desktop});
  await page.goto(origin + prefix);
  await page.evaluate(() => {
    window.copies = [];
    Object.defineProperty(navigator, 'clipboard', {configurable: true, value: {
      writeText: async value => { window.copies.push(value); },
    }});
  });
  await page.locator('#aboutButton').click();
  const faq = page.locator('#aboutDialog .faq');
  await expect(faq.getByText('464279226', {exact:true})).toBeVisible();
  const button = faq.getByRole('button', {name:'复制群号'});
  const icon = await button.boundingBox();
  assert.ok(icon.width <= 32 && icon.height <= 32, `copy control: ${icon.width}×${icon.height}`);
  const firstQuestion = faq.locator('summary').first();
  const before = await firstQuestion.boundingBox();
  await page.screenshot({path:join(screenshotDirectory, 'feedback-idle.png')});
  await button.press('Enter');
  await expect(faq.getByRole('status')).toHaveText('群号已复制');
  assert.deepEqual(await firstQuestion.boundingBox(), before, 'copy must not move the FAQ');
  assert.deepEqual(await page.evaluate(() => window.copies), ['464279226']);
  await expect(button).toBeFocused();
  await page.screenshot({path:join(screenshotDirectory, 'feedback-desktop.png')});
  await page.keyboard.press('Escape');
  await page.locator('#aboutButton').click();
  await expect(faq.getByRole('status')).toBeEmpty();
});

browserTest('FAQ on LAN HTTP copies inside the mobile dialog or offers manual copying', async t => {
  const {page} = await fixture(t, {viewport:{width:360,height:780}});
  await page.goto(origin + prefix);
  await page.locator('#localeToggleBtn').click();
  await page.locator('#aboutButton').click();
  const faq = page.locator('#aboutDialog .faq');
  const button = faq.getByRole('button', {name:'Copy group number'});
  const number = await faq.getByText('464279226', {exact:true}).boundingBox();
  const copy = await button.boundingBox();
  assert.ok(copy.width >= 44 && copy.height >= 44, `mobile copy control: ${copy.width}×${copy.height}`);
  assert.ok(copy.x >= number.x + number.width && copy.x <= number.x + number.width + 8);
  assert.ok(Math.abs((copy.y + copy.height / 2) - (number.y + number.height / 2)) < 2);
  await page.evaluate(() => {
    Object.defineProperty(navigator,'clipboard',{value:undefined});
    document.addEventListener('copy', () => {
      window.selectedGroup = document.getSelection().toString();
    }, {once:true});
  });
  await button.click();
  await expect(faq.getByRole('status')).toHaveText('Group number copied');
  assert.equal(await page.evaluate(() => window.selectedGroup), '464279226');
  await page.evaluate(() => { document.execCommand = () => false; });
  await button.click();
  await expect(faq.getByRole('status')).toContainText('copy the number manually');
  await expect(faq.getByText('464279226',{exact:true})).toBeVisible();
  assert.equal(await page.locator('#aboutDialog').evaluate(el=>el.scrollWidth <= el.clientWidth),true);
  await page.screenshot({path:join(screenshotDirectory, 'feedback-mobile.png')});
});

browserTest("mobile header keeps visible actions within a compact, non-overlapping layout", async t => {
  const { page } = await fixture(t, {
    viewport: { width: 390, height: 844 },
    status: { ...runningStatus, install: { running: true } },
    install: { success: true, upgrading: true, running: true, seq: 42, instance: "worker-a", phase: "installing" },
  });
  await page.goto(origin + prefix);
  await expect(page.locator("#webConsoleText")).toHaveText("进入 Web 对话");
  await expect(page.locator("#webConsoleMobileText")).toHaveText("对话");
  await expect(page.locator("#webConsoleMobileText")).toBeVisible();
  await expect(page.locator("#btnWebConsole")).toHaveAttribute("aria-label", "进入 Web 对话");
  await expect(page.locator("#themeToggleBtn")).toHaveAttribute("aria-label", /.+/);
  await expect(page.locator("#aboutButton")).toHaveAttribute("aria-label", "关于与常见问题");
  await page.locator('#mobileSectionNav a[data-section="overview"]').click();
  await page.locator('#overviewRunningInstall').click();
  await page.locator("#btnUpMinimize").click();
  await expect(page.locator("#taskCenterButton")).toBeVisible();
  const header = await box(page.locator("header"));
  assert.ok(header.height <= 150, `header height ${header.height}px exceeds two compact rows`);
  assert.equal(await page.locator("#statusBadge").isVisible(), false, "状态由概览承担，顶部不重复占高");
  assert.equal(await page.locator(".brand-info p").isVisible(), false, "顶部副标题在移动端收起");
  const brand = await box(page.locator(".brand"));
  const title = await box(page.locator(".brand-info h1"));
  const selectors = ["#themeToggleBtn", "#aboutButton", "#taskCenterButton", "#btnWebConsole"];
  const actions = await Promise.all(selectors.map(selector => box(page.locator(selector))));
  const intersects = (a, b) => a.x < b.x + b.width && a.x + a.width > b.x
    && a.y < b.y + b.height && a.y + a.height > b.y;
  for (const [index, action] of actions.entries()) {
    assert.ok(action.width >= 44 && action.height >= 44, `${selectors[index]} is smaller than 44px`);
    assert.ok(action.x >= header.x && action.x + action.width <= header.x + header.width, `${selectors[index]} leaves the header horizontally`);
    assert.ok(action.y >= header.y && action.y + action.height <= header.y + header.height, `${selectors[index]} leaves the header vertically`);
    assert.equal(intersects(brand, action), false, `${selectors[index]} overlaps the brand`);
    assert.equal(intersects(title, action), false, `${selectors[index]} overlaps the brand title`);
  }
  assert.equal(await page.locator("#taskCenterButton").evaluate(element => getComputedStyle(element, "::after").content), '"任务"');
  const nav = await box(page.locator("#mobileSectionNav"));
  assert.ok(header.y + header.height <= nav.y, "header and navigation remain in document flow without overlap");
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), true);
});

for (const width of [360, 375, 390, 414]) {
  browserTest(`mobile header title and controls do not overlap at ${width}px`, async t => {
    const { page } = await fixture(t, { viewport: { width, height: 844 }, status: runningStatus });
    await page.goto(origin + prefix);

    const header = await box(page.locator("header"));
    const brand = await box(page.locator(".brand"));
    const title = await box(page.locator(".brand-info h1"));
    const controlSelectors = ["#themeToggleBtn", "#aboutButton", "#btnWebConsole"];
    const controls = await Promise.all(controlSelectors.map(selector => box(page.locator(selector))));
    const intersects = (a, b) => a.x < b.x + b.width && a.x + a.width > b.x
      && a.y < b.y + b.height && a.y + a.height > b.y;

    for (const [index, control] of controls.entries()) {
      assert.equal(intersects(brand, control), false, `${controlSelectors[index]} overlaps the brand`);
      assert.equal(intersects(title, control), false, `${controlSelectors[index]} overlaps the title`);
      assert.ok(control.width >= 44 && control.height >= 44, `${controlSelectors[index]} is smaller than 44px`);
    }
    assert.ok(header.height <= 90, `header wrapped to multiple rows (${header.height}px)`);
    assert.ok(Math.max(...controls.map(control => control.y)) - Math.min(...controls.map(control => control.y)) <= 1,
      "header actions share one row");
    await expect(page.locator("#webConsoleMobileText")).toBeVisible();
    await expect(page.locator("#webConsoleMobileText")).toHaveText("对话");
    assert.equal(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), true);
    await expect(page.getByRole("heading", { level: 1 })).toHaveText("概览");
  });
}

function srgbLuminance(channel) {
  const c = channel / 255;
  return c <= 0.03928 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
}

function relativeLuminance([r, g, b]) {
  return 0.2126 * srgbLuminance(r) + 0.7152 * srgbLuminance(g) + 0.0722 * srgbLuminance(b);
}

function contrastRatio(fg, bg) {
  const l1 = relativeLuminance(fg);
  const l2 = relativeLuminance(bg);
  return (Math.max(l1, l2) + 0.05) / (Math.min(l1, l2) + 0.05);
}

browserTest("a11y: skip link stays visually hidden until keyboard focus and activates without changing hash route", async t => {
  const { page } = await fixture(t, { status: runningStatus });
  await page.goto(origin + prefix + '#configuration');
  await expect(page.locator('html')).toHaveAttribute('data-mobile-section', 'configuration');
  await expect(page.locator('#configuration')).toBeVisible();

  const skip = page.locator('a.skip');
  await expect(skip).toHaveAttribute('href', '#main');
  await expect(skip).toHaveText('跳到主要内容');
  const hiddenState = await skip.evaluate(el => {
    const rect = el.getBoundingClientRect();
    const style = getComputedStyle(el);
    return { bottom: rect.bottom, display: style.display, visibility: style.visibility };
  });
  assert.notEqual(hiddenState.display, 'none');
  assert.notEqual(hiddenState.visibility, 'hidden');
  assert.ok(hiddenState.bottom <= 0, `skip link should start offscreen above viewport, got bottom=${hiddenState.bottom}`);

  await page.locator('#localeToggleBtn').focus();
  await page.keyboard.press('Shift+Tab');
  assert.equal(await page.evaluate(() => document.activeElement?.classList.contains('skip')), true, 'Shift+Tab before header actions lands on skip link');
  const focusedBox = await box(skip);
  assert.ok(focusedBox.y >= 0 && focusedBox.y + focusedBox.height <= 844, 'focused skip link is inside the viewport');
  assert.ok(focusedBox.height >= 44, 'focused skip link touch height >= 44px');
  const focusStyle = await skip.evaluate(el => {
    const style = getComputedStyle(el);
    return { outlineStyle: style.outlineStyle, outlineWidth: parseFloat(style.outlineWidth), transform: style.transform };
  });
  assert.notEqual(focusStyle.outlineStyle, 'none');
  assert.ok(focusStyle.outlineWidth >= 2);
  assert.equal(focusStyle.transform, 'none');

  const historyLengthBefore = await page.evaluate(() => history.length);
  await page.keyboard.press('Enter');
  await expect.poll(() => page.evaluate(() => document.activeElement?.id)).toBe('main');
  await page.waitForTimeout(100);
  assert.equal(await page.evaluate(() => location.hash), '#configuration');
  assert.equal(await page.evaluate(() => history.length), historyLengthBefore, 'skip activation does not push history entries');
  await expect(page.locator('html')).toHaveAttribute('data-mobile-section', 'configuration');
  await expect(page.locator('#configuration')).toBeVisible();
  await expect(page.locator('#overview')).toBeHidden();

  await page.evaluate(() => { location.hash = '#logs'; });
  await expect(page.locator('html')).toHaveAttribute('data-mobile-section', 'logs');
  await skip.focus();
  await expect.poll(() => skip.evaluate(el => el.getBoundingClientRect().top >= 0)).toBe(true);
  await page.keyboard.press('Enter');
  await expect.poll(() => page.evaluate(() => document.activeElement?.id)).toBe('main');
  await page.waitForTimeout(100);
  assert.equal(await page.evaluate(() => location.hash), '#logs');
  await expect(page.locator('html')).toHaveAttribute('data-mobile-section', 'logs');
  await expect(page.locator('#logs')).toBeVisible();
});

browserTest("a11y: skip link focused colors stay readable across all four style and theme combinations", async t => {
  for (const style of ['fnos', 'miuix']) {
    for (const theme of ['light', 'dark']) {
      const { page } = await fixture(t, { status: runningStatus, uiStyle: style, initScript: (mode) => {
        localStorage.setItem('qwenpaw_theme_v2', mode);
      }, initScriptArgs: theme });
      await page.goto(origin + prefix + '#overview');
      await expect(page.locator('html')).toHaveAttribute('data-ui-style', style);
      await expect(page.locator('html')).toHaveAttribute('data-theme', theme);
      const skip = page.locator('a.skip');
      await skip.focus();
      const colors = await skip.evaluate(el => {
        const style = getComputedStyle(el);
        const parse = (value) => value.match(/[\d.]+/g).slice(0, 3).map(Number);
        return {
          color: parse(style.color),
          background: parse(style.backgroundColor),
          outline: parse(style.outlineColor),
          bgAlpha: (style.backgroundColor.match(/[\d.]+/g) || []).length === 4 ? Number(style.backgroundColor.match(/[\d.]+/g)[3]) : 1,
        };
      });
      assert.equal(colors.bgAlpha, 1, `${style}/${theme}: skip background is opaque`);
      assert.ok(contrastRatio(colors.color, colors.background) >= 4.5, `${style}/${theme}: skip text contrast >= 4.5`);
      assert.ok(contrastRatio(colors.outline, colors.background) >= 3, `${style}/${theme}: skip focus ring contrast >= 3`);
      assert.equal(await page.evaluate(() => getComputedStyle(document.documentElement).backgroundColor !== 'rgba(0, 0, 0, 0)'), true);
    }
  }
});

browserTest("header actions stay within the page at 200 percent browser zoom", async t => {
  const { page } = await fixture(t, {
    viewport: { width: 195, height: 422 },
    deviceScaleFactor: 2,
    status: runningStatus,
  });
  await page.goto(origin + prefix);
  assert.equal(await page.evaluate(() => innerWidth), 195);
  assert.equal(await page.evaluate(() => devicePixelRatio), 2);
  const action = await box(page.locator("#btnWebConsole"));
  const documentWidth = await page.evaluate(() => document.documentElement.scrollWidth);
  assert.ok(action.x + action.width <= 195, `conversation action ends at ${action.x + action.width}px`);
  assert.ok(documentWidth <= 195, `document scrolls to ${documentWidth}px`);
  const header = await box(page.locator("header"));
  const nav = await box(page.locator("#mobileSectionNav"));
  assert.ok(header.y + header.height <= nav.y, "header and navigation remain in document flow without overlap");
});

browserTest("195px viewport keeps section headings and overview content readable at DPR2", async t => {
  const { page } = await fixture(t, {
    viewport: { width: 195, height: 422 },
    deviceScaleFactor: 2,
    status: { ...runningStatus, startup: 'unconfirmed' },
  });
  await page.goto(origin + prefix);
  assert.equal(await page.evaluate(() => devicePixelRatio), 2);
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth), 195);

  const headings = [];
  for (const section of ["overview", "configuration", "authorization", "logs"]) {
    await page.locator(`#mobileSectionNav [data-section="${section}"]`).click();
    const panel = page.locator(`#${section}`);
    await expect(panel).toBeVisible();
    const heading = panel.locator(".card-title h2").first();
    const metrics = await heading.evaluate(element => {
      const style = getComputedStyle(element);
      const title = element.closest(".card-title");
      return {
        text: element.innerText.replace(/\s+/g, " ").trim(),
        clientWidth: element.clientWidth,
        scrollWidth: element.scrollWidth,
        clientHeight: element.clientHeight,
        scrollHeight: element.scrollHeight,
        fontSize: Number.parseFloat(style.fontSize),
        lineHeight: Number.parseFloat(style.lineHeight),
        textLines: [...element.childNodes].flatMap(node => {
          if (node.nodeType !== Node.TEXT_NODE || !node.textContent.trim()) return [];
          const range = document.createRange();
          range.selectNodeContents(node);
          return [...range.getClientRects()].filter(rect => rect.width > 0).map(rect => Math.round(rect.top));
        }).filter((top, index, tops) => tops.indexOf(top) === index).length,
        titleWidth: title.clientWidth,
        titleScrollWidth: title.scrollWidth,
        titleHeight: title.clientHeight,
        titleScrollHeight: title.scrollHeight,
      };
    });
    headings.push({ section, ...metrics });
    assert.ok(metrics.clientWidth >= metrics.fontSize * 3, `${section} heading has no room for a short horizontal word: ${JSON.stringify(metrics)}`);
    assert.ok(metrics.scrollWidth <= metrics.clientWidth, `${section} heading clips horizontally: ${JSON.stringify(metrics)}`);
    assert.ok(metrics.clientHeight >= metrics.lineHeight, `${section} heading clips vertically: ${JSON.stringify(metrics)}`);
    assert.ok(metrics.textLines <= 2, `${section} heading wraps into too many narrow lines: ${JSON.stringify(metrics)}`);
    assert.ok(metrics.titleScrollWidth <= metrics.titleWidth, `${section} title/tools row clips horizontally: ${JSON.stringify(metrics)}`);
    assert.ok(metrics.titleScrollHeight <= metrics.titleHeight, `${section} title/tools row clips vertically: ${JSON.stringify(metrics)}`);
    const panelMetrics = await panel.evaluate(element => ({
      clientWidth: element.clientWidth,
      scrollWidth: element.scrollWidth,
      clientHeight: element.clientHeight,
      scrollHeight: element.scrollHeight,
    }));
    assert.ok(panelMetrics.scrollWidth <= panelMetrics.clientWidth, `${section} card clips horizontally: ${JSON.stringify(panelMetrics)}`);
  }

  await page.locator('#mobileSectionNav [data-section="overview"]').click();
  const summary = await page.locator(".status-description").evaluate(element => ({
    text: element.innerText,
    clientWidth: element.clientWidth,
    scrollWidth: element.scrollWidth,
    clientHeight: element.clientHeight,
    scrollHeight: element.scrollHeight,
    fontSize: Number.parseFloat(getComputedStyle(element).fontSize),
    lineHeight: Number.parseFloat(getComputedStyle(element).lineHeight),
  }));
  assert.ok(summary.clientWidth >= summary.fontSize * 3, `status summary is compressed into a narrow column: ${JSON.stringify(summary)}`);
  assert.ok(summary.scrollWidth <= summary.clientWidth, `status summary clips horizontally: ${JSON.stringify(summary)}`);
  assert.ok(summary.clientHeight >= summary.lineHeight * 2, `status summary has no room to wrap: ${JSON.stringify(summary)}`);
  assert.ok(summary.scrollHeight <= summary.clientHeight, `status summary clips vertically: ${JSON.stringify(summary)}`);

  const stats = await page.locator(".stat-grid").evaluate(element => ({
    columns: getComputedStyle(element).gridTemplateColumns.split(" ").length,
    children: [...element.children].map(child => ({
      text: child.innerText.replace(/\s+/g, " ").trim(),
      width: child.clientWidth,
      scrollWidth: child.scrollWidth,
      height: child.clientHeight,
      scrollHeight: child.scrollHeight,
      fontSize: Number.parseFloat(getComputedStyle(child.querySelector(".stat-value")).fontSize),
    })),
  }));
  assert.equal(stats.columns, 1, `overview metrics should stack at this width: ${JSON.stringify(stats)}`);
  assert.ok(stats.children.every(stat => stat.width >= stat.fontSize * 3 && stat.scrollWidth <= stat.width && stat.scrollHeight <= stat.height),
    `overview metrics are compressed or clipped: ${JSON.stringify(stats)}`);
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth), 195);
  assert.deepEqual(headings.map(({ section }) => section), ["overview", "configuration", "authorization", "logs"]);
  await page.addStyleTag({ content: "[data-mobile-panel] { display: flex !important; } .grid { display: flex !important; flex-direction: column; }" });
  await page.screenshot({ path: join(screenshotDirectory, "supplement-browser-zoom-200-390x844-full.png"), fullPage: true });
});

browserTest("brand title and header navigation remain readable at 200 percent text size", async t => {
  const { page } = await fixture(t, { viewport: { width: 390, height: 844 }, status: runningStatus });
  await page.goto(origin + prefix);
  await page.evaluate(() => {
    const elements = [...document.querySelectorAll("header, header *, #mobileSectionNav, #mobileSectionNav *")]
      .filter(element => element instanceof HTMLElement && element.innerText?.trim() && element.getClientRects().length);
    for (const element of elements) {
      const size = Number.parseFloat(getComputedStyle(element).fontSize);
      if (Number.isFinite(size) && size > 0) element.style.setProperty("font-size", `${size * 2}px`, "important");
    }
  });

  const title = await box(page.locator(".brand-info h1"));
  const titleMetrics = await page.locator(".brand-info h1").evaluate(element => ({
    clientWidth: element.clientWidth,
    scrollWidth: element.scrollWidth,
    clientHeight: element.clientHeight,
    scrollHeight: element.scrollHeight,
    fontSize: parseFloat(getComputedStyle(element).fontSize),
  }));
  assert.ok(titleMetrics.fontSize >= 32, "the actual section title scales with user text size");
  assert.ok(titleMetrics.scrollWidth <= titleMetrics.clientWidth, `brand title clips horizontally (${titleMetrics.scrollWidth}px > ${titleMetrics.clientWidth}px)`);
  assert.ok(titleMetrics.scrollHeight <= titleMetrics.clientHeight, `brand title clips vertically (${titleMetrics.scrollHeight}px > ${titleMetrics.clientHeight}px)`);
  const selectors = ["#themeToggleBtn", "#aboutButton", "#btnWebConsole"];
  const intersects = (a, b) => a.x < b.x + b.width && a.x + a.width > b.x
    && a.y < b.y + b.height && a.y + a.height > b.y;
  for (const selector of selectors) {
    const action = await box(page.locator(selector));
    assert.equal(intersects(title, action), false, `${selector} overlaps the enlarged brand title`);
  }
  const header = await box(page.locator("header"));
  const nav = await box(page.locator("#mobileSectionNav"));
  assert.ok(header.y + header.height <= nav.y, "header and navigation remain in document flow without overlap");
  for (const link of await page.locator("#mobileSectionNav a").all()) {
    const metrics = await link.evaluate(element => ({ clientWidth: element.clientWidth, scrollWidth: element.scrollWidth, clientHeight: element.clientHeight, scrollHeight: element.scrollHeight }));
    assert.ok(metrics.scrollWidth <= metrics.clientWidth, `navigation label clips horizontally (${metrics.scrollWidth}px > ${metrics.clientWidth}px)`);
    assert.ok(metrics.scrollHeight <= metrics.clientHeight, `navigation label clips vertically (${metrics.scrollHeight}px > ${metrics.clientHeight}px)`);
  }
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), true);
});

browserTest("uninstalled overview provides the first-run guide pointing to deployment install", async t => {
  const { page, state } = await fixture(t, { viewport: { width: 390, height: 844 } });
  await page.goto(origin + prefix);
  await expect(page.locator("#statusCardMount .status-description")).toHaveText("先安装 QwenPaw 内核，即可开始使用 AI 对话。");
  await expect(page.locator("#btnWebConsole")).toHaveAttribute("href", "#version");
  await expect(page.locator("#webConsoleText")).toHaveText("前往安装");
  await expect(page.locator("#webConsoleMobileText")).toHaveText("安装");
  await expect(page.locator("#webConsoleMobileText")).toBeVisible();
  await expect(page.locator("#btnWebConsole")).toHaveAttribute("aria-label", "前往安装");
  await expect(page.locator("#statusCheckedAt")).toContainText("最近同步");
  await expect(page.locator("#overviewAuth")).toHaveText("无法确认");
  await expect(page.locator(".stat-grid")).toBeHidden();
  await expect(page.locator("#overviewGuide")).toBeVisible();
  await expect(page.locator("#overviewGuide li")).toHaveCount(3);
  await expect(page.locator("#overviewLogPreview")).toHaveCount(0);
  await expect(page.locator("#overviewInstaller")).toBeVisible();
  await expect(page.locator("#overviewInstallVersion")).toHaveText("v2.0.0 · 随包适配补丁");
  await expect(page.locator("#releaseNotesDialog")).toHaveCount(0);
  await expect(page.locator("#overviewInstallButton")).toHaveCount(0);
  await expect(page.locator("#overviewGoInstall")).toBeVisible();
  await expect(page.locator("#btnUpgradeAction")).toBeVisible();
  await page.locator("#btnUpgradeAction").click();
  await page.locator("#modalConfirmBtn").click();
  await expect(page.locator("#upgradeModal")).toHaveClass(/active/);
  assert.equal(state.posts.filter(post => post.path === "kernel/install").length, 1);
});

browserTest("first-run guide describes the deployment install flow and stays out of version management", async t => {
  const { page } = await fixture(t, { viewport: { width: 390, height: 844 } });
  await page.goto(origin + prefix);
  await expect(page.locator("#overviewInstaller")).toBeVisible();
  await expect(page.locator("#overviewInstallButton")).toHaveCount(0);
  await expect(page.locator("#overviewGoInstall")).toHaveAttribute("href", "#version");
  // 版本管理卡保持完整：选版本与安装按钮都在，首装不特殊处理。
  await expect(page.locator("#btnUpgradeAction")).toBeVisible();
  await expect(page.locator("#kernelInstallTip")).toContainText("安装内核");
  const steps = page.locator("#overviewGuide li");
  await expect(steps).toHaveCount(3);
  await expect(steps.first()).toContainText("部署版本");
  await expect(steps.nth(1)).toContainText("安装内核");
  await page.locator("#overviewGoInstall").click();
  await expect(page.locator("#version")).toBeFocused();
});

browserTest("running overview provides direct console access and hides installation actions", async t => {
  const { page } = await fixture(t, { status: {
    success: true, installed: true, running: true, pid: 421,
    startAt: Math.floor(Date.now() / 1000) - 3600, cpu: 1.5, memKB: 102400,
    version: "2.0.0", port: 18088, authStatus: "protected", install: { running: false },
  } });
  await page.goto(origin + prefix);
  await expect(page.locator("#statusCardMount .status-text")).toHaveText("运行中");
  await expect(page.locator("#statusCardMount .status-description")).toHaveText("可进入 Web 对话。");
  await expect(page.locator("#btnWebConsole")).toHaveAttribute("href", "/app/qwenpaw/web/");
  await expect(page.locator("#webConsoleText")).toHaveText("进入 Web 对话");
  await expect(page.locator("#webConsoleMobileText")).toHaveText("对话");
  await expect(page.locator("#webConsoleMobileText")).toBeHidden();
  await expect(page.locator("#overviewInstaller")).toBeHidden();
  await expect(page.locator("#btnStartService")).toBeHidden();
  await expect(page.locator("#btnRestartService")).toBeVisible();
  await expect(page.locator("#statusCheckedAt")).toContainText("最近同步");
  await expect(page.locator("#overviewVersion")).toHaveText("2.0.0");
  await expect(page.locator("#overviewPort")).toHaveText("18088");
  await expect(page.locator("#overviewAuth")).toHaveText("已开启（需要密码）");
  await expect(page.locator("#overviewGuide")).toBeHidden();
  await expect(page.locator("#overviewLogPreview")).toHaveCount(0);
});

browserTest("PC browser opens QwenPaw Web in a new tab", async t => {
  const { page } = await fixture(t, { status: runningStatus });
  await page.goto(origin + prefix);
  const popupPromise = page.waitForEvent("popup");
  const requestPromise = page.context().waitForEvent("request", {
    predicate: request => request.url() === `${origin}/app/qwenpaw/web/`,
  });
  await page.locator("#btnWebConsole").click();
  const [popup, request] = await Promise.all([popupPromise, requestPromise]);
  assert.ok(popup);
  assert.equal(request.url(), `${origin}/app/qwenpaw/web/`);
  await expect(page.locator("#webEntryOverlay")).toBeHidden();
});

browserTest("fnOS App opens QwenPaw Web in a full-screen overlay and closes it before leaving", async t => {
  const { page } = await fixture(t, {
    status: runningStatus,
    userAgent: "Mozilla/5.0 FNAppType/fnOS FNAppVer/1.38.0",
  });
  await page.goto(origin + prefix);
  const beforeHistory = await page.evaluate(() => history.length);
  await page.locator("#btnWebConsole").click();
  await expect(page.locator("#webEntryOverlay")).toBeVisible();
  await expect(page.locator("#webEntryFrame")).toHaveAttribute("src", "/app/qwenpaw/web/");
  assert.equal(await page.evaluate(() => history.length), beforeHistory + 1);
  await page.goBack();
  await expect(page.locator("#webEntryOverlay")).toBeHidden();
  await expect(page.locator("#overview")).toBeVisible();
});

browserTest("manual refresh exposes busy state until status finishes without loading logs", async t => {
  const { page, state } = await fixture(t);
  await page.goto(origin + prefix);
  await expect(page.locator("#overviewInstaller")).toBeVisible();
  let release;
  state.statusHeld = new Promise(resolve => { release = resolve; });
  t.after(() => release());
  await page.locator("#refreshDashboardBtn").click();
  await expect(page.locator("#refreshDashboardBtn")).toBeDisabled();
  await expect(page.locator("#refreshDashboardBtn")).toHaveAttribute("aria-busy", "true");
  release();
  assert.deepEqual(state.liveLogQueries, []);
  await expect(page.locator("#refreshDashboardBtn")).toBeEnabled();
  await expect(page.locator("#refreshDashboardBtn")).not.toHaveAttribute("aria-busy");
});

browserTest("mobile overview drops the duplicated shortcut entries without horizontal overflow", async t => {
  const { page } = await fixture(t, { viewport: { width: 390, height: 844 }, uiStyle: 'fnos' });
  await page.goto(origin + prefix);
  await expect(page.locator(".overview-shortcuts")).toHaveCount(0);
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), true);
  const about = page.locator("#aboutButton");
  await expect(about).toBeVisible();
  await about.click();
  await expect(page.locator("#aboutDialog")).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(page.locator("#aboutDialog")).not.toBeVisible();
});

browserTest("mobile navigation stays fixed above the safe-area bottom without covering content", async t => {
  const { page } = await fixture(t, { viewport: { width: 390, height: 844 }, uiStyle: 'fnos' });
  await page.goto(origin + prefix);
  const nav = page.locator("#mobileSectionNav");
  await expect(nav).toBeVisible();
  await expect(nav).toHaveCSS("position", "fixed");
  const bounds = await box(nav);
  assert.ok(Math.abs(bounds.y + bounds.height - 844) <= 1, `navigation must sit at the viewport bottom: ${bounds.y + bounds.height}`);
  const padding = await page.locator("body").evaluate(el => parseFloat(getComputedStyle(el).paddingBottom));
  assert.ok(padding >= 56, `content needs bottom clearance: ${padding}`);
});

for (const uiStyle of ["miuix", "fnos"]) {
  for (const width of [360, 390]) {
    browserTest(`mobile ${uiStyle} nav at ${width}px keeps single-line full labels and clears content at scroll bottom`, async t => {
      const { page } = await fixture(t, { viewport: { width, height: 844 }, status: runningStatus, uiStyle });
      await page.goto(origin + prefix);
      const nav = page.locator("#mobileSectionNav");
      await expect(nav).toBeVisible();
      await expect(nav.locator(".desktop-nav-label")).toHaveText(["概览", "配置", "授权与备份", "日志"]);
      await expect(nav.locator(".mobile-nav-label")).toHaveText(["概览", "配置", "授权", "日志"]);

      const geometry = await nav.evaluate(element => {
        const r = element.getBoundingClientRect();
        return {
          x: r.x, width: r.width, top: r.top, bottom: r.bottom, height: r.height,
          links: [...element.querySelectorAll("a")].map(a => {
            const ar = a.getBoundingClientRect();
            const span = a.querySelector(".mobile-nav-label").getBoundingClientRect();
            return { width: ar.width, height: ar.height, labelHeight: span.height, scrollHeight: a.scrollHeight, clientHeight: a.clientHeight };
          }),
        };
      });
      if (uiStyle === "fnos") {
        assert.equal(geometry.x, 0);
        assert.equal(geometry.width, width);
        assert.ok(Math.abs(geometry.bottom - 844) <= 1);
      } else {
        assert.ok(geometry.x >= 8 && geometry.x <= 36, `Miuix floating bar inset out of range: ${JSON.stringify(geometry)}`);
        assert.ok(Math.abs(geometry.x - (width - geometry.x - geometry.width)) <= 1, `Miuix floating bar is not centred: ${JSON.stringify(geometry)}`);
      }
      for (const link of geometry.links) {
        assert.ok(link.width >= 44 && link.height >= 44, `link below touch target: ${JSON.stringify(link)}`);
        assert.ok(link.labelHeight <= 20, `nav label wrapped to multiple lines: ${JSON.stringify(link)}`);
        assert.ok(link.scrollHeight <= link.clientHeight + 1, `nav link content clipped vertically: ${JSON.stringify(link)}`);
      }

      await page.evaluate(() => window.scrollTo(0, document.documentElement.scrollHeight));
      await page.waitForTimeout(300);
      const clearance = await page.evaluate(() => {
        const navTop = document.querySelector("#mobileSectionNav").getBoundingClientRect().top;
        const controls = [...document.querySelectorAll("#overview button:not([hidden]), #overview summary, #version button:not([hidden]), #version .select-btn:not([hidden])")]
          .filter(el => el.getBoundingClientRect().width > 0 && el.getBoundingClientRect().height > 0);
        const last = controls[controls.length - 1];
        return { bottom: last.getBoundingClientRect().bottom, navTop, id: last.id || last.className };
      });
      assert.ok(clearance.bottom <= clearance.navTop - 8,
        `${uiStyle} ${width}px last control ${clearance.id} covered by bottom nav at scroll end: ${JSON.stringify(clearance)}`);
    });
  }
}

browserTest("mobile running status card presents a working primary chat CTA and uniform button borders without focus ring", async t => {
  const { page } = await fixture(t, { viewport: { width: 390, height: 844 }, status: runningStatus, uiStyle: "miuix" });
  await page.goto(origin + prefix);
  const cta = page.locator("#overview .overview-web-cta");
  await expect(cta).toBeVisible();
  await expect(cta).toHaveText("进入对话");
  await expect(cta).toHaveAttribute("href", "/app/qwenpaw/web/");

  const layout = await page.evaluate(() => {
    const ctaEl = document.querySelector("#overview .overview-web-cta").getBoundingClientRect();
    const restartEl = document.querySelector("#btnRestartService");
    const stopEl = document.querySelector("#btnStopService");
    const restart = restartEl.getBoundingClientRect();
    const stop = stopEl.getBoundingClientRect();
    const borders = [...document.querySelectorAll(".service-actions button:not([hidden]), #version > .card-actions button:not([hidden])")].map(b => {
      const cs = getComputedStyle(b);
      return [cs.borderTopWidth, cs.borderRightWidth, cs.borderBottomWidth, cs.borderLeftWidth].map(Number.parseFloat);
    });
    return {
      ctaBottom: ctaEl.bottom, restartY: restart.y, stopY: stop.y, restartWidth: restart.width, stopWidth: stop.width,
      borders, outline: getComputedStyle(document.querySelector("#overview")).outlineStyle,
    };
  });
  assert.ok(layout.ctaBottom <= layout.stopY + 1, `chat CTA should be its own primary row above restart/stop: ${JSON.stringify(layout)}`);
  assert.ok(Math.abs(layout.stopY - layout.restartY) <= 1, `restart and stop share second row: ${JSON.stringify(layout)}`);
  assert.ok(Math.abs(layout.stopWidth - layout.restartWidth) <= 2 && layout.stopWidth >= 120, `restart/stop not equal width: ${JSON.stringify(layout)}`);
  for (const widths of layout.borders) {
    assert.ok(widths.every(w => w === widths[0]), `button border widths differ across sides (vertical bar artifact): ${widths}`);
  }

  await page.locator('#mobileSectionNav [data-section="overview"]').click();
  await page.waitForTimeout(200);
  assert.equal(await page.locator("#overview").evaluate(el => getComputedStyle(el).outlineStyle), "none", "programmatic focus ring stays visible around card");

  const popupPromise = page.waitForEvent("popup");
  const requestPromise = page.context().waitForEvent("request", {
    predicate: request => request.url() === `${origin}/app/qwenpaw/web/`,
  });
  await cta.click();
  const [popup, request] = await Promise.all([popupPromise, requestPromise]);
  assert.ok(popup && request);
  await popup.close();
});

browserTest("desktop overview keeps the compact mobile chat CTA hidden", async t => {
  const { page } = await fixture(t, { viewport: { width: 1440, height: 900 }, status: runningStatus, uiStyle: "miuix" });
  await page.goto(origin + prefix);
  await expect(page.locator("#overview .overview-web-cta")).toBeHidden();
  await expect(page.locator("#btnWebConsole")).toBeVisible();
});

for (const section of ["overview", "configuration", "authorization", "logs"]) {
  browserTest(`mobile miuix ${section} buttons keep consistent border colors and 44px touch height`, async t => {
    const { page } = await fixture(t, {
      viewport: { width: 390, height: 844 }, status: runningStatus, uiStyle: "miuix",
      projectDirs: [{ path: "/vol2/1000/下载" }], available: ["/vol4/1000/媒体"],
    });
    await page.goto(origin + prefix);
    await page.locator(`#mobileSectionNav [data-section="${section}"]`).click();
    await page.waitForTimeout(300);
    if (section === "logs") await openLogTools(page);

    const report = await page.evaluate(() => {
      const visible = el => {
        const s = getComputedStyle(el);
        const r = el.getBoundingClientRect();
        if (s.display === "none" || s.visibility === "hidden" || r.width <= 0 || r.height <= 0) return false;
        const closed = el.closest("details:not([open])");
        return !(closed && el !== closed && !el.closest("summary"));
      };
      return [...document.querySelectorAll("main button, main a.btn, main a.overview-web-cta")].filter(visible).map(el => {
        const s = getComputedStyle(el);
        const r = el.getBoundingClientRect();
        return {
          id: el.id || el.className.toString(),
          widths: [s.borderTopWidth, s.borderRightWidth, s.borderBottomWidth, s.borderLeftWidth].map(Number.parseFloat),
          colors: [s.borderTopColor, s.borderRightColor, s.borderBottomColor, s.borderLeftColor],
          background: s.backgroundColor,
          width: r.width, height: r.height,
          dangerGhost: el.classList.contains("btn-danger-ghost"),
        };
      });
    });
    assert.ok(report.length > 0, `${section} exposes no visible buttons`);
    for (const button of report) {
      const anyWidth = button.widths.some(w => w > 0);
      assert.ok(!anyWidth || button.widths.every(w => w > 0),
        `${section} ${button.id} has borders on only some sides (vertical bar artifact): ${JSON.stringify(button.widths)}`);
      assert.ok(button.colors.every(c => c === button.colors[0]),
        `${section} ${button.id} mixes transparent and colored border sides: ${JSON.stringify(button.colors)}`);
      if (button.width >= 44) {
        assert.ok(button.height >= 44, `${section} ${button.id} below 44px touch height: ${button.height}`);
      }
      if (button.dangerGhost) {
        assert.notEqual(button.background, "rgba(0, 0, 0, 0)", `${section} ${button.id} danger action lost its tinted background`);
      }
    }
  });
}

for (const uiStyle of ["miuix", "fnos"]) {
  browserTest(`mobile ${uiStyle} bottom nav stays opaque so page text cannot bleed through`, async t => {
    const { page } = await fixture(t, { viewport: { width: 390, height: 844 }, status: runningStatus, uiStyle });
    await page.goto(origin + prefix);
    await page.locator('#mobileSectionNav [data-section="authorization"]').click();
    await page.waitForTimeout(300);

    const nav = await page.evaluate(() => {
      const element = document.querySelector("#mobileSectionNav");
      const style = getComputedStyle(element);
      const alpha = /rgba\([^)]*,\s*([\d.]+)\s*\)/.exec(style.backgroundColor);
      return {
        background: style.backgroundColor,
        alpha: alpha ? Number.parseFloat(alpha[1]) : 1,
        overflowX: document.documentElement.scrollWidth - window.innerWidth,
      };
    });
    assert.equal(nav.alpha, 1, `${uiStyle} bottom nav is translucent and lets page text bleed through: ${nav.background}`);
    assert.ok(nav.overflowX <= 0, `${uiStyle} page overflows horizontally: ${nav.overflowX}`);
  });
}

for (const uiStyle of ["miuix", "fnos"]) {
  browserTest(`mobile ${uiStyle} settings rows stay compact`, async t => {
    const { page } = await fixture(t, { viewport: { width: 390, height: 844 }, status: runningStatus, uiStyle });
    await page.goto(origin + prefix);
    await page.locator('#mobileSectionNav [data-section="configuration"]').click();
    await page.waitForTimeout(300);

    const rows = await page.evaluate(() => {
      const visible = el => {
        const r = el.getBoundingClientRect();
        return getComputedStyle(el).display !== "none" && r.width > 0 && r.height > 0;
      };
      return [...document.querySelectorAll("#configuration .settings-group")].flatMap(group => {
        const items = [...group.querySelectorAll(".info-row, .toggle-row")].filter(visible);
        return items.map((el, index) => {
          const rect = el.getBoundingClientRect();
          const next = items[index + 1]?.getBoundingClientRect();
          return { height: rect.height, gap: next ? next.top - rect.bottom : null, text: el.textContent.trim().slice(0, 18) };
        });
      });
    });
    assert.ok(rows.length >= 6, `configuration rows not rendered: ${rows.length}`);
    for (const row of rows) {
      assert.ok(row.height <= 64, `${uiStyle} settings row too tall (${row.height}px): ${row.text}`);
      if (row.gap !== null) assert.ok(row.gap <= 8, `${uiStyle} settings rows too far apart (${row.gap}px): ${row.text}`);
    }
  });
}

for (const uiStyle of ["miuix", "fnos"]) {
  for (const width of [320, 390]) {
    browserTest(`mobile ${uiStyle} English nav labels stay readable at ${width}px`, async t => {
      const { page } = await fixture(t, { viewport: { width, height: 844 }, status: runningStatus, uiStyle, locale: "en" });
      await page.goto(origin + prefix);
      const nav = page.locator("#mobileSectionNav");
      await expect(nav.locator(".desktop-nav-label")).toHaveText(["Overview", "Settings", "Access & Backup", "Logs"]);
      await expect(nav.locator(".mobile-nav-label")).toHaveText(["Overview", "Settings", "Access", "Logs"]);

      const links = await nav.evaluate(element => [...element.querySelectorAll("a")].map(a => {
        const walker = document.createTreeWalker(a, NodeFilter.SHOW_TEXT, { acceptNode: n => n.nodeValue.trim() ? NodeFilter.FILTER_ACCEPT : NodeFilter.FILTER_REJECT });
        const tops = new Set();
        let node;
        while ((node = walker.nextNode())) {
          const range = document.createRange();
          range.selectNodeContents(node);
          for (const r of range.getClientRects()) if (r.width > 0 && r.height > 0) tops.add(Math.round(r.top));
        }
        const rect = a.getBoundingClientRect();
        const label = a.querySelector(".mobile-nav-label");
        return {
          text: a.textContent.trim(), lines: tops.size, width: rect.width, height: rect.height,
          clipped: label ? label.scrollWidth > label.clientWidth + 1 : false,
        };
      }));
      for (const link of links) {
        assert.ok(link.width >= 44 && link.height >= 44, `${uiStyle} ${width}px nav link below touch target: ${JSON.stringify(link)}`);
        assert.equal(link.clipped, false, `${uiStyle} ${width}px nav label clipped: ${link.text}`);
        if (width >= 360) {
          assert.equal(link.lines, 1, `${uiStyle} ${width}px nav label wrapped: ${link.text}`);
          assert.ok(link.height <= 52, `${uiStyle} ${width}px nav grew for a wrapped label: ${link.height}`);
        }
      }
      assert.equal(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth), true);
    });
  }
}

browserTest("mobile dark theme primary actions keep at least 4.5:1 text contrast", async t => {
  const { page } = await fixture(t, {
    viewport: { width: 390, height: 844 }, status: runningStatus, uiStyle: "miuix",
    initScript: ({ theme }) => { localStorage.setItem('qwenpaw_theme_v2', theme); },
    initScriptArgs: { theme: 'dark' },
  });
  await page.goto(origin + prefix);
  await expect(page.locator(".overview-web-cta")).toBeVisible();
  const actions = await page.evaluate(() => {
    const parse = value => {
      const m = /rgba?\(([^)]+)\)/.exec(value);
      if (!m) return null;
      const parts = m[1].split(',').map(Number.parseFloat);
      return { r: parts[0], g: parts[1], b: parts[2], a: parts.length > 3 ? parts[3] : 1 };
    };
    const over = (fg, bg) => ({ r: fg.r * fg.a + bg.r * (1 - fg.a), g: fg.g * fg.a + bg.g * (1 - fg.a), b: fg.b * fg.a + bg.b * (1 - fg.a), a: 1 });
    const lum = c => {
      const f = v => { const s = v / 255; return s <= 0.03928 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4; };
      return 0.2126 * f(c.r) + 0.7152 * f(c.g) + 0.0722 * f(c.b);
    };
    const backgroundOf = el => {
      const chain = [];
      let n = el;
      while (n && n !== document.documentElement) { chain.push(n); n = n.parentElement; }
      let acc = parse(getComputedStyle(document.documentElement).backgroundColor) || { r: 255, g: 255, b: 255, a: 1 };
      for (const node of chain.reverse()) {
        const c = parse(getComputedStyle(node).backgroundColor);
        if (c && c.a > 0) acc = c.a >= 1 ? c : over(c, acc);
      }
      return acc;
    };
    return [...document.querySelectorAll("#btnWebConsole, .overview-web-cta, .btn-primary")]
      .filter(el => !el.disabled && el.getBoundingClientRect().height > 0)
      .map(el => {
        const style = getComputedStyle(el);
        const fg = parse(style.color);
        const bg = backgroundOf(el);
        const color = fg.a < 1 ? over(fg, bg) : fg;
        const l1 = lum(color);
        const l2 = lum(bg);
        return { id: el.id || el.className.toString().slice(0, 30), ratio: (Math.max(l1, l2) + 0.05) / (Math.min(l1, l2) + 0.05) };
      });
  });
  assert.ok(actions.length >= 2, `primary actions not rendered: ${actions.length}`);
  for (const action of actions) {
    assert.ok(action.ratio >= 4.5, `dark primary action contrast ${action.ratio.toFixed(2)} below AA: ${action.id}`);
  }
});

for (const [uiStyle, theme] of [["miuix", "light"], ["miuix", "dark"], ["fnos", "light"], ["fnos", "dark"]]) {
  browserTest(`warning degraded capsules and badges keep AA contrast in ${uiStyle} ${theme}`, async t => {
    const { page, state } = await fixture(t, {
      viewport: { width: 390, height: 844 },
      status: { ...runningStatus, startup: "unconfirmed" },
      uiStyle,
      initScript: (mode) => { localStorage.setItem('qwenpaw_theme_v2', mode); },
      initScriptArgs: theme,
    });
    await page.goto(origin + prefix);
    const expectedWarning = {
      "miuix/light": "rgb(145, 89, 8)",
      "miuix/dark": "rgb(210, 153, 34)",
      "fnos/light": "rgb(145, 89, 8)",
      "fnos/dark": "rgb(232, 179, 57)",
    }[`${uiStyle}/${theme}`];
    const scenarios = [
      { label: "unconfirmed", status: { ...runningStatus, startup: "unconfirmed" }, text: "尚未确认就绪" },
      { label: "recovery", status: { ...runningStatus, running: false, install: { running: false, recovery_required: true, recovery_error: "无法核验进程身份" } }, text: "需要恢复" },
    ];
    for (const scenario of scenarios) {
      state.status = scenario.status;
      await page.evaluate(() => window.fetchStatus());
      await expect(page.locator('#statusCardMount .status-head[data-state="degraded"] .status-text')).toHaveText(scenario.text);
      await expect(page.locator('#statusCardMount .status-head[data-state="degraded"]')).toBeVisible();
      for (const width of [390, 1280]) {
        await page.setViewportSize({ width, height: 844 });
        const samples = await page.evaluate(() => {
          const parse = value => {
            const m = /rgba?\(([^)]+)\)/.exec(value);
            if (!m) return null;
            const parts = m[1].split(',').map(Number.parseFloat);
            return { r: parts[0], g: parts[1], b: parts[2], a: parts.length > 3 ? parts[3] : 1 };
          };
          const over = (fg, bg) => ({ r: fg.r * fg.a + bg.r * (1 - fg.a), g: fg.g * fg.a + bg.g * (1 - fg.a), b: fg.b * fg.a + bg.b * (1 - fg.a), a: 1 });
          const lum = c => {
            const f = v => { const s = v / 255; return s <= 0.03928 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4; };
            return 0.2126 * f(c.r) + 0.7152 * f(c.g) + 0.0722 * f(c.b);
          };
          const backgroundOf = el => {
            const chain = [];
            for (let node = el; node; node = node.parentElement) chain.push(node);
            let acc = { r: 255, g: 255, b: 255, a: 1 };
            for (const node of chain.reverse()) {
              const c = parse(getComputedStyle(node).backgroundColor);
              if (c && c.a > 0) acc = c.a >= 1 ? c : over(c, acc);
            }
            return acc;
          };
          return [...document.querySelectorAll('#statusCardMount .status-head[data-state="degraded"], #statusBadge.badge-warning')].filter(el => el.getBoundingClientRect().width > 0).map(el => {
            const style = getComputedStyle(el);
            const bg = backgroundOf(el);
            const parsed = parse(style.color);
            const fg = parsed.a < 1 ? over(parsed, bg) : parsed;
            const l1 = lum(fg), l2 = lum(bg);
            return { selector: el.id ? `#${el.id}` : '.status-head', color: style.color, ratio: (Math.max(l1, l2) + 0.05) / (Math.min(l1, l2) + 0.05) };
          });
        });
        assert.equal(samples.length, width === 390 ? 1 : 2, `${uiStyle}/${theme} ${width}px expected visible warning samples`);
        for (const sample of samples) {
          assert.equal(sample.color, expectedWarning, `${uiStyle}/${theme} ${scenario.label} ${width}px warning token changed unexpectedly`);
          assert.ok(sample.ratio >= 4.5, `${uiStyle}/${theme} ${scenario.label} ${width}px ${sample.selector} contrast ${sample.ratio.toFixed(2)} below 4.5`);
        }
      }
    }
  });
}

for (const uiStyle of ["miuix", "fnos"]) {
  browserTest(`mobile ${uiStyle} log panel keeps AA contrast, 12px text and no overflow at 320px`, async t => {
    const { page } = await fixture(t, { viewport: { width: 320, height: 844 }, status: runningStatus, uiStyle });
    await page.goto(origin + prefix);
    await page.locator('#mobileSectionNav [data-section="logs"]').click();
    await page.waitForTimeout(400);
    await page.evaluate(() => { const tools = document.querySelector('#logTools'); if (tools && !tools.open) tools.open = true; });
    await page.waitForTimeout(200);

    const report = await page.evaluate(() => {
      const parse = value => {
        const m = /rgba?\(([^)]+)\)/.exec(value);
        if (!m) return null;
        const parts = m[1].split(',').map(Number.parseFloat);
        return { r: parts[0], g: parts[1], b: parts[2], a: parts.length > 3 ? parts[3] : 1 };
      };
      const over = (fg, bg) => ({ r: fg.r * fg.a + bg.r * (1 - fg.a), g: fg.g * fg.a + bg.g * (1 - fg.a), b: fg.b * fg.a + bg.b * (1 - fg.a), a: 1 });
      const lum = c => {
        const f = v => { const s = v / 255; return s <= 0.03928 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4; };
        return 0.2126 * f(c.r) + 0.7152 * f(c.g) + 0.0722 * f(c.b);
      };
      const terminal = document.querySelector("#logs .terminal-body");
      const bg = parse(getComputedStyle(terminal).backgroundColor) || { r: 255, g: 255, b: 255, a: 1 };
      const lines = [...terminal.querySelectorAll("*")].filter(el => el.getBoundingClientRect().height > 0 && el.textContent.trim()).map(el => {
        const style = getComputedStyle(el);
        const fg = parse(style.color);
        const color = fg && fg.a < 1 ? over(fg, bg) : fg;
        const l1 = lum(color);
        const l2 = lum(bg);
        return { cls: el.className.toString().slice(0, 24), ratio: (Math.max(l1, l2) + 0.05) / (Math.min(l1, l2) + 0.05), size: Number.parseFloat(style.fontSize) };
      });
      return {
        overflowX: document.documentElement.scrollWidth - window.innerWidth,
        lines,
      };
    });
    assert.ok(report.overflowX <= 0, `${uiStyle} log panel overflows horizontally at 320px: ${report.overflowX}`);
    assert.ok(report.lines.length > 0, `${uiStyle} log panel rendered no lines`);
    for (const line of report.lines) {
      assert.ok(line.ratio >= 4.5, `${uiStyle} log line contrast ${line.ratio.toFixed(2)} below AA: ${line.cls}`);
      assert.ok(line.size >= 12, `${uiStyle} log line font ${line.size}px below 12px: ${line.cls}`);
    }
  });
}

browserTest("first install in progress replaces install instructions with the task status", async t => {
  const { page } = await fixture(t, {
    viewport: { width: 390, height: 844 },
    status: { success: true, installed: false, running: false, install: { running: true } },
    install: { success: true, upgrading: true, running: true, seq: 42, instance: "worker-a", phase: "installing" },
  });
  await page.goto(origin + prefix);
  await expect(page.locator('#overviewRunningInstall')).toBeVisible();
  await expect(page.locator('#overview .status-text')).toHaveText('安装中');
  await expect(page.locator('#overviewGuide')).toBeHidden();
  await expect(page.locator('#kernelInstallTip')).toBeHidden();
  await expect(page.locator('#btnUpgradeAction')).toBeDisabled();
  await expect(page.locator('#btnWebConsole')).not.toHaveAttribute('aria-label', '前往安装');
});

browserTest("mobile install progress exposes exactly one entry", async t => {
  const { page } = await fixture(t, {
    viewport: { width: 390, height: 844 },
    status: { ...runningStatus, install: { running: true } },
    install: { success: true, upgrading: true, running: true, seq: 42, instance: "worker-a", phase: "installing" },
  });
  await page.goto(origin + prefix);
  await page.waitForTimeout(300);
  const entries = await page.evaluate(() => ["#overviewRunningInstall", "#installRunningTip"].map(selector => {
    const el = document.querySelector(selector);
    if (!el) return { selector, visible: false };
    const style = getComputedStyle(el);
    const rect = el.getBoundingClientRect();
    return { selector, visible: style.display !== "none" && style.visibility !== "hidden" && rect.width > 0 && rect.height > 0 };
  }));
  const visible = entries.filter(entry => entry.visible);
  assert.equal(visible.length, 1, `expected a single progress entry: ${JSON.stringify(entries)}`);
  assert.equal(visible[0].selector, "#overviewRunningInstall");
});

browserTest("mobile tap targets for summaries, checkbox label and dialog controls reach 44px", async t => {
  const { page } = await fixture(t, { viewport: { width: 390, height: 844 }, status: runningStatus, uiStyle: "miuix" });
  await page.goto(origin + prefix);

  const summaries = [];
  for (const section of ["overview", "authorization", "logs"]) {
    await page.locator(`#mobileSectionNav [data-section="${section}"]`).click();
    await page.waitForTimeout(300);
    summaries.push(...await page.evaluate(() => [...document.querySelectorAll("main summary")]
      .filter(el => el.getBoundingClientRect().height > 0)
      .map(el => ({ text: el.textContent.trim().slice(0, 18), h: Math.round(el.getBoundingClientRect().height) }))));
  }
  assert.ok(summaries.length >= 3, `expected collapsible summaries, got ${summaries.length}`);
  for (const summary of summaries) {
    assert.ok(summary.h >= 44, `summary below 44px touch height: ${JSON.stringify(summary)}`);
  }

  await page.locator('#mobileSectionNav [data-section="overview"]').click();
  await page.waitForTimeout(250);
  const labels = await page.evaluate(() => ({
    backup: Math.round(document.querySelector("#preinstallBackup + label").getBoundingClientRect().height),
    backupBox: Math.round(document.querySelector("#preinstallBackup").getBoundingClientRect().height),
  }));
  assert.ok(labels.backup >= 44, `backup checkbox label below 44px: ${labels.backup}`);

  await page.locator('#mobileSectionNav [data-section="logs"]').click();
  await page.waitForTimeout(300);
  const follow = await page.evaluate(() => Math.round(document.querySelector(".log-follow-control").getBoundingClientRect().height));
  assert.ok(follow >= 44, `auto-scroll control below 44px: ${follow}`);

  await page.click("#aboutButton");
  await page.waitForTimeout(350);
  const about = await page.evaluate(() => ["#aboutCloseIconBtn", ".feedback-group .copy-group", ".about-actions button"].map(selector => {
    const el = document.querySelector(selector);
    const rect = el.getBoundingClientRect();
    return { selector, w: Math.round(rect.width), h: Math.round(rect.height) };
  }));
  for (const control of about) {
    assert.ok(control.w >= 44 && control.h >= 44, `about dialog control below 44px: ${JSON.stringify(control)}`);
  }
  await page.keyboard.press("Escape");
  await page.waitForTimeout(250);

  await page.locator('#mobileSectionNav [data-section="configuration"]').click();
  await page.waitForTimeout(300);
  await page.click("#resetAuthBtn");
  await page.waitForTimeout(350);
  const inputs = await page.evaluate(() => [...document.querySelectorAll("#newAdminPassword, #confirmAdminPassword")].map(el => Math.round(el.getBoundingClientRect().height)));
  for (const height of inputs) {
    assert.ok(height >= 44, `password input below 44px: ${height}`);
  }
});

browserTest("mobile uninstalled guide button stays distinguishable from its panel", async t => {
  const { page } = await fixture(t, {
    viewport: { width: 390, height: 844 }, uiStyle: "miuix",
    status: { success: true, installed: false, running: false, install: { running: false } },
  });
  await page.goto(origin + prefix);
  const colors = await page.evaluate(() => {
    const button = document.querySelector("#overviewGoInstall");
    return {
      button: getComputedStyle(button).backgroundColor,
      panel: getComputedStyle(button.closest(".overview-installer")).backgroundColor,
    };
  });
  assert.notEqual(colors.button, colors.panel, `guide button blends into its panel: ${JSON.stringify(colors)}`);
});

browserTest("mobile navigation exposes four pages and synchronizes hash and history", async t => {
  const { page } = await fixture(t, { viewport: { width: 390, height: 844 } });
  await page.goto(origin + prefix);
  const nav = page.locator("#mobileSectionNav");
  const overview = nav.locator('[data-section="overview"]');
  const authorization = nav.locator('[data-section="authorization"]');
  await expect(nav).toHaveCSS("display", "grid");
  await expect(nav).toHaveCSS("position", "fixed");
  assert.equal(await nav.locator("a").count(), 4);
  await expect(nav.locator(".desktop-nav-label")).toHaveText(["概览", "配置", "授权与备份", "日志"]);
  await expect(nav.locator(".mobile-nav-label")).toHaveText(["概览", "配置", "授权", "日志"]);
  for (const link of await nav.locator("a").all()) {
    const size = await link.boundingBox();
    assert.ok(size && size.width >= 44 && size.height >= 44);
  }
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth), true);
  await expect(overview).toHaveAttribute("aria-current", "page");
  assert.equal(await page.evaluate(() => location.hash), "#overview");
  await expect(page.locator("#overview")).toBeVisible();
  await expect(page.locator("#version")).toBeVisible();
  await expect(page.locator("#btnUpgradeAction")).toBeVisible();
  await expect(page.locator("#configuration")).toBeHidden();
  await expect(page.locator("#authorization")).toBeHidden();
  await expect(page.locator("#logs")).toBeHidden();

  await authorization.click();
  await expect(authorization).toHaveAttribute("aria-current", "page");
  await expect(overview).not.toHaveAttribute("aria-current");
  await expect(page.locator("#authorization")).toBeVisible();
  await expect(page.locator("#overview")).toBeHidden();
  await expect(page.locator("#version")).toBeHidden();
  assert.equal(await page.evaluate(() => location.hash), "#authorization");

  await page.goBack();
  await expect(overview).toHaveAttribute("aria-current", "page");
  await expect(page.locator("#overview")).toBeVisible();
  assert.equal(await page.evaluate(() => location.hash), "#overview");
  await page.goForward();
  await expect(authorization).toHaveAttribute("aria-current", "page");
  await expect(page.locator("#authorization")).toBeVisible();
  const configuration = nav.locator('[data-section="configuration"]');
  await configuration.focus();
  await page.keyboard.press("Enter");
  await expect(configuration).toHaveAttribute("aria-current", "page");
  assert.equal(await page.evaluate(() => location.hash), "#configuration");
});

browserTest("section navigation keeps long accessible names and swaps labels per breakpoint", async t => {
  for (const [viewport, wide] of [[desktop, true], [{ width: 390, height: 844 }, false]]) {
    const { page } = await fixture(t, { viewport, status: runningStatus });
    await page.goto(origin + prefix);
    const nav = page.locator("#mobileSectionNav");
    const names = await nav.locator("a").evaluateAll(links => links.map(link => link.getAttribute("aria-label")));
    assert.deepEqual(names, ["概览", "配置", "授权与备份", "日志"], "links keep the long label as accessible name");
    if (wide) {
      await expect(nav.locator(".desktop-nav-label").first()).toBeVisible();
      await expect(nav.locator(".mobile-nav-label").first()).toBeHidden();
    } else {
      await expect(nav.locator(".desktop-nav-label").first()).toBeHidden();
      await expect(nav.locator(".mobile-nav-label").first()).toBeVisible();
    }
  }

  const { page } = await fixture(t, { viewport: { width: 390, height: 844 }, status: runningStatus, locale: "en" });
  await page.goto(origin + prefix);
  const nav = page.locator("#mobileSectionNav");
  await expect(nav.locator(".mobile-nav-label")).toHaveText(["Overview", "Settings", "Access", "Logs"]);
  const names = await nav.locator("a").evaluateAll(links => links.map(link => link.getAttribute("aria-label")));
  assert.deepEqual(names, ["Overview", "Settings", "Access & Backup", "Logs"], "English links keep the long accessible name");
});

for (const width of [360, 390, 768, 1440]) {
  browserTest(`console navigation and content fit without horizontal overflow at ${width}px`, async t => {
    const mobile = width <= 768;
    const { page } = await fixture(t, { viewport: { width, height: mobile ? 844 : 900 } });
    await page.goto(origin + prefix);
    assert.equal(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), true);
    assert.equal(await page.evaluate(() => document.body.scrollWidth <= innerWidth), true);
    const nav = page.locator("#mobileSectionNav");
    if (mobile) {
      await expect(nav).toBeVisible();
      await expect(nav).toHaveCSS("position", "fixed");
      await expect(nav).toHaveCSS("display", "grid");
      for (const link of await nav.locator("a").all()) {
        const size = await link.boundingBox();
        assert.ok(size && size.width >= 40 && size.height >= 44);
      }
    } else {
      await expect(nav).toBeVisible();
      await expect(nav).toHaveCSS("position", "sticky");
      for (const section of ["configuration", "authorization", "logs"]) {
        await expect(page.locator(`#${section}`)).toBeHidden();
      }
    }
  });
}

browserTest("mobile configuration is grouped as its own section", async t => {
  const { page } = await fixture(t, { viewport: { width: 390, height: 844 }, status: runningStatus });
  await page.goto(origin + prefix);
  await page.locator('#mobileSectionNav [data-section="configuration"]').click();
  await expect(page.locator("#configuration")).toBeVisible();
  for (const selector of ["#valPort", "#valWebProxyPort", "#webProxyPublic", "#valAuthStatus", "#resetAuthBtn"]) {
    await expect(page.locator(selector)).toBeVisible();
    assert.equal(await page.locator(`#configuration ${selector}`).count(), 1);
  }
  await expect(page.locator("#overview")).toBeHidden();
  await expect(page.locator("#version")).toBeHidden();
  await expect(page.locator('#mobileSectionNav [data-section="configuration"]')).toHaveAttribute("aria-current", "page");
});

browserTest('built-in console requires an explicit save, shows the active choice and never replays a lost update', async t => {
  const { page } = await fixture(t, { status: runningStatus, viewport: { width: 375, height: 800 } });
  const data = { success: true, selection: 'official', current: 'official', next: 'official', version: '0.1.2', revision: '0', unavailable: 'register' };
  const posts = [];
  await page.route('**/api/console-addon*', route => {
    const req = route.request();
    if (req.method() === 'POST') {
      const body = req.postDataJSON();
      posts.push(body);
      if (body.selection === 'official') return route.abort();
      Object.assign(data, { selection: body.selection, next: body.selection, pending_restart: true, revision: '1' });
    }
    return route.fulfill({ json: data });
  });
  await page.goto(origin + prefix + '#configuration');
  const group = page.locator('#consoleAddon');
  await group.locator('summary').press('Enter');
  const builtin = group.getByRole('radio', { name: /dsh-web/ });
  const official = group.getByRole('radio', { name: /官方/ });
  const refresh = group.getByRole('button', { name: /刷新/ });
  const save = group.getByRole('button', { name: '保存选择' });
  await expect(group).toContainText('完成注册');
  await expect(builtin).toBeDisabled();
  await expect(group.locator('input[type=file]')).toHaveCount(0);
  data.unavailable = null;
  await refresh.click();
  await expect(builtin).toBeEnabled();
  await official.press('ArrowDown');
  await expect(builtin).toBeChecked();
  assert.equal(posts.length, 0);
  await save.press('Enter');
  await expect(group).toContainText('待重启');
  await expect(group).toContainText('0.1.2');
  await expect(group.locator('.info-val')).toHaveText(['官方 Console', '内置 dsh-web', '内置 dsh-web']);
  for (const width of [320, 375, 768, 1280]) {
    await page.emulateMedia({ colorScheme: width === 375 || width === 768 ? 'dark' : 'light' });
    await page.setViewportSize({ width, height: 800 });
    await group.scrollIntoViewIfNeeded();
    assert.ok(await group.evaluate(el => el.scrollWidth <= el.clientWidth));
    await group.screenshot({ path: join(screenshotDirectory, `addon-${width}.png`) });
  }
  await official.check();
  await save.click();
  await expect(group).toContainText('未收到确认');
  await refresh.click();
  await expect(builtin).toBeChecked();
  Object.assign(data, { current: 'stopped', unavailable: 'damaged', reason: 'damaged', next: 'official', pending_restart: false });
  await refresh.click();
  await expect(group).toContainText('服务已停止');
  await expect(group).toContainText('重新安装套件');
  await expect(group).not.toContainText('待重启');
  await expect(official).toBeEnabled();
  assert.deepEqual(posts, [{ selection: 'dsh-web', revision: '0' }, { selection: 'official', revision: '1' }]);
});

browserTest('workspace lists fnOS grants separately and binds only the selected folder after rechecking', async t => {
  const selected = '/vol1/1000/蜡笔小新';
  const original = [{path: '/vol2/1000/下载', label: '原目录'}, {path: '/vol3/1000/下载盘'}];
  const {page, state} = await fixture(t, {
    status: runningStatus, viewport: {width: 360, height: 800}, projectDirs: original,
    available: [selected, selected + '/'],
  });
  // Only the fresh list of readable, writable grants can authorize this selection.
  await page.route('**/api/authorized-dirs/check', route => route.fulfill({
    status: 422, json: {success: false, message: '目录不在应用共享或飞牛已授权范围内'},
  }));
  await page.goto(origin + prefix + '#authorization');
  const list = page.locator('#availableDirsList');
  await expect(list).toContainText(selected);
  await expect(list.locator('button')).toHaveCount(1);
  await expect(list).not.toContainText(original[0].path);
  assert.equal(state.projectWrites, undefined);
  assert.ok(await list.evaluate(el => el.scrollWidth <= el.clientWidth));
  await list.getByRole('button', {name: '绑定到工作区'}).click();
  await expect(page.locator('#authorizedDirsList')).toContainText(selected);
  await expect(list).toHaveCount(0);
  assert.deepEqual(state.projectDirs, [...original, {path: selected}]);
  assert.deepEqual(state.projectWrites, ['PUT']);
  assert.ok(state.requestPaths.filter(request => request.path === 'authorized-dirs/available').length >= 2);
  await page.locator('#refreshAuthorizedDirsBtn').click();
  await expect(page.locator('#addAuthorizedDirBtn')).toBeEnabled();
  assert.deepEqual(state.projectWrites, ['PUT']);
});

browserTest('workspace refuses a changed grant and keeps the kernel list usable if the grant lookup fails', async t => {
  const {page, state} = await fixture(t, {status: runningStatus, available: ['/vol1/project'], projectDirs: [{path:'/vol2/current'}]});
  await page.goto(origin + prefix + '#authorization');
  await expect(page.locator('#availableDirsList')).toContainText('/vol1/project');
  state.available = ['/vol1/project-other', '/vol2/current'];
  await page.locator('#availableDirsList button').click();
  await expect(page.locator('#authorizedDirsStatus')).toContainText('不可读写');
  await expect(page.locator('#availableDirsList .authorized-dir-value')).toHaveText('/vol1/project-other');
  assert.equal(state.projectWrites, undefined);
  await page.route('**/api/authorized-dirs/available', route => route.fulfill({status: 503, body: ''}));
  await page.locator('#availableDirsList button').click();
  await expect(page.locator('#authorizedDirsStatus')).toContainText('暂时无法读取飞牛授权目录');
  await expect(page.locator('#availableDirsList')).toHaveCount(0);
  await page.locator('#refreshAuthorizedDirsBtn').click();
  await expect(page.locator('#authorized-dirs')).toContainText('暂时无法读取飞牛授权目录');
  await expect(page.locator('#authorizedDirsList')).toContainText('/vol2/current');
  await expect(page.locator('#availableDirsList')).toHaveCount(0);
  await expect(page.locator('#addAuthorizedDirBtn')).toBeEnabled();
  assert.equal(state.projectWrites, undefined);
});

browserTest('workspace separates startup records, confirms the full path and rechecks before a single write', async t => {
  const selected = '/vol1/1000/蜡笔小新';
  const original = [{ path: '/vol2/1000/下载', label: '原目录' }, { path: '/vol3/1000/下载盘' }];
  const live = '/vol1/1000/个人';
  const { page, state } = await fixture(t, {
    status: runningStatus, viewport: { width: 360, height: 800 }, projectDirs: original,
    available: [live], startup: [selected, selected + '/', live, original[0].path],
    confirmStartup: true, issues: ['HTTP 503', 'HTTP 503', 'private detail'],
  });
  await page.goto(origin + prefix + '#authorization');
  const records = page.locator('#startupDirsList');
  await expect(records.locator('.authorized-dir-value')).toHaveText([selected]);
  await expect(page.locator('#availableDirsList .authorized-dir-value')).toHaveText([live]);
  const panel = await page.locator('#authorized-dirs').innerText();
  assert.equal(panel.match(/HTTP 503/g)?.length, 1);
  assert.doesNotMatch(panel, /private detail/);
  assert.ok(await records.evaluate(el => el.scrollWidth <= el.clientWidth));
  await records.locator('button').click();
  await expect(page.locator('#modalMessage')).toContainText(selected);
  await page.locator('#modalCancelBtn').click();
  await expect(records.locator('button')).toBeEnabled();
  assert.equal(state.projectWrites, undefined);
  await records.locator('button').click();
  await page.locator('#modalConfirmBtn').click();
  await expect(page.locator('#authorizedDirsList')).toContainText(selected);
  await expect(page.locator('#authorizedDirsStatus')).toHaveText('目录已绑定到工作区');
  await page.locator('#refreshAuthorizedDirsBtn').click();
  await expect(page.locator('#availableDirsList')).toContainText(live);
  await expect(records).toHaveCount(0);
  assert.deepEqual(state.projectDirs, [...original, { path: selected }]);
  assert.deepEqual(state.projectWrites, ['PUT']);
});

browserTest('workspace never switches silently to startup or writes after a refusal during confirmation', async t => {
  const selected = '/vol1/1000/蜡笔小新';
  const { page, state } = await fixture(t, { status: runningStatus, available: [selected] });
  await page.goto(origin + prefix + '#authorization');
  const live = page.locator('#availableDirsList button');
  await expect(live).toBeVisible();
  Object.assign(state, { available: [], startup: [selected], confirmStartup: true, issues: ['HTTP 503'] });
  await live.click();
  const records = page.locator('#startupDirsList');
  await expect(records.locator('button')).toBeEnabled();
  await expect(page.locator('#customModal')).not.toBeVisible();
  assert.equal(state.projectWrites, undefined);
  await records.locator('button').click();
  Object.assign(state, { confirmStartup: false, issues: ['fnOS 1003103'] });
  await page.locator('#modalConfirmBtn').click();
  await expect(page.locator('#authorizedDirsStatus')).toContainText(/1003103.*应用中心/);
  assert.equal((await page.locator('#authorized-dirs').innerText()).match(/1003103/g)?.length, 1);
  await expect(records.locator('button')).toHaveCount(0);
  assert.equal(state.projectWrites, undefined);
  Object.assign(state, { confirmStartup: true, issues: ['HTTP 503'] });
  await page.locator('#refreshAuthorizedDirsBtn').click();
  await records.locator('button').click();
  Object.assign(state, { startup: [], confirmStartup: false, issues: [] });
  await page.locator('#modalConfirmBtn').click();
  await expect(page.locator('#authorizedDirsStatus')).toContainText('不可读写');
  await expect(records).toHaveCount(0);
  assert.equal(state.projectWrites, undefined);
});

browserTest('workspace waits for a running kernel before reading or opening the picker', async t => {
  const { page, state } = await fixture(t, { viewport: { width: 360, height: 800 }, projectDirs: [{ path: '/vol1/work' }] });
  await page.goto(origin + prefix + '#authorization');
  const panel = page.locator('#authorized-dirs');
  const add = panel.locator('#addAuthorizedDirBtn');
  await expect(panel).toContainText('安装内核无需授权个人目录');
  await expect(add).toBeDisabled();
  await expect(panel.locator('#refreshAuthorizedDirsBtn')).toBeDisabled();
  await expect(page.locator('#authorization details summary')).toBeVisible();
  await page.locator('#authorization').screenshot({ path: join(screenshotDirectory, 'workspace-uninstalled-360.png') });
  for (const [status, hint] of [
    [{ ...runningStatus, running: false }, '启动服务'],
    [{ ...runningStatus, install: { running: true } }, '安装任务'],
    [{ ...runningStatus, install: { running: false, recovery_required: true } }, '恢复'],
  ]) {
    await page.evaluate(data => window.fetchStatus(data), status);
    await expect(panel).toContainText(hint);
    await expect(add).toBeDisabled();
  }
  assert.equal(state.projectReads ?? 0, 0);
  await page.evaluate(data => window.fetchStatus(data), runningStatus);
  await expect(panel).toContainText('/vol1/work');
  await expect(add).toBeEnabled();
  assert.equal(state.projectReads, 1);
  await page.evaluate(data => window.fetchStatus(data), { ...runningStatus, running: false });
  await expect(panel).not.toContainText('/vol1/work');
  await expect(add).toBeDisabled();
  assert.deepEqual(state.projectWrites ?? [], []);
});

for (const locale of ['zh-CN', 'en']) {
  browserTest(`workspace shows one localized 503 after selection and refresh never replays a write (${locale})`, async t => {
    const { page, state } = await fixture(t, {
      status: runningStatus, locale, viewport: { width: 360, height: 800 },
      initScript: () => { Object.defineProperty(window, 'parent', { value: {} }); },
    });
    await page.goto(origin + prefix + '#authorization');
    const panel = page.locator('#authorized-dirs');
    await expect(panel.locator('#authorizedDirsList')).toContainText(locale === 'en' ? 'No project folders' : '尚未绑定');
    await panel.locator('#addAuthorizedDirBtn').click();
    const frame = page.getByRole('dialog').locator('iframe');
    await expect(frame).toHaveAttribute('src', /pick-user-file/);
    const token = new URL(await frame.getAttribute('src')).searchParams.get('state');
    const requests = [];
    await page.route('**/web/api/workspace/project-directory/dirs', route => {
      requests.push(route.request().method());
      return route.fulfill({ status: 503, body: '' });
    });
    await page.evaluate(state => window.postMessage({ type: 'qwenpaw:authorized-directory', state,
      result: { status: 'success', method: 'pickUserFile', state, path: ['/vol1/new'] } }, location.origin), token);
    await expect(panel.locator('#authorizedDirsStatus')).toContainText('HTTP 503');
    const text = await panel.innerText();
    assert.equal(text.match(/HTTP 503/g)?.length, 1, text);
    assert.doesNotMatch(text, /non-JSON|尚未绑定|No project folders/);
    assert.match(text, locale === 'en' ? /Overview/ : /概览/);
    assert.ok(await panel.evaluate(el => el.scrollWidth <= el.clientWidth));
    await panel.screenshot({ path: join(screenshotDirectory, `workspace-503-${locale}-360.png`) });
    await expect(panel.locator('#addAuthorizedDirBtn')).toBeDisabled();
    assert.deepEqual(requests, ['GET']);
    await page.unroute('**/web/api/workspace/project-directory/dirs');
    await panel.locator('#refreshAuthorizedDirsBtn').click();
    await expect(panel.locator('#addAuthorizedDirBtn')).toBeEnabled();
    await expect(panel).not.toContainText('HTTP 503');
    assert.deepEqual(state.projectWrites ?? [], []);
  });
}

browserTest('workspace drops a delayed removal read when the kernel restarts', async t => {
  const old = [{ path: '/vol1/old' }];
  const { page, state } = await fixture(t, { status: runningStatus, projectDirs: old });
  await page.goto(origin + prefix + '#authorization');
  const list = page.locator('#authorizedDirsList');
  await expect(list).toContainText('/vol1/old');
  let delayed;
  await page.route('**/web/api/workspace/project-directory/dirs', route => { delayed = route; }, { times: 1 });
  await list.getByRole('button', { name: '移除绑定' }).click();
  await page.locator('#modalConfirmBtn').click();
  await expect.poll(() => delayed?.request().method()).toBe('GET');
  await page.evaluate(data => window.fetchStatus(data), { ...runningStatus, running: false });
  await expect(page.locator('#authorizedDirsStatus')).toContainText('启动服务');
  state.projectDirs = [{ path: '/vol1/new' }];
  await page.evaluate(data => window.fetchStatus(data), { ...runningStatus, pid: 422 });
  await delayed.fulfill({ json: { project_dirs: old } });
  await expect(list).toContainText('/vol1/new');
  await expect(list).not.toContainText('/vol1/old');
  assert.deepEqual(state.projectWrites ?? [], []);
});

browserTest('workspace restores once after status is ready and never resubmits an unconfirmed save on reload', async t => {
  const { page, state } = await fixture(t, {
    initScript: () => {
      if (sessionStorage.getItem('initialized')) return;
      sessionStorage.setItem('initialized', '1');
      localStorage.setItem('qwenpaw.auth-result.v1', JSON.stringify({ state: 'pending', ts: Date.now(),
        result: { status: 'success', method: 'pickUserFile', state: 'pending', path: ['/vol1/new'] } }));
    },
  });
  const writes = [];
  await page.route('**/web/api/workspace/project-directory/dirs', route => {
    if (route.request().method() === 'GET') return route.fallback();
    writes.push(route.request().method());
    return route.fulfill({ status: 503, body: '' });
  });
  await page.goto(origin + prefix + '#authorization');
  const panel = page.locator('#authorized-dirs');
  await expect(panel).toContainText('安装内核无需授权个人目录');
  assert.equal(state.projectReads ?? 0, 0);
  state.status = runningStatus;
  await page.evaluate(data => window.fetchStatus(data), runningStatus);
  await expect(panel).toContainText('无法确认目录更改是否生效');
  await expect(panel.locator('#addAuthorizedDirBtn')).toBeDisabled();
  assert.deepEqual(writes, ['PUT']);
  await page.reload();
  await expect(panel.locator('#refreshAuthorizedDirsBtn')).toBeEnabled();
  assert.deepEqual(writes, ['PUT']);
  await expect(panel.locator('#authorizedDirsList')).toContainText('尚未绑定');
});

browserTest('workspace ignores a callback stored by another window while waiting for status', async t => {
  const { page, state } = await fixture(t);
  await page.goto(origin + prefix + '#authorization');
  const panel = page.locator('#authorized-dirs');
  await expect(panel).toContainText('安装内核无需授权个人目录');
  await page.evaluate(() => localStorage.setItem('qwenpaw.auth-result.v1', JSON.stringify({
    state: 'other', ts: Date.now(), result: { status: 'success', state: 'other', path: ['/vol1/other'] },
  })));
  await page.evaluate(data => window.fetchStatus(data), runningStatus);
  await expect(panel.locator('#addAuthorizedDirBtn')).toBeEnabled();
  assert.deepEqual(state.projectWrites ?? [], []);
  assert.equal(await page.evaluate(() => JSON.parse(localStorage.getItem('qwenpaw.auth-result.v1'))?.state), 'other');
});

function installMobileAuthorization(replies) {
  window.authCalls = [];
  window.open = () => { window.authCalls.push(['popup']); return null; };
  window.flutter_inappwebview = {
    _platformReady: true,
    async callHandler(method, params) {
      if (method === 'getAppMessage') return JSON.stringify({ result: JSON.stringify({ appApi: 'v1.0' }) });
      if (!['pickUserFile', 'authorizeUserFile'].includes(method)) return null;
      window.authCalls.push([method, JSON.parse(params)]);
      const response = replies.length ? replies.shift() : await new Promise(resolve => { window.finishPicker = resolve; });
      return JSON.stringify({ result: JSON.stringify(response) });
    },
  };
}

const mobileAuth = {
  status: runningStatus, viewport: { width: 360, height: 800 },
  userAgent: 'Mozilla/5.0 FNAppType/Android FNAppVer/1.38.2', initScript: installMobileAuthorization,
};

browserTest('mobile authorization uses the native picker and confirms both reauthorization response formats', async t => {
  const path = '/vol1/work';
  const { page, state } = await fixture(t, { ...mobileAuth, initScriptArgs: [
    { code: 0, data: [path + '/'] }, { code: 0, data: true }, { code: 0, data: [path] },
  ] });
  await page.goto(origin + prefix + '#authorization');
  await page.locator('#addAuthorizedDirBtn').click();
  await expect.poll(() => page.evaluate(() => window.authCalls.length)).toBe(1);
  assert.deepEqual(await page.evaluate(() => window.authCalls), [['pickUserFile', { directory: true }]]);
  await expect(page.locator('#authorizedDirsList')).toContainText(path);
  for (const count of [1, 2]) {
    const button = page.getByRole('button', { name: '重新授权' });
    await button.click();
    await expect(button).toBeEnabled();
    assert.equal(state.posts.filter(p => p.path === 'authorized-dirs/check').length, count);
  }
  assert.deepEqual(await page.evaluate(() => window.authCalls.slice(1)), [
    ['authorizeUserFile', { path }], ['authorizeUserFile', { path }],
  ]);
  assert.deepEqual(state.projectWrites, ['PUT']);
  assert.deepEqual(state.projectDirs, [{ path }]);
  assert.ok(!state.posts.some(p => p.path.startsWith('authorized-dirs/result')));
});

browserTest('mobile authorization refuses denial, cancellation and mismatched responses without retry or write', async t => {
  const path = '/vol1/work';
  const { page, state } = await fixture(t, { ...mobileAuth, projectDirs: [{ path }], initScriptArgs: [
    { code: 1003201, msg: 'access_denied', data: ['/vol1/ignore'] },
    { code: 0, error: 'access_denied', data: ['/vol1/ignore'] }, null,
    { code: 0, data: ['relative'] }, { code: 0, data: ['/vol1/other'] }, { code: 0, data: false },
  ] });
  await page.goto(origin + prefix + '#authorization');
  const add = page.locator('#addAuthorizedDirBtn');
  const reauth = page.getByRole('button', { name: '重新授权' });
  for (const [button, hint] of [[add, /管理员.*1003201/], [add, /权限.*access_denied/], [add, /未返回授权结果/], [add, /绝对路径/],
    [reauth, /不匹配/], [reauth, /未授权/]]) {
    await button.click();
    await expect(page.locator('#authorizedDirsStatus')).toContainText(hint);
    await expect(button).toBeEnabled();
  }
  assert.deepEqual(await page.evaluate(() => window.authCalls.map(call => call[0])),
    ['pickUserFile', 'pickUserFile', 'pickUserFile', 'pickUserFile', 'authorizeUserFile', 'authorizeUserFile']);
  assert.deepEqual(state.posts, []);
  assert.deepEqual(state.projectWrites ?? [], []);
  assert.equal(state.projectReads, 1);
});

browserTest('two grant 401s and picker error 1003103 share one recovery instruction', async t => {
  const { page, state } = await fixture(t, {
    ...mobileAuth, projectDirs: [{ path: '/vol2/1000/下载' }], issues: ['HTTP 401', 'HTTP 401'],
    initScriptArgs: [{ code: 1003103, msg: '应用鉴权异常' }],
  });
  await page.goto(origin + prefix + '#authorization');
  const panel = page.locator('#authorized-dirs');
  await expect(panel).toContainText(/HTTP 401.*应用中心停用.*再启用/);
  assert.equal((await panel.innerText()).match(/HTTP 401/g)?.length, 1);
  await page.locator('#addAuthorizedDirBtn').click();
  await expect(page.locator('#authorizedDirsStatus')).toContainText(/1003103.*应用中心停用.*再启用/);
  assert.equal((await panel.innerText()).match(/应用中心停用/g)?.length, 1);
  await expect(panel).toContainText('/vol2/1000/下载');
  assert.equal(state.projectWrites, undefined);
});

browserTest('mobile authorization explains 1003103 without fallback, retry or changing the workspace', async t => {
  const original = [{ path: '/vol2/1000/下载' }, { path: '/vol3/1000/下载盘' }];
  const { page, state } = await fixture(t, {
    ...mobileAuth, projectDirs: original, startup: ['/vol1/1000/蜡笔小新'], confirmStartup: true, issues: ['HTTP 503'],
    initScriptArgs: [{ code: 1003103, msg: '应用鉴权异常', data: ['/vol1/ignore'] }],
  });
  await page.goto(origin + prefix + '#authorization');
  const records = page.locator('#startupDirsList');
  await expect(records.locator('button')).toBeEnabled();
  await page.locator('#addAuthorizedDirBtn').click();
  await expect(page.locator('#authorizedDirsStatus')).toContainText(/应用鉴权异常.*1003103.*应用中心/);
  await expect(records.locator('button')).toHaveCount(0);
  await page.locator('#refreshAuthorizedDirsBtn').click();
  await expect(records).toContainText('暂不能');
  await expect(page.locator('#authorizedDirsList .authorized-dir-value')).toHaveText(original.map(entry => entry.path));
  assert.deepEqual(await page.evaluate(() => window.authCalls), [['pickUserFile', { directory: true }]]);
  assert.deepEqual(state.posts, []);
  assert.equal(state.projectWrites, undefined);
});

browserTest('mobile authorization drops a late picker result after a kernel change and releases the controls', async t => {
  const { page, state } = await fixture(t, { ...mobileAuth, initScriptArgs: [] });
  await page.goto(origin + prefix + '#authorization');
  const add = page.locator('#addAuthorizedDirBtn');
  await add.click();
  await page.waitForFunction(() => typeof window.finishPicker === 'function');
  await expect(add).toBeDisabled();
  await page.evaluate(data => window.fetchStatus(data), { ...runningStatus, pid: 456 });
  await expect(add).toBeEnabled();
  await page.evaluate(() => window.finishPicker({ code: 0, data: ['/vol1/old'] }));
  await page.locator('#refreshAuthorizedDirsBtn').click();
  await expect(add).toBeEnabled();
  assert.equal(state.projectReads, 3);
  assert.deepEqual(state.projectWrites ?? [], []);
});

browserTest('desktop authorization calls the host and never switches to a route after denial', async t => {
  const { page, state } = await fixture(t, { status: runningStatus, locale: 'en', initScript: () => {
    window.authCalls = [];
    const reply = data => {
      const event = new MessageEvent('message', { origin: location.origin, data });
      Object.defineProperty(event, 'source', { value: window.parent });
      window.dispatchEvent(event);
    };
    Object.defineProperty(window, 'parent', { value: { postMessage(message) {
      if (message.penpal === 'syn') reply({ penpal: 'synAck', methodNames: ['pickUserFile', 'setTitle'] });
      if (message.penpal !== 'call') return;
      const picker = message.methodName === 'pickUserFile';
      if (picker) window.authCalls.push(message.args);
      reply({ penpal: 'reply', id: message.id, resolution: 'fulfilled', returnValue: picker
        ? { code: 1000002, msg: 'access_denied', data: ['/vol1/ignore'] } : null });
    } } });
  } });
  await page.goto(origin + prefix + '#authorization');
  await page.locator('#addAuthorizedDirBtn').click();
  await expect(page.locator('#authorizedDirsStatus')).toContainText(/permission.*1000002/i);
  assert.deepEqual(await page.evaluate(() => window.authCalls), [[{ directory: true }]]);
  await expect(page.getByRole('dialog')).toHaveCount(0);
  assert.deepEqual(state.posts, []);
  assert.deepEqual(state.projectWrites ?? [], []);
});

browserTest("mobile authorization page owns directory controls and opens the upstream backup page", async t => {
  const { page } = await fixture(t, {
    viewport: { width: 390, height: 844 },
    status: runningStatus,
    userAgent: "Mozilla/5.0 FNAppType/Android FNAppVer/1.38.2",
  });
  await page.goto(origin + prefix);
  await page.locator('#mobileSectionNav [data-section="authorization"]').click();
  await expect(page.locator("#authorization")).toBeVisible();
  await expect(page.locator("#authorized-dirs")).toBeVisible();
  await expect(page.locator("#addAuthorizedDirBtn")).toBeVisible();
  await expect(page.locator("#configuration")).toBeHidden();
  await expect(page.locator("#overview")).toBeHidden();
  await expect(page.locator("#version")).toBeHidden();
  const backup = page.locator("#openBackupBtn");
  await expect(backup).toBeEnabled();
  await backup.click();
  await expect(page.locator("#webEntryOverlay")).toBeVisible();
  await expect(page.locator("#webEntryFrame")).toHaveAttribute("src", "/app/qwenpaw/web/backups");
});

for (const withPath of [true, false]) {
  browserTest(`restored reauthorization is consumed without rebinding (path: ${withPath})`, async t => {
    const projectDirs = withPath ? [] : [{ path: '/vol1/work' }];
    const { page, state } = await fixture(t, {
      status: runningStatus, projectDirs: [...projectDirs],
      initScript: includePath => {
        const state = 'renewed';
        const result = { status: 'success', method: 'authorizeUserFile', state };
        if (includePath) result.path = ['/vol1/work'];
        localStorage.setItem('qwenpaw.auth-result.v1', JSON.stringify({ state, result, ts: Date.now() }));
      },
      initScriptArgs: withPath,
    });
    await page.goto(origin + prefix + '#authorization');
    await expect(page.locator('#addAuthorizedDirBtn')).toBeEnabled();
    assert.equal(await page.evaluate(() => localStorage.getItem('qwenpaw.auth-result.v1')), null);
    assert.deepEqual(state.projectWrites ?? [], []);
    assert.deepEqual(state.projectDirs, projectDirs);
  });
}

browserTest("console reconstruction displays the directory and opens it in the native file manager", async t => {
  const state = "recovered-auth";
  const search = `?status=success&method=pickUserFile&state=${state}&path=%5B%22%2Fvol1%2Fwork%22%5D`;
  const { page, state: fixtureState } = await fixture(t, {
    status: runningStatus,
    initScript: ({ state, search }) => {
      localStorage.setItem("qwenpaw.auth-result.v1", JSON.stringify({
        state,
        result: { status: "success", error: "", method: "pickUserFile", state, path: ["/vol1/work"] },
        search,
        ts: Date.now(),
      }));
      window.__openedNativeDirs = [];
      Object.defineProperty(window, "parent", {
        configurable: true,
        value: {
          postMessage(message) {
            if (message.penpal === "syn") {
              const response = new MessageEvent("message", {
                origin: location.origin,
                data: { penpal: "synAck", methodNames: ["openFileManager"] },
              });
              Object.defineProperty(response, "source", { value: window.parent });
              window.dispatchEvent(response);
            } else if (message.penpal === "call") {
              window.__openedNativeDirs.push(message);
              const response = new MessageEvent("message", {
                origin: location.origin,
                data: { penpal: "reply", id: message.id, resolution: "fulfilled", returnValue: null },
              });
              Object.defineProperty(response, "source", { value: window.parent });
              window.dispatchEvent(response);
            }
          },
        },
      });
    },
    initScriptArgs: { state, search },
  });
  await page.goto(origin + prefix);
  await expect.poll(() => fixtureState.projectDirs).toEqual([{ path: "/vol1/work" }]);
  assert.equal(await page.evaluate(() => localStorage.getItem("qwenpaw.auth-result.v1")), null);
  assert.deepEqual(fixtureState.projectWrites, ['PUT']);
  await expect(page.locator("#authorizedDirsList")).toHaveCount(0);
  await page.locator('[data-section="authorization"]').click();
  await expect(page.locator("#authorizedDirsList")).toContainText("/vol1/work");
  await page.getByRole("button", { name: "打开目录", exact: true }).click();
  const opened = await page.evaluate(() => window.__openedNativeDirs);
  assert.deepEqual(opened.map(call => ({ methodName: call.methodName, args: call.args })), [
    { methodName: "openFileManager", args: ["/vol1/work"] },
  ]);
});

browserTest("native directory open reports the bridge result instead of claiming success", async t => {
  const state = "native-open-failure";
  const search = `?status=success&method=pickUserFile&state=${state}&path=%5B%22%2Fvol1%2Fwork%22%5D`;
  const { page } = await fixture(t, {
    status: runningStatus,
    initScript: ({ state, search }) => {
      localStorage.setItem("qwenpaw.auth-result.v1", JSON.stringify({
        state,
        result: { status: "success", error: "", method: "pickUserFile", state, path: ["/vol1/work"] },
        search,
        ts: Date.now(),
      }));
      window.__openCalls = [];
      Object.defineProperty(window, "parent", {
        configurable: true,
        value: {
          postMessage(message) {
            if (message.penpal === "syn") {
              const response = new MessageEvent("message", {
                origin: location.origin,
                data: { penpal: "synAck", methodNames: ["openFileManager"] },
              });
              Object.defineProperty(response, "source", { value: window.parent });
              window.dispatchEvent(response);
            } else if (message.penpal === "call") {
              window.__openCalls.push(message);
              const response = new MessageEvent("message", {
                origin: location.origin,
                data: {
                  penpal: "reply",
                  id: message.id,
                  resolution: "rejected",
                  returnValueIsError: true,
                  returnValue: { message: "E_UNSUPPORTED" },
                },
              });
              Object.defineProperty(response, "source", { value: window.parent });
              window.dispatchEvent(response);
            }
          },
        },
      });
    },
    initScriptArgs: { state, search },
  });
  await page.goto(origin + prefix + "#authorization");
  await page.getByRole("button", { name: "打开目录", exact: true }).click();
  await expect(page.locator("#authorizedDirsStatus")).toContainText("E_UNSUPPORTED");
  await expect(page.locator("#authorizedDirsStatus")).toHaveAttribute("data-error", "true");
  await expect(page.locator("#authorizedDirsStatus")).not.toContainText("已请求飞牛打开文件管理器");
  const calls = await page.evaluate(() => window.__openCalls);
  assert.deepEqual(calls.map(call => ({ methodName: call.methodName, args: call.args })), [
    { methodName: "openFileManager", args: ["/vol1/work"] },
  ]);
});

browserTest("mobile directory open uses the TrimApp Flutter envelope and app API version", async t => {
  const { page } = await fixture(t, {
    status: runningStatus,
    projectDirs: [{ path: "/vol1/work" }],
    userAgent: "Mozilla/5.0 FNAppType/Android FNAppVer/1.38.2",
    initScript: () => {
      window.__openCalls = [];
      window.flutter_inappwebview = {
        _platformReady: true,
        callHandler(name, path) {
          window.__openCalls.push({ name, path });
          if (name === "getAppMessage") {
            return Promise.resolve(JSON.stringify({ result: JSON.stringify({ appApi: "v1.0" }) }));
          }
          if (name === "openFileManager") {
            return Promise.resolve(JSON.stringify({ result: JSON.stringify(null) }));
          }
          return Promise.resolve(null);
        },
      };
    },
  });
  await page.goto(origin + prefix + "#authorization");
  await page.getByRole("button", { name: "打开目录", exact: true }).click();
  await expect(page.locator("#authorizedDirsStatus")).toContainText("openFileManager 返回：null");
  assert.deepEqual(await page.evaluate(() => window.__openCalls), [
    { name: "getAppMessage", path: undefined },
    { name: "openFileManager", path: "/vol1/work" },
  ]);
});

browserTest("mobile directory open reports host appMessage when platform config cannot initialize", async t => {
  const { page } = await fixture(t, {
    status: runningStatus,
    projectDirs: [{ path: "/vol1/work" }],
    userAgent: "Mozilla/5.0 FNAppType/Android FNAppVer/1.38.2",
    initScript: () => {
      window.__openCalls = [];
      window.flutter_inappwebview = {
        _platformReady: true,
        callHandler(name, path) {
          window.__openCalls.push({ name, path });
          return Promise.resolve(null);
        },
      };
    },
  });
  await page.goto(origin + prefix + "#authorization");
  await page.getByRole("button", { name: "打开目录", exact: true }).click();
  await expect(page.locator("#authorizedDirsStatus")).toContainText("openFileManager requires appApi >= v1.0");
  await expect(page.locator("#authorizedDirsStatus")).toContainText("getAppMessage=null");
  assert.deepEqual(await page.evaluate(() => window.__openCalls), [
    { name: "getAppMessage", path: undefined },
    { name: "getAppMessage", path: undefined },
  ]);
});

browserTest("mobile section anchors leave the header in view on first load", async t => {
  for (const hash of ['', '#configuration']) {
    const { page } = await fixture(t, { viewport: { width: 360, height: 720 }, status: runningStatus });
    await page.goto(origin + prefix + hash);
    await expect(page.locator(hash || '#overview')).toBeVisible();
    assert.ok((await box(page.locator('header'))).y >= 0, `clipped header on ${hash || 'overview'}`);
  }
});

browserTest("legacy version deep links open deployment inside overview", async t => {
  const { page } = await fixture(t, { viewport: { width: 375, height: 812 } });
  await page.goto(origin + prefix + "#version");
  await expect(page.locator("#overview")).toBeVisible();
  await expect(page.locator("#btnUpgradeAction")).toBeVisible();
  await expect(page.locator("#configuration")).toBeHidden();
  await expect(page.locator("#authorization")).toBeHidden();
  await expect(page.locator('#mobileSectionNav [data-section="overview"]')).toHaveAttribute("aria-current", "page");
  assert.equal(await page.evaluate(() => location.hash), "#version");
});

browserTest('history failing after entering logs releases the subscription and shows the single-page fallback', async t => {
  const { page, state } = await fixture(t, { status: runningStatus, initScript: installStatusEventHost });
  const errors = [];
  page.on('pageerror', error => errors.push(error.message));
  await page.goto(origin + prefix + '#logs');
  await expect(page.locator('#logTerminal')).toContainText('原始服务日志');
  await page.evaluate(() => {
    history.replaceState = () => { throw new Error('blocked history'); };
    location.hash = '#unknown';
  });
  await expect(page.locator('#overview')).toBeVisible();
  await expect(page.locator('#logs')).toBeVisible();
  await expect(page.locator('#btnChangeServicePort')).toBeVisible();
  await expect(page.locator('#authorizedDirsList')).toBeVisible();
  await expect(page.locator('#mobileSectionNav [aria-current]')).toHaveCount(0);
  assert.equal(await page.evaluate(() => window.EventSource.instances.filter(s => !s.closed && s.url.includes('watch=logs')).length), 0);
  assert.deepEqual(state.liveLogQueries, [2000]);
  assert.deepEqual(errors, []);
});

browserTest('blocked pushState leaves native anchors and manual log reads available', async t => {
  const { page, state } = await fixture(t, { status: runningStatus, initScript: installStatusEventHost });
  await page.goto(origin + prefix + '#overview');
  await page.evaluate(() => { history.pushState = () => { throw new Error('blocked history'); }; });
  await page.getByRole('link', { name: '配置', exact: true }).click();
  await expect(page).toHaveURL(/#configuration$/);
  await page.getByRole('link', { name: '日志', exact: true }).click();
  await expect(page).toHaveURL(/#logs$/);
  assert.deepEqual(state.liveLogQueries, []);
  await openLogTools(page);
  await page.getByRole('button', { name: '刷新日志' }).click();
  await expect(page.locator('#logTerminal')).toContainText('原始服务日志');
  assert.deepEqual(state.liveLogQueries, [2000]);
  assert.equal(await page.evaluate(() => window.EventSource.instances.filter(s => !s.closed && s.url.includes('watch=logs')).length), 0);
});

browserTest('version and log history keep title, active link, focus and reads in sync', async t => {
  const { page, state } = await fixture(t, { status: runningStatus, initScript: installStatusEventHost });
  await page.goto(origin + prefix + '#version');
  const active = page.locator('#mobileSectionNav a[aria-current="page"] .desktop-nav-label');
  await expect(active).toHaveText('概览');
  await expect(page.locator('#sectionTitle')).toHaveText('概览');
  assert.deepEqual(state.liveLogQueries, []);
  await page.getByRole('link', {name:'日志', exact:true}).focus();
  await page.keyboard.press('Enter');
  await expect(page.locator('#logs')).toBeFocused();
  await expect(page.locator('#sectionTitle')).toHaveText('日志');
  await expect(active).toHaveText('日志');
  await expect(page.locator('#logTerminal')).toContainText('原始服务日志');
  await page.goBack();
  await expect(page.locator('#version')).toBeFocused();
  await expect(active).toHaveText('概览');
  await expect(page.locator('#sectionTitle')).toHaveText('概览');
  assert.deepEqual(state.liveLogQueries, [2000]);
  await page.goForward();
  await expect(page.locator('#logs')).toBeFocused();
  await expect(active).toHaveText('日志');
  await expect.poll(() => state.liveLogQueries).toEqual([2000,100]);
  assert.equal(state.requestPaths.filter(r => r.path === 'kernel/versions').length, 1);
});

browserTest("mobile section deep links and hash changes select the matching panel", async t => {
  const { page } = await fixture(t, { viewport: { width: 375, height: 812 } });
  await page.goto(origin + prefix + "#configuration");
  await expect(page.locator("#configuration")).toBeVisible();
  await expect(page.locator('#mobileSectionNav [data-section="configuration"]')).toHaveAttribute("aria-current", "page");

  await page.evaluate(() => { location.hash = "#logs"; });
  await expect(page.locator("#logs")).toBeVisible();
  await expect(page.locator('#mobileSectionNav [data-section="logs"]')).toHaveAttribute("aria-current", "page");
  await page.evaluate(() => { location.hash = "#not-a-section"; });
  await expect(page.locator("#overview")).toBeVisible();
  await expect(page.locator('#mobileSectionNav [data-section="overview"]')).toHaveAttribute("aria-current", "page");
  assert.equal(await page.evaluate(() => location.hash), "#overview");
});

browserTest("section selection keeps desktop content available after resizing", async t => {
  const { page } = await fixture(t, { viewport: { width: 375, height: 812 } });
  await page.goto(origin + prefix + "#version");
  await page.setViewportSize({ width: 1200, height: 800 });
  await expect(page.locator("#mobileSectionNav")).toBeVisible();
  await expect(page.locator("#overview")).toBeVisible();
  await expect(page.locator("#btnUpgradeAction")).toBeVisible();
  for (const section of ["configuration", "authorization", "logs"]) {
    await expect(page.locator(`#${section}`)).toBeHidden();
  }
  await page.setViewportSize({ width: 375, height: 812 });
  await expect(page.locator("#mobileSectionNav")).toBeVisible();
  await expect(page.locator("#overview")).toBeVisible();
  await expect(page.locator("#btnUpgradeAction")).toBeVisible();
  await expect(page.locator("#configuration")).toBeHidden();
  await expect(page.locator('#mobileSectionNav [data-section="overview"]')).toHaveAttribute("aria-current", "page");
});

for (const [name, options] of [
  ["JavaScript is disabled", { javaScriptEnabled: false }],
  ["navigation initialization fails", { initScript: () => {
    history.replaceState = () => { throw new Error("blocked history"); };
  } }],
]) {
  browserTest(`all sections remain visible when ${name}`, async t => {
    const { page } = await fixture(t, { viewport: { width: 390, height: 844 }, ...options });
    await page.goto(origin + prefix);
    await expect(page.locator("html")).not.toHaveAttribute("data-mobile-section");
    await expect(page.locator("#mobileSectionNav")).toBeVisible();
    for (const section of ["overview", "configuration", "authorization", "logs"]) {
      await expect(page.locator(`#${section}`)).toBeVisible();
    }
    await page.locator('#mobileSectionNav [data-section="overview"]').click();
    await expect(page.locator("html")).not.toHaveAttribute("data-mobile-section");
    for (const section of ["overview", "configuration", "authorization", "logs"]) {
      await expect(page.locator(`#${section}`)).toBeVisible();
    }
  });
}

browserTest("mobile section switches preserve the active install poll and never resubmit", async t => {
  const { page, state } = await fixture(t, {
    viewport: { width: 390, height: 844 },
    initScript: () => {
      const audit = window.navigationAudit = { fetches: 0, timers: [] };
      const originalFetch = window.fetch;
      window.fetch = (...args) => { audit.fetches++; return originalFetch(...args); };
      const originalSetInterval = window.setInterval;
      const originalClearInterval = window.clearInterval;
      window.setInterval = (...args) => {
        const id = originalSetInterval(...args);
        audit.timers.push({ action: "set", id, delay: args[1] });
        return id;
      };
      window.clearInterval = id => { audit.timers.push({ action: "clear", id }); originalClearInterval(id); };
    },
  });
  await page.goto(origin + prefix);
  await page.locator('#mobileSectionNav [data-section="overview"]').click();
  await openInstall(page);
  await page.locator("#btnUpMinimize").click();
  await expect.poll(() => state.statusPolls).toBeGreaterThan(0);

  const result = await page.evaluate(() => {
    const audit = window.navigationAudit;
    const before = { fetches: audit.fetches, timers: audit.timers.length, history: history.length };
    const activePoll = audit.timers.findLast(event => event.action === "set" && event.delay === 800);
    for (const section of ["configuration", "authorization", "logs", "overview", "overview"]) {
      document.querySelector(`#mobileSectionNav [data-section="${section}"]`).click();
    }
    return {
      activePoll,
      fetches: audit.fetches - before.fetches,
      timers: audit.timers.slice(before.timers),
      historyEntries: history.length - before.history,
    };
  });
  assert.ok(result.activePoll);
  await expect(page.locator("#overview")).toBeVisible();
  assert.deepEqual(result.timers.map(e => [e.action, e.delay]), [["set", 15000], ["clear", undefined]]);
  assert.equal(result.timers[0].id, result.timers[1].id);
  assert.equal(result.historyEntries, 4);
  const polls = state.statusPolls;
  await expect.poll(() => state.statusPolls).toBeGreaterThan(polls);
  assert.equal(state.posts.filter(post => post.path === "kernel/install").length, 1);
});

browserTest("port modals keep empty and out-of-range input open inline without precheck or POST", async t => {
  const { page, state } = await fixture(t, { status: runningStatus });
  await page.goto(origin + prefix + "#configuration");
  await expect(page.locator("#btnChangeServicePort")).toBeEnabled();
  await page.locator("#btnChangeServicePort").click();
  const input = page.locator("#modalInput");
  for (const bad of ["", "80", "1023", "65536", "abc"]) {
    await input.fill(bad);
    await page.locator("#modalConfirmBtn").click();
    await expect(page.locator("#customModal")).toHaveClass(/active/);
    await expect(page.locator("#modalFieldError")).toBeVisible();
    await expect(page.locator("#modalFieldError")).toContainText("端口无效");
    await expect(input).toHaveAttribute("aria-invalid", "true");
  }
  assert.deepEqual(state.portChecksSeen, []);
  assert.equal(state.posts.filter(post => post.path === "port").length, 0);
  await page.locator("#modalCancelBtn").click();
  await expect(page.locator("#customModal")).not.toHaveClass(/active/);

  await page.getByRole("button", { name: "修改反代端口" }).click();
  await input.fill("100");
  await page.locator("#modalConfirmBtn").click();
  await expect(page.locator("#customModal")).toHaveClass(/active/);
  await expect(page.locator("#modalFieldError")).toContainText("端口无效");
  assert.deepEqual(state.portChecksSeen, []);
  assert.equal(state.posts.filter(post => post.path === "web-proxy/port").length, 0);
});

browserTest("precheck business conflicts keep the dialog open with an inline hint and never POST", async t => {
  const supervisorConflictPort = 19331;
  const { page, state } = await fixture(t, {
    status: runningStatus,
    portChecks: {
      [`kernel:${supervisorConflictPort}`]: {
        status: 400,
        body: { ok: false, success: false, code: "supervisor_port_in_use", port: String(supervisorConflictPort), message: "中文后端文案" },
      },
      "web-proxy:19332": {
        status: 400,
        body: { ok: false, success: false, code: "kernel_port_in_use", port: "19332", message: "中文后端文案" },
      },
    },
  });
  await page.goto(origin + prefix + "#configuration");
  await expect(page.locator("#btnChangeServicePort")).toBeEnabled();
  await page.locator("#btnChangeServicePort").click();
  await page.locator("#modalInput").fill(String(supervisorConflictPort));
  await page.locator("#modalConfirmBtn").click();
  await expect(page.locator("#customModal")).toHaveClass(/active/);
  await expect(page.locator("#modalFieldError")).toHaveText(`端口 ${supervisorConflictPort} 已被管理控制台占用，请改用 0 或空闲端口`);
  await expect(page.locator("#modalInput")).toHaveAttribute("aria-invalid", "true");
  await expect(page.locator("#toast")).not.toHaveClass(/\bshow\b/);
  assert.deepEqual(state.portChecksSeen, [{ method: "GET", port: supervisorConflictPort, target: "kernel" }]);
  assert.equal(state.posts.length, 0);
  await page.locator("#modalCancelBtn").click();
  await expect(page.locator("#customModal")).not.toHaveClass(/active/);

  await page.getByRole("button", { name: "修改反代端口" }).click();
  await page.locator("#modalInput").fill("19332");
  await page.locator("#modalConfirmBtn").click();
  await expect(page.locator("#customModal")).toHaveClass(/active/);
  await expect(page.locator("#modalFieldError")).toHaveText("端口 19332 已被 QwenPaw 内核占用，请改用 0 或空闲端口");
  assert.equal(state.posts.length, 0);
});

browserTest("precheck network failure and 503 give honest retry hint inside the dialog", async t => {
  const { page, state } = await fixture(t, {
    status: runningStatus,
    portChecks: {
      "kernel:19333": { networkError: true },
      "kernel:19334": { status: 503, body: { success: false, message: "内部中文错误" } },
    },
  });
  await page.goto(origin + prefix + "#configuration");
  await expect(page.locator("#btnChangeServicePort")).toBeEnabled();
  for (const port of [19333, 19334]) {
    await page.locator("#btnChangeServicePort").click();
    await page.locator("#modalInput").fill(String(port));
    await page.locator("#modalConfirmBtn").click();
    await expect(page.locator("#customModal")).toHaveClass(/active/);
    await expect(page.locator("#modalFieldError")).toContainText(`暂时无法校验端口 ${port}`);
    await expect(page.locator("#modalFieldError")).not.toContainText("已被管理控制台占用");
    await page.locator("#modalCancelBtn").click();
    await expect(page.locator("#customModal")).not.toHaveClass(/active/);
  }
  assert.equal(state.posts.length, 0);
});

browserTest("English UI localizes precheck conflict and retry messages without Chinese fallback", async t => {
  const { page } = await fixture(t, {
    locale: "en-US",
    status: runningStatus,
    portChecks: {
      "kernel:19335": { status: 400, body: { ok: false, success: false, code: "supervisor_port_in_use", message: "端口已被管理控制台占用" } },
      "kernel:19336": { networkError: true },
    },
  });
  await page.goto(origin + prefix + "#configuration");
  await expect(page.locator("#btnChangeServicePort")).toBeEnabled();
  await page.locator("#btnChangeServicePort").click();
  await expect(page.locator("#modalInput")).toBeVisible();
  await page.locator("#modalInput").fill("80");
  await page.locator("#modalConfirmBtn").click();
  const inlineEn = await page.locator("#modalFieldError").textContent();
  assert.ok(inlineEn && /port/i.test(inlineEn) && !/[\u4e00-\u9fff]/.test(inlineEn), inlineEn);
  await page.locator("#modalCancelBtn").click();

  for (const [port, expected] of [
    [19335, "Port 19335 is already in use by the management console. Use 0 or another available port instead."],
    [19336, "Could not verify port 19336 right now. Check the connection and try again later (no port settings were changed)."],
  ]) {
    await page.locator("#btnChangeServicePort").click();
    await page.locator("#modalInput").fill(String(port));
    await page.locator("#modalConfirmBtn").click();
    await expect(page.locator("#modalFieldError")).toHaveText(expected);
    assert.equal(/[\u4e00-\u9fff]/.test(await page.locator("#modalFieldError").textContent()), false);
    await expect(page.locator("#customModal")).toHaveClass(/active/);
    await page.locator("#modalCancelBtn").click();
    await expect(page.locator("#customModal")).not.toHaveClass(/active/);
  }
});

browserTest("previously retired service ports pass validation and submit", async t => {
  const { page, state } = await fixture(t, { viewport: desktop, status: runningStatus });
  await page.goto(origin + prefix);
  await expect(page.locator("#statusCardMount .status-text")).toHaveText("运行中");
  await page.locator('[data-section="configuration"]').click();
  for (const [index, port] of [19090, 19091].entries()) {
    await page.locator("#btnChangeServicePort").click();
    await page.locator("#customModal.active #modalInput").fill(String(port));
    await page.locator("#customModal.active #modalConfirmBtn").click();
    // 单弹窗提交后直接保存：等这次写入落地，而不是等上一条提示消失。
    await expect.poll(() => state.posts.filter(post => post.path === "port").length).toBe(index + 1);
    await expect(page.locator("#toast")).toContainText("端口设置已应用，正在重启并刷新实际端口");
  }
  assert.deepEqual(state.posts.filter(post => post.path === "port").map(post => post.body.port), [19090, 19091]);
});

browserTest("kernel port supports automatic assignment and custom fixed values", async t => {
  const { page, state } = await fixture(t, { status: { ...runningStatus, port: 0 } });
  await page.goto(origin + prefix + "#configuration");
  await expect(page.locator("#valPort")).toHaveText("自动分配");
  await page.locator("#btnChangeServicePort").click();
  await expect(page.locator("#modalInput")).toHaveValue("0");
  await page.locator("#modalInput").fill("19090");
  await page.locator("#modalConfirmBtn").click();
  await expect(page.locator("#toast")).toContainText("端口设置已应用");

  state.status = { ...runningStatus };
  await page.evaluate(() => window.fetchStatus());
  await expect(page.locator("#valPort")).toHaveText("18088");
  await page.locator("#btnChangeServicePort").click();
  await page.locator("#modalInput").fill("0");
  await expect(page.locator("#modalMessage")).toContainText("自动选择");
  await page.locator("#modalConfirmBtn").click();
  await expect.poll(() => state.posts.filter(post => post.path === "port").length).toBe(2);
  assert.deepEqual(state.posts.filter(post => post.path === "port").map(post => post.body.port), [19090, 0]);
});

browserTest("unreachable status clears stale overview values until a fresh snapshot arrives", async t => {
  const { page, state } = await fixture(t, { viewport: desktop, status: runningStatus });
  await page.goto(origin + prefix);
  await expect(page.locator("#overviewPid")).toHaveText("421");
  await expect(page.locator("#overviewVersion")).toHaveText("2.0.0");
  await expect(page.locator("#overviewPort")).toHaveText("18088");
  await expect(page.locator("#overviewAuth")).toContainText("需要密码");

  state.statusCode = 503;
  await page.evaluate(() => window.fetchStatus());
  await expect(page.locator("#statusBadge")).toContainText("状态不可达");
  for (const selector of ["#overviewPid", "#overviewVersion", "#overviewPort", "#overviewAuth"]) {
    await expect(page.locator(selector)).toHaveText("—");
  }
  await page.locator('[data-section="configuration"]').click();
  await expect(page.locator("#valPort")).toHaveText("无法获取");
  await expect(page.locator("#valAdminStatus")).toHaveText("无法获取");
  await expect(page.locator("#statusCardMount .status-description")).toContainText("HTTP 503");
  await expect(page.locator("#btnChangeServicePort")).toBeDisabled();
  await page.locator("#btnChangeServicePort").dispatchEvent("click");
  await expect(page.locator("#customModal")).not.toHaveClass(/active/);
  await expect(page.locator("#settingsActionError")).toContainText("服务状态尚未同步");
  assert.equal(state.posts.filter(post => post.path === "port").length, 0);

  state.statusCode = 200;
  await page.evaluate(() => window.fetchStatus());
  await expect(page.locator("#overviewPid")).toHaveText("421");
  await expect(page.locator("#overviewVersion")).toHaveText("2.0.0");
  await expect(page.locator("#overviewPort")).toHaveText("18088");
  await expect(page.locator("#overviewAuth")).toContainText("需要密码");
});

browserTest("unreachable status stays disabled across delayed version loads and selections, then recovers", async t => {
  let release;
  const versionsHeld = new Promise(resolve => { release = resolve; });
  const { page, state } = await fixture(t, { statusCode: 503, versionsHeld });
  t.after(() => release());
  await page.goto(origin + prefix + "#version");
  await expect(page.locator("#statusBadge")).toContainText("状态不可达");
  release();
  await expect(page.locator("#targetVersion")).toContainText("2.0.0");
  await expect(page.locator("#btnUpgradeAction")).toBeDisabled();
  await pickVersion(page, "2.0.0");
  await expect(page.locator("#btnUpgradeAction")).toBeDisabled();
  state.statusCode = 200;
  await page.evaluate(() => window.fetchStatus());
  await expect(page.locator("#btnUpgradeAction")).toBeEnabled();
  await page.locator("#btnUpgradeAction").click();
  state.statusCode = 503;
  await page.evaluate(() => window.fetchStatus());
  await expect(page.locator("#statusBadge")).toContainText("状态不可达");
  await page.locator("#modalConfirmBtn").click();
  assert.equal(state.posts.filter(post => post.path === "kernel/install").length, 0);
});

browserTest("unknown proxy scope cannot be silently sent as private when changing the port", async t => {
  const { page, state } = await fixture(t, { proxy: { port: 43126 }, proxyStatus: 200 });
  await page.goto(origin + prefix + "#configuration");
  await expect(page.locator("#valWebProxyPort")).toHaveText("43126");
  await expect(page.locator("#webProxyPublic")).toBeDisabled();
  assert.equal(await page.locator("#webProxyPublic").evaluate(el => el.indeterminate), true);
  await expect(page.getByRole("button", { name: "修改反代端口" })).toHaveCount(0);
  await expect(page.locator('#retryWebProxyPort')).toBeEnabled();
  await expect(page.locator("#customModal")).not.toHaveClass(/active/);
  assert.equal(state.posts.length, 0);
  state.proxy = { port: 43126, public: true };
  state.proxyStatus = 200;
  await page.reload();
  await expect(page.locator("#webProxyPublic")).toBeEnabled();
  await expect(page.locator("#webProxyPublic")).toBeChecked();
  await page.getByRole("button", { name: "修改反代端口" }).click();
  await page.locator("#modalInput").fill("43127");
  await page.locator("#modalConfirmBtn").click();
  await expect.poll(() => state.posts.length).toBe(1);
  assert.deepEqual(state.posts[0].body, { port: 43127, public: true });
  assert.equal(state.posts[0].csrf, "test-token");
});

browserTest("temporary auth probe failure preserves proxy settings and localizes the recovery hint", async t => {
  const { page, state } = await fixture(t);
  let attempts = 0;
  await page.route(`**${prefix}api/web-proxy/port`, async route => {
    if (route.request().method() !== 'POST') return route.fallback();
    attempts++;
    assert.deepEqual(route.request().postDataJSON(), { port: 43126, public: true });
    return route.fulfill({ status: 503, contentType: 'application/json', body: JSON.stringify({
      success: false, code: 'web_proxy_auth_unavailable', message: 'backend fallback',
    }) });
  });
  await page.goto(origin + prefix + '#configuration');
  for (const english of [false, true]) {
    if (english) await page.locator('#localeToggleBtn').click();
    await expect(page.locator('#webProxyPublic')).toBeEnabled();
    await page.locator('#webProxyPublic').check();
    await page.locator('#modalConfirmBtn').click();
    await expect(page.locator('#settingsActionError')).toContainText(english
      ? 'authentication status is temporarily unavailable'
      : '暂时无法确认 QwenPaw 鉴权状态');
    await expect(page.locator('#settingsActionError')).not.toContainText('backend fallback');
    await expect(page.locator('#webProxyPublic')).not.toBeChecked();
    await expect(page.locator('#webProxyPublic')).toBeEnabled();
    await expect(page.locator('#valWebProxyPort')).toHaveText('43126');
  }
  assert.equal(attempts, 2, 'failed settings must not be automatically replayed');
  assert.equal(state.proxy.public, false);
});

browserTest("unknown proxy port disables scope changes instead of requesting automatic reassignment", async t => {
  const { page, state } = await fixture(t, { proxy: { success: true, port: 0, public: false } });
  await page.goto(origin + prefix + "#configuration");
  await expect(page.locator("#valWebProxyPort")).toHaveText("读取失败");
  await expect(page.locator("#retryWebProxyPort")).toBeEnabled();
  await expect(page.locator("#proxyReadError")).toBeVisible();
  await expect(page.locator("#webProxyPublic")).toBeDisabled();
  await expect(page.locator("#webProxyPublic")).toHaveJSProperty("indeterminate", true);
  assert.equal(state.posts.length, 0);
});

browserTest("owned task remains reopenable in background and terminal without adopting other identities", async t => {
  const { page, state } = await fixture(t);
  await page.goto(origin + prefix);
  await expect(page.locator("#taskCenterButton")).toBeHidden();
  await openInstall(page);
  await expect(page.locator("#taskCenterButton")).toBeVisible();
  await expect(page.locator("#btnUpMinimize")).toBeFocused();
  await page.keyboard.press("Tab");
  await expect(page.locator("#btnUpMinimize")).toBeFocused();
  await page.keyboard.press("Shift+Tab");
  await expect(page.locator("#btnUpMinimize")).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(page.locator("#upgradeModal")).not.toHaveClass(/active/);
  await expect(page.locator("#btnUpgradeAction")).toBeFocused();
  await page.locator("#taskCenterButton").click();
  await expect(page.locator("#upgradeModal")).toHaveClass(/active/);
  await page.locator("#btnUpMinimize").click();
  state.install = { ...state.install, upgrading: false, running: false, phase: "done" };
  await pollNow(page, state);
  await expect(page.locator("#upTitle")).toContainText("顺利完成");
  await page.locator("#taskCenterButton").click();
  await expect(page.locator("#upTitle")).toContainText("顺利完成");
  await page.locator("#btnUpClose").click();
  await expect(page.locator("#taskCenterButton")).toBeFocused();
  await page.locator("#taskCenterButton").click();
  await expect(page.locator("#upTitle")).toContainText("顺利完成");
  assert.equal(state.posts.filter(post => post.path === "kernel/install").length, 1);
  assert.ok(state.logQueries.every(query => query.seq === "42" && query.instance === "worker-a"));
});

browserTest("version, archive, mirror and running-task controls work with keyboard and expose semantics", async t => {
  const { page, state } = await fixture(t);
  state.status.install.running = true;
  state.install = { success: true, upgrading: true, running: true, seq: 42, instance: "worker-a", phase: "installing" };
  await page.goto(origin + prefix + "#version");
  const picker = page.locator('#targetVersion');
  await expect(picker).toBeEnabled();
  await picker.focus(); await page.keyboard.press('ArrowDown');
  await page.keyboard.press('End'); await page.keyboard.press('Enter');
  await expect(page.locator("#btnUpgradeAction")).toContainText("1.9.0");
  await page.locator("#mirrorToggleBtn").click();
  const mirror = page.locator("#mirrorDropdown .history-item").first();
  await mirror.focus();
  await page.keyboard.press("Enter");
  await expect.poll(() => state.posts.some(post => post.path === "mirror")).toBe(true);
  const tip = page.locator("#installRunningTip");
  await expect(tip).toBeVisible();
  await tip.focus();
  await page.keyboard.press("Enter");
  await expect(page.locator("#upgradeModal")).toHaveClass(/active/);
  assert.equal(state.posts.filter(post => post.path === "kernel/install").length, 0);
});

for (const [theme, uiStyle, change] of [
  ['light', 'fnos', { instance: 'worker-b' }], ['dark', 'fnos', { seq: 43 }],
  ['light', 'miuix', { request_id: 'another-tab' }], ['dark', 'miuix', { instance: 'worker-b' }],
]) {
  browserTest(`lost install receipt stops on a different task in ${theme} ${uiStyle}`, async t => {
    const { page, state } = await fixture(t, {
      viewport: { width: 360, height: 740 }, uiStyle, dropInstallReceipt: true,
      initScript: theme => localStorage.setItem('qwenpaw_theme_v2', theme), initScriptArgs: theme,
    });
    await page.goto(origin + prefix + '#version');
    await openInstall(page);
    await expect.poll(() => state.install.seq).toBe(42);
    state.install = { ...state.install, ...change, phase: 'done', upgrading: false, running: false };
    await expect(page.locator('#upTitle[role="status"]')).toContainText('无法确认');
    await expect(page.locator('#upSubTitle')).toContainText('不匹配');
    await expect(page.locator('#upDoneIcon polyline')).toHaveCount(0);
    await expect(page.locator('#upTerminal')).toHaveCount(0);
    await expect(page.locator('#btnUpClose')).toBeInViewport();
    assert.equal(await page.evaluate(() => sessionStorage.getItem('qwenpaw.install-task.v1')), null);
    assert.equal(state.posts.filter(post => post.path === 'kernel/install').length, 1);
    assert.equal(await page.evaluate(() => document.documentElement.scrollWidth > innerWidth), false);
    await page.screenshot({ path: join(screenshotDirectory, `task-mismatch-${theme}-${uiStyle}.png`) });
  });
}

browserTest('a lost receipt restores only the matching completed task on reload', async t => {
  const { page, state } = await fixture(t, { dropInstallReceipt: true });
  await page.goto(origin + prefix);
  await openInstall(page);
  await expect.poll(() => state.install.seq).toBe(42);
  state.install = { ...state.install, phase: 'done', upgrading: false, running: false, actual: '2.0.0' };
  await page.reload();
  await expect(page.locator('#upSubTitle')).toContainText('已安装：2.0.0');
  await expect(page.locator('#upDoneIcon polyline')).toBeVisible();
  assert.equal(state.posts.filter(post => post.path === 'kernel/install').length, 1);
});

browserTest("page reconstruction resumes only the stored task identity without another install POST", async t => {
  const { page, state } = await fixture(t);
  await page.goto(origin + prefix);
  await openInstall(page);
  await expect(page.locator("#taskCenterButton")).toBeVisible();
  await page.reload();
  await expect(page.locator("#upgradeModal")).toHaveClass(/active/);
  await expect(page.locator("#upTitle")).toContainText("QwenPaw 安装任务");
  assert.equal(state.posts.filter(post => post.path === "kernel/install").length, 1);
  await expect.poll(() => state.logQueries.length).toBeGreaterThan(0);
  assert.ok(state.logQueries.every(query => query.seq === "42" && query.instance === "worker-a"));
});

browserTest("install dialog manages scrolling, terminal focus and trigger restoration", async t => {
  const { page, state } = await fixture(t, { installLogs: Array.from({ length: 120 }, (_, i) => `install output ${i}`) });
  await page.goto(origin + prefix);
  await openInstall(page);
  await expect(page.locator('html')).toHaveClass(/upgrade-modal-open/);
  await expect(page.locator('#btnUpMinimize')).toBeFocused();
  const terminal = page.locator('#upTerminal');
  await expect(terminal).toContainText('install output 119');
  await expect.poll(() => terminal.evaluate(el => el.scrollHeight - el.clientHeight - el.scrollTop)).toBeLessThan(2);
  await terminal.evaluate(el => { el.scrollTop = 0; });
  state.installLogs.push('last install output');
  await pollNow(page, state);
  await expect(terminal).toContainText('last install output');
  await expect.poll(() => terminal.evaluate(el => el.scrollHeight - el.clientHeight - el.scrollTop)).toBeLessThan(2);
  state.install = { ...state.install, phase: 'done', upgrading: false, running: false };
  await pollNow(page, state);
  await expect(page.locator('#btnUpClose')).toBeFocused();
  await expect(page.locator('#btnUpMinimize')).toBeHidden();
  await page.keyboard.press('Escape');
  await expect(page.locator('html')).not.toHaveClass(/upgrade-modal-open/);
  await expect(page.locator('#btnUpgradeAction')).toBeFocused();
});

browserTest("reopening a terminal task refreshes logs written after completion", async t => {
  const { page, state } = await fixture(t, { installLogs: [] });
  await page.goto(origin + prefix);
  await openInstall(page);
  await expect(page.locator("#upTerminal")).toContainText("正在安装内核");
  state.install = { ...state.install, upgrading: false, running: false, phase: "done" };
  await pollNow(page, state);
  await expect(page.locator("#upTitle")).toContainText("顺利完成");
  await page.locator("#btnUpClose").click();
  state.installLogs = ["Successfully installed qwenpaw-2.0.0"];
  await page.locator("#taskCenterButton").click();
  await expect(page.locator("#upTerminal")).toContainText("Successfully installed qwenpaw-2.0.0");
});

browserTest("terminal completion replaces the running fallback when no install logs are returned", async t => {
  const { page, state } = await fixture(t, { installLogs: [] });
  await page.goto(origin + prefix);
  await openInstall(page);
  await expect(page.locator("#upTerminal")).toContainText("正在安装内核");
  state.install = { ...state.install, upgrading: false, running: false, phase: "done" };
  await pollNow(page, state);
  await expect(page.locator("#upTitle")).toContainText("顺利完成");
  await expect(page.locator("#upTerminal")).not.toContainText("正在安装内核");
  await expect(page.locator("#upTerminal")).toContainText("未获取到日志输出");
});

browserTest("after a version change the same target is a reinstall, not the old list's upgrade", async t => {
  const { page, state } = await fixture(t, {status: {...runningStatus}});
  state.versions.versions[0].action = 'upgrade';
  state.versions.versions[1].action = 'reinstall';
  await page.goto(origin + prefix + '#version');
  await pickVersion(page, '2.1.0b1');
  await expect(page.locator('#btnUpgradeAction')).toHaveText('执行更新至 v2.1.0b1');
  state.status = {...runningStatus, version: '2.1.0b1'};
  await page.evaluate(() => window.fetchStatus());
  await expect(page.locator('#btnUpgradeAction')).toHaveText('重新安装 v2.1.0b1');
  await pickVersion(page, '2.0.0');
  await expect(page.locator('#btnUpgradeAction')).toHaveText('降级至 v2.0.0');
});

browserTest("an owned terminal task updates the overview without waiting for SSE or closing the dialog", async t => {
  const { page, state } = await fixture(t);
  await page.goto(origin + prefix);
  await openInstall(page);
  state.status = { ...runningStatus };
  state.install = { ...state.install, upgrading: false, running: false, phase: 'done' };
  await expect(page.locator('#upTitle')).toContainText('顺利完成');
  await expect(page.locator('#statusCardMount .status-text')).toHaveText('运行中', {timeout: 4000});
  await expect(page.locator('#upgradeModal')).toHaveClass(/active/);
});

browserTest("terminal completion preserves received task output when the final log read is empty", async t => {
  const { page, state } = await fixture(t, { viewport: { width: 390, height: 844 } });
  await page.goto(origin + prefix);
  await page.locator('#mobileSectionNav a[data-section="overview"]').click();
  await openInstall(page);
  await page.locator("#btnUpMinimize").click();
  await page.locator("#taskCenterButton").click();
  await expect(page.locator("#upTerminal")).toContainText("本任务日志");
  // 此用例验证没有最终日志时的回退；非空的最新任务日志应优先显示。
  state.installLogs = [];
  state.install = { ...state.install, upgrading: false, running: false, phase: "done" };
  await pollNow(page, state);
  await expect(page.locator("#upTitle")).toContainText("顺利完成");
  await expect(page.locator("#upTerminal")).not.toContainText("正在安装内核");
  await expect(page.locator("#upTerminal")).toContainText("本任务日志");
});

browserTest("single-page fallback keeps overview uptime ticking without starting log reads", async t => {
  const { page, state } = await fixture(t, {
    status: { ...runningStatus, startAt: Math.floor(Date.now() / 1000) - 3665 },
    initScript: () => { history.replaceState = () => { throw new Error("blocked history"); }; },
  });
  await page.goto(origin + prefix);
  const metric = page.locator("#statusCardMount .stat").filter({ hasText: "运行时间" }).locator(".stat-value");
  await expect(metric).not.toHaveText("—");
  const initial = await metric.innerText();
  await expect.poll(() => metric.innerText(), { timeout: 3000 }).not.toBe(initial);
  assert.deepEqual(state.liveLogQueries, []);
});

browserTest("navigation initialization failure preserves working management controls", async t => {
  const { page, state } = await fixture(t, { viewport: { width: 390, height: 844 }, initScript: () => {
    history.replaceState = () => { throw new Error("blocked history"); };
  } });
  await page.goto(origin + prefix);
  await expect(page.locator("html")).not.toHaveAttribute("data-mobile-section");
  await openInstall(page);
  await expect.poll(() => state.posts.filter(post => post.path === "kernel/install").length).toBe(1);
});

for (const outcome of ["accepted", "rejected", "network-error"]) {
  browserTest(`late install ${outcome} cannot replace a subsequently attached task`, async t => {
    const { page, state } = await fixture(t);
    let release;
    const held = new Promise(resolve => { release = resolve; });
    t.after(() => release());
    await page.route("**/api/kernel/install", async route => {
      state.posts.push({ path: "kernel/install", body: route.request().postDataJSON() });
      state.install = { ...route.request().postDataJSON().task, success: true, upgrading: true, seq: 42, phase: "installing" };
      await held;
      if (outcome === "network-error") return route.abort("failed");
      return route.fulfill({ json: { success: outcome === "accepted", seq: 42, instance: "worker-a" } });
    });
    await page.goto(origin + prefix);
    await expect(page.locator("#btnUpgradeAction")).toBeEnabled();
    await page.evaluate(() => { window.pendingInstallRequest = window.checkOrUpgrade(); });
    await page.locator("#modalConfirmBtn").click();
    await expect.poll(() => state.posts.length).toBe(1);
    await page.locator("#btnUpMinimize").click();
    state.install = { ...state.install, seq: 43 };
    await page.evaluate(() => window.attachRunningInstall());
    const identity = () => page.evaluate(() => JSON.parse(sessionStorage.getItem("qwenpaw.install-task.v1")));
    await expect.poll(async () => (await identity())?.seq).toBe(43);
    release();
    await page.evaluate(() => window.pendingInstallRequest);
    assert.deepEqual(await identity(), { seq: 43, instance: "worker-a" });
    await expect(page.locator("#upgradeModal")).toHaveClass(/active/);
    assert.equal(state.posts.length, 1);
  });
}

browserTest("late status success and failure cannot overwrite a newer snapshot", async t => {
  const { page, state } = await fixture(t, { viewport: desktop, status: runningStatus });
  await page.goto(origin + prefix);
  await expect(page.locator("#overviewPid")).toHaveText("421");

  let releaseFailure;
  state.statusCode = 503;
  state.statusHeld = new Promise(resolve => { releaseFailure = resolve; });
  let requests = state.statusRequests;
  const staleFailure = page.evaluate(() => window.fetchStatus());
  await expect.poll(() => state.statusRequests).toBeGreaterThan(requests);
  state.statusCode = 200;
  state.status = { ...runningStatus, pid: 777 };
  await page.evaluate(() => window.fetchStatus());
  await expect(page.locator("#overviewPid")).toHaveText("777");
  releaseFailure();
  await staleFailure;
  await expect(page.locator("#overviewPid")).toHaveText("777");
  await expect(page.locator("#statusBadge")).toContainText("运行中");

  let releaseSuccess;
  state.status = { ...runningStatus, running: false, pid: 111 };
  state.statusHeld = new Promise(resolve => { releaseSuccess = resolve; });
  requests = state.statusRequests;
  const staleSuccess = page.evaluate(() => window.fetchStatus());
  await expect.poll(() => state.statusRequests).toBeGreaterThan(requests);
  state.status = { ...runningStatus, pid: 888 };
  await page.evaluate(() => window.fetchStatus());
  await expect(page.locator("#overviewPid")).toHaveText("888");
  releaseSuccess();
  await staleSuccess;
  await expect(page.locator("#overviewPid")).toHaveText("888");
  await expect(page.locator("#statusBadge")).toContainText("运行中");
});

browserTest("only the visible live log view subscribes to file changes and fetches the new tail", async t => {
  const { page, state } = await fixture(t, { status: runningStatus, initScript: installStatusEventHost });
  await page.goto(origin + prefix + '#logs');
  await expect(page.locator('#logTerminal')).toContainText('原始服务日志');
  assert.equal(await page.evaluate(() => window.EventSource.instances.at(-1).url), '/app/qwenpaw/api/events?watch=logs');
  state.logs.push('新增服务日志');
  await page.evaluate(() => window.EventSource.instances.at(-1).emit('log-change', ''));
  await expect(page.locator('#logTerminal')).toContainText('新增服务日志');
  await openLogTools(page);
  await page.locator('#autoRefreshCheck').uncheck();
  assert.equal(await page.evaluate(() => window.EventSource.instances.at(-1).url), '/app/qwenpaw/api/events');
  const before = state.liveLogQueries.length;
  await page.evaluate(() => window.EventSource.instances.find(s => s.url.endsWith('watch=logs')).emit('log-change', ''));
  assert.equal(state.liveLogQueries.length, before);
});

browserTest("initial and later SSE snapshots update the dashboard without another status GET", async t => {
  const { page, state } = await fixture(t, { status: runningStatus, initScript: installStatusEventHost });
  await page.goto(origin + prefix);
  await expect(page.locator("#statusBadge")).toContainText("运行中");
  assert.equal(await page.evaluate(() => window.EventSource.instances[0].url), "/app/qwenpaw/api/events?watch=metrics");
  assert.equal(state.statusRequests, 1, "keep the initial status GET");
  await emitSnapshot(page, { ...runningStatus, pid: "777" });
  await expect(page.locator("#overviewPid")).toHaveText("777");
  const cpu = page.locator('#statusCardMount .stat-value').first();
  const sample = { pid:777, startAt:runningStatus.startAt, cpu:17.3, memKB:2048 };
  await page.evaluate(m => window.EventSource.instances[0].emit('metrics', JSON.stringify(m)), sample);
  await expect(cpu).toHaveText('17.3%');
  await page.evaluate(m => window.EventSource.instances[0].emit('metrics', JSON.stringify(m)), {...sample, startAt:1, cpu:99});
  await expect(cpu).toHaveText('17.3%');
  const stopped = { ...runningStatus, running: false, pid: "0", startAt: 0, cpu: 0, memKB: 0 };
  await emitSnapshot(page, stopped);
  await expect(page.locator("#statusBadge")).toContainText("已停止", { timeout: 500 });
  await expect(page.locator("#btnStartService")).toBeVisible();
  assert.equal(state.statusRequests, 1, "snapshot contents must be used even when GET would still report running");
});

for (const outcome of ["success", "failure"]) {
  browserTest(`SSE wins over an in-flight status GET ${outcome}`, async t => {
    const { page, state } = await fixture(t, { status: runningStatus, initScript: installStatusEventHost });
    await page.goto(origin + prefix);
    await expect(page.locator("#overviewPid")).toHaveText("421");
    let release;
    state.statusCode = outcome === "failure" ? 503 : 200;
    state.status = { ...runningStatus, running: false, pid: "0" };
    state.statusHeld = new Promise(resolve => { release = resolve; });
    t.after(() => release());
    const requests = state.statusRequests;
    await page.evaluate(() => { window.pendingStatus = window.fetchStatus(); });
    await expect.poll(() => state.statusRequests).toBe(requests + 1);
    await emitSnapshot(page, { ...runningStatus, pid: "888" });
    await expect(page.locator("#overviewPid")).toHaveText("888");
    assert.equal(state.statusRequests, requests + 1);
    release();
    await page.evaluate(() => window.pendingStatus);
    await expect(page.locator("#overviewPid")).toHaveText("888");
    await expect(page.locator("#statusBadge")).toContainText("运行中");
  });
}

browserTest("malformed SSE bursts recover once and cannot turn unknown data into a stopped service", async t => {
  const { page, state } = await fixture(t, { status: runningStatus, initScript: installStatusEventHost });
  const pageErrors = [];
  page.on("pageerror", error => pageErrors.push(error.message));
  await page.goto(origin + prefix);
  await expect(page.locator("#overviewPid")).toHaveText("421");
  let release;
  state.statusCode = 503;
  state.statusHeld = new Promise(resolve => { release = resolve; });
  t.after(() => release());
  const before = state.statusRequests;
  await page.evaluate(() => {
    const stream = window.EventSource.instances[0];
    for (let index = 0; index < 20; index++) {
      for (const data of ["{", "null", "[]", '{"ok":false}', '{"success":true,"running":false}',
        '{"success":true,"installed":true,"running":"false"}']) stream.emit("snapshot", data);
      stream.emit("error");
    }
  });
  await expect.poll(() => state.statusRequests).toBe(before + 1);
  await expect(page.locator("#overviewPid")).toHaveText("421");
  release();
  await expect(page.locator("#statusBadge")).toContainText("状态不可达");
  await page.evaluate(() => {
    for (let index = 0; index < 20; index++) window.EventSource.instances[0].emit("snapshot", "{}");
  });
  assert.equal(state.statusRequests, before + 1, "failed recovery must not cause an event GET storm");
  state.statusCode = 200;
  await emitSnapshot(page, { ...runningStatus, pid: "999" });
  await expect(page.locator("#overviewPid")).toHaveText("999");
  assert.equal(state.statusRequests, before + 1);
  await page.evaluate(() => window.fireInterval(30000));
  await expect(page.locator("#overviewPid")).toHaveText("421");
  assert.equal(state.statusRequests, before + 2, "the 30-second fallback remains available after invalid events");
  assert.deepEqual(pageErrors, []);
});

browserTest("SSE disconnect and foreground resume recover while closed-stream callbacks stay ignored", async t => {
  const { page, state } = await fixture(t, { status: runningStatus, initScript: installStatusEventHost });
  await page.goto(origin + prefix);
  await expect(page.locator("#overviewPid")).toHaveText("421");
  state.status = { ...runningStatus, pid: 777 };
  const requests = state.statusRequests;
  await page.evaluate(() => window.EventSource.instances[0].emit("error"));
  await expect(page.locator("#overviewPid")).toHaveText("777");
  assert.equal(state.statusRequests, requests + 1, "disconnection performs a bounded status recovery");
  await emitSnapshot(page, { ...runningStatus, pid: "888" });
  await expect(page.locator("#overviewPid")).toHaveText("888");
  assert.equal(state.statusRequests, requests + 1, "reconnected snapshots do not GET again");

  await page.evaluate(() => window.setTestHidden(true));
  assert.equal(await page.evaluate(() => window.EventSource.instances[0].closed), true);
  await emitSnapshot(page, { ...runningStatus, pid: "111" });
  await page.evaluate(() => { window.fireInterval(15000); window.fireInterval(30000); });
  await expect(page.locator("#overviewPid")).toHaveText("888");
  assert.equal(state.statusRequests, requests + 1);
  state.status = { ...runningStatus, pid: 999 };
  await page.evaluate(() => window.setTestHidden(false));
  await expect(page.locator("#overviewPid")).toHaveText("999");
  assert.equal(state.statusRequests, requests + 2, "foreground resume refreshes immediately");
  assert.equal(await page.evaluate(() => window.EventSource.instances.length), 2);
  await emitSnapshot(page, { ...runningStatus, pid: "111" });
  await expect(page.locator("#overviewPid")).toHaveText("999");
  await emitSnapshot(page, { ...runningStatus, pid: "1000" }, 1);
  await expect(page.locator("#overviewPid")).toHaveText("1000");
  await page.evaluate(() => {
    window.dispatchEvent(new Event("pageshow"));
    window.dispatchEvent(new Event("pageshow"));
  });
  assert.equal(await page.evaluate(() => window.EventSource.instances.length), 2, "resume must not duplicate a live stream");
});

browserTest("install confirmations preserve each action's warning, version and cancellation", async t => {
  const { page, state } = await fixture(t);
  await page.goto(origin + prefix + "#version");
  for (const [installed, version, title, confirm, tone] of [
    [false, "2.0.0", "安装内核确认", "开始安装", "primary"],
    [true, "2.0.0", "重新安装当前版本", "重新安装", "warn"],
    [true, "2.1.0b1", "在线升级确认", "开始升级", "warn"],
    [true, "1.9.0", "降级风险警告", "确认降级", "danger"],
  ]) {
    state.status = { ...runningStatus, installed };
    await page.evaluate(() => window.fetchStatus());
    await pickVersion(page, version);
    await page.locator("#btnUpgradeAction").click();
    await expect(page.locator("#modalTitle")).toHaveText(title);
    await expect(page.locator("#modalMessage")).toContainText(`v${version}`);
    await expect(page.locator("#modalConfirmBtn")).toHaveText(confirm);
    await expect(page.locator("#modalBadge")).toHaveClass(new RegExp(`\\b${tone}\\b`));
    if (version === "1.9.0") await expect(page.locator("#modalMessage")).toContainText("从 v2.0.0 降级到 v1.9.0");
    await page.locator("#modalCancelBtn").click();
  }
  assert.equal(state.posts.length, 0);
  await expect(page.locator("#taskCenterButton")).toBeHidden();
});

browserTest('a second tab with a completed install invalidates the first confirmation', async t => {
  const a = await fixture(t);
  const b = await fixture(t);
  await Promise.all([a.page.goto(origin + prefix), b.page.goto(origin + prefix)]);
  await a.page.locator('#btnUpgradeAction').click();
  await expect(a.page.locator('#modalMessage')).toContainText('2.0.0');
  await openInstall(b.page);
  await expect.poll(() => b.state.install.seq).toBe(42);
  a.state.install = b.state.install = { ...b.state.install, phase: 'done', running: false, upgrading: false, actual: '2.0.0' };
  await a.page.locator('#modalConfirmBtn').click();
  await expect(a.page.getByText(/安装任务已变化/).first()).toBeVisible();
  assert.equal(a.state.posts.filter(p => p.path === 'kernel/install').length, 0);
  assert.equal(b.state.posts.filter(p => p.path === 'kernel/install').length, 1);
});

browserTest("install requires fresh confirmation after an asynchronous selection change", async t => {
  const { page, state } = await fixture(t);
  await page.goto(origin + prefix + "#version");
  await expect(page.locator("#btnUpgradeAction")).toBeEnabled();
  await page.locator("#btnUpgradeAction").click();
  await expect(page.locator("#modalMessage")).toContainText("2.0.0");
  await page.evaluate(() => window.pickVersion("1.9.0"));
  await page.locator("#modalConfirmBtn").click();
  await expect(page.getByText(/请重新确认安装/).first()).toBeVisible();
  assert.equal(state.posts.filter(post => post.path === "kernel/install").length, 0);
  await expect(page.locator("#btnUpgradeAction")).toContainText("1.9.0");
});

for (const outcome of ["done", "failed"]) {
  browserTest(`owned install keeps its confirmed action after another confirmation is cancelled (${outcome})`, async t => {
    const { page, state } = await fixture(t, { status: { ...runningStatus } });
    await page.goto(origin + prefix + "#version");
    await pickVersion(page, "2.1.0b1");
    await openInstall(page);
    await expect(page.locator("#upTitle")).toHaveText("正在升级 QwenPaw v2.1.0b1");
    await page.locator("#btnUpMinimize").click();
    await pickVersion(page, "1.9.0");
    await page.locator("#btnUpgradeAction").click();
    await expect(page.locator("#modalMessage")).toContainText("降级到 v1.9.0");
    await page.locator("#modalCancelBtn").click();
    await page.locator("#localeToggleBtn").click();
    await page.locator("#taskCenterButton").click();
    await expect(page.locator("#upTitle")).toHaveText("Upgrade QwenPaw v2.1.0b1…");
    state.install = { ...state.install, upgrading: false, running: false, phase: outcome };
    await pollNow(page, state);
    await expect(page.locator("#upTitle")).toHaveText(outcome === "done" ? "Upgrade Completed!" : "Upgrade Encountered an Issue");
    assert.deepEqual(state.posts.filter(post => post.path === "kernel/install").map(post => post.body.version), ["2.1.0b1"]);
    assert.deepEqual(await page.evaluate(() => sessionStorage.getItem("qwenpaw.install-task.v1")), null);
  });
}

browserTest("polling uses low-frequency fallbacks and never requests release notes", async t => {
  const { page, state } = await fixture(t, { initScript: () => {
    window.pollingDelays = [];
    const original = window.setInterval;
    window.setInterval = (callback, delay, ...args) => {
      window.pollingDelays.push(delay);
      return original(callback, delay, ...args);
    };
  } });
  await page.goto(origin + prefix);
  const delays = await page.evaluate(() => window.pollingDelays);
  assert.ok(!delays.includes(15000), "overview must not poll logs");
  await page.locator("#mobileSectionNav [href='#logs']").click();
  await expect.poll(() => page.evaluate(() => window.pollingDelays.includes(15000))).toBe(true);
  assert.ok(delays.includes(30000), `missing 30-second status fallback: ${delays}`);
  assert.ok(!delays.includes(3500) && !delays.includes(5000), `legacy high-frequency polling remains: ${delays}`);
  assert.equal(state.requestPaths.some(request => request.path === "kernel/release-notes"), false);
});

browserTest("settings actions: two activations produce one confirmed reset and cancellation writes nothing", async t => {
  const { page, state } = await fixture(t, { status: runningStatus, proxy: { success: true, port: 43126, public: false, entryLogin: true } });
  await page.goto(origin + prefix + "#configuration");
  const reset = page.getByRole("button", { name: "重置 QwenPaw 管理员密码" });
  await reset.focus();
  await reset.evaluate(el => { el.click(); el.click(); });
  await page.getByLabel('新密码', {exact:true}).fill('fixture-one');
  await page.keyboard.press("Escape");
  await expect(reset).toBeFocused();
  assert.deepEqual(state.posts, []);
  let release;
  state.resetHeld = new Promise(resolve => { release = resolve; });
  try {
    await reset.evaluate(el => { el.click(); el.click(); });
    const first = page.getByLabel('新密码', {exact:true});
    await expect(first).toHaveValue('');
    await first.fill('fixture-two');
    const repeat = page.getByLabel('确认新密码');
    await repeat.fill('mismatch');
    await page.getByRole('button', {name:'保存新密码'}).click();
    assert.equal(await repeat.evaluate(el => el.validity.customError), true);
    assert.deepEqual(state.posts, []);
    await repeat.fill('fixture-two');
    await page.getByRole('button', {name:'保存新密码'}).dblclick();
    await expect.poll(() => state.posts.length).toBe(1);
    await expect(reset).toBeDisabled();
    await reset.dispatchEvent("click");
    await expect(page.locator("#customModal")).not.toHaveClass(/active/);
  } finally { release(); }
  await expect(reset).toBeEnabled();
  await expect(page.locator("#toast")).toContainText("密码已重置");
  assert.deepEqual(state.posts.map(p => p.path), ["kernel/admin-password"]);
});

browserTest("password recovery never confirms an HTTP refusal or a missing acknowledgement", async t => {
  const { page, state } = await fixture(t, { status: runningStatus });
  await page.goto(origin + prefix + '#configuration');
  for (const [status, success] of [[403, true], [503, false], [200, undefined]]) {
    state.resetReply = { status, json: {success} };
    await page.locator('#resetAuthBtn').click();
    const password = page.getByLabel('新密码', {exact: true});
    await expect(password).toHaveValue('');
    await password.fill('fixture');
    await page.getByLabel('确认新密码').fill('fixture');
    await page.getByRole('button', {name:'保存新密码'}).click();
    await expect(page.locator('#authActionError')).toContainText('密码重置未确认');
    await expect(page.locator('#resetAuthBtn')).toBeEnabled();
  }
  assert.deepEqual(state.posts.map(p => p.path), Array(3).fill('kernel/admin-password'));
});

browserTest("settings actions: reauthorization locks row actions and checks once without rewriting directories", async t => {
  const path = "/vol1/work";
  const { page, state } = await fixture(t, { status: runningStatus, projectDirs: [{path}], initScript: () => {
    window.authUrls = [];
    window.open = () => ({closed: false, close() {}, location: {replace: url => window.authUrls.push(url)}});
  } });
  await page.goto(origin + prefix + "#authorization");
  const reauth = page.getByRole("button", {name: "重新授权"});
  await reauth.evaluate(el => { el.click(); el.click(); });
  await expect(page.getByRole("button", {name: "移除绑定"})).toBeDisabled();
  await expect(page.locator("#refreshAuthorizedDirsBtn")).toBeDisabled();
  const urls = await page.evaluate(() => window.authUrls);
  assert.equal(urls.length, 1);
  const query = new URL(urls[0]).searchParams;
  assert.equal(query.get("path"), path);
  await page.evaluate(state => window.dispatchEvent(new MessageEvent("message", {origin: location.origin,
    data: {state, result: {state, status: "success", method: "authorizeUserFile"}}})), query.get("state"));
  await expect(reauth).toBeEnabled();
  await expect(page.locator("#toast")).toContainText("目录已重新授权，可读写");
  assert.deepEqual(state.posts.filter(post => post.path === "authorized-dirs/check"),
    [{ path: "authorized-dirs/check", body: {path}, csrf: "test-token" }]);
  assert.deepEqual(state.projectWrites ?? [], []);
});

browserTest("embedded authorization surface is an accessible dialog with initial focus and Escape cleanup", async t => {
  const { page } = await fixture(t, {
    status: runningStatus,
    projectDirs: [{ path: "/vol1/work" }],
    initScript: () => { Object.defineProperty(window, "parent", { value: {} }); },
  });
  await page.goto(origin + prefix + "#authorization");
  const reauth = page.getByRole("button", { name: "重新授权" });
  await reauth.click();
  const dialog = page.getByRole("dialog", { name: "飞牛目录授权", exact: true });
  await expect(dialog).toBeVisible();
  await expect(dialog).toHaveAttribute("aria-modal", "true");
  const cancel = dialog.getByRole("button", { name: "取消", exact: true });
  await expect(cancel).toBeFocused();
  await expect(dialog.locator("iframe")).toHaveAttribute("src", /authorize-user-file/);
  await page.keyboard.press("Escape");
  await expect(dialog).toHaveCount(0);
  await expect(reauth).toBeFocused();
});

browserTest("embedded authorization cancel message closes only the matching operation", async t => {
  const { page } = await fixture(t, {
    status: runningStatus,
    projectDirs: [{ path: "/vol1/work" }],
    initScript: () => { Object.defineProperty(window, "parent", { value: {} }); },
  });
  await page.goto(origin + prefix + "#authorization");
  const reauth = page.getByRole("button", { name: "重新授权" });
  await reauth.click();
  const dialog = page.getByRole("dialog", { name: "飞牛目录授权", exact: true });
  const src = await dialog.locator("iframe").getAttribute("src");
  const state = new URL(src, origin).searchParams.get("state");
  await page.evaluate(state => {
    window.postMessage({ type: "unrelated-message", state }, location.origin);
    window.postMessage({ type: "qwenpaw:authorized-directory-cancel", state: "wrong-state" }, location.origin);
  }, state);
  await expect(dialog).toBeVisible();
  await page.evaluate(state => {
    window.postMessage({ type: "qwenpaw:authorized-directory-cancel", state }, location.origin);
  }, state);
  await expect(dialog).toHaveCount(0);
  await expect(reauth).toBeFocused();
});

browserTest("settings actions: cancelling public access restores the private toggle without a write", async t => {
  const { page, state } = await fixture(t, {status: runningStatus});
  await page.goto(origin + prefix + "#configuration");
  const scope = page.locator("#webProxyPublic");
  await scope.check();
  await page.keyboard.press("Escape");
  await expect(scope).not.toBeChecked();
  await expect(scope).toBeFocused();
  assert.deepEqual(state.posts, []);
});

browserTest("directory removal preserves existing bindings when the latest list is invalid", async t => {
  const entries = [{ path: "/vol1/keep", label: "保留" }, { path: "/vol1/old" }];
  const { page, state } = await fixture(t, { status: runningStatus, projectDirs: entries });
  await page.goto(origin + prefix + "#authorization");
  const row = page.locator('#authorizedDirsList .info-row').filter({ hasText: '/vol1/old' });
  await expect(row).toBeVisible();
  await page.route('**/web/api/workspace/project-directory/dirs', route => route.request().method() === 'GET'
    ? route.fulfill({ json: {} }) : route.fallback());
  await row.getByRole('button', { name: '移除绑定' }).click();
  await page.locator('#modalConfirmBtn').click();
  await expect(page.locator('#toast')).toContainText('无法确认工作区目录列表');
  await expect(row).toBeVisible();
  await expect(row.getByRole('button', { name: '移除绑定' })).toBeEnabled();
  assert.deepEqual(state.projectWrites ?? [], []);
  assert.deepEqual(state.projectDirs, entries);
});

browserTest("settings actions: double removal keeps confirmation focus and only unbinds the selected directory", async t => {
  const keep = {path: "/vol1/keep", label: "保留"};
  const { page, state } = await fixture(t, { status: runningStatus, projectDirs: [keep, {path: "/vol1/old"}] });
  await page.goto(origin + prefix + "#authorization");
  const row = page.locator("#authorizedDirsList .info-row").filter({hasText: "/vol1/old"});
  const remove = row.getByRole("button", {name: "移除绑定"});
  await remove.focus();
  await remove.evaluate(el => { el.click(); el.click(); });
  await page.keyboard.press("Escape");
  await expect(remove).toBeFocused();
  assert.deepEqual(state.projectWrites ?? [], []);
  await remove.evaluate(el => { el.click(); el.click(); });
  await page.locator("#modalConfirmBtn").click();
  await expect(row).toHaveCount(0);
  assert.deepEqual(state.projectWrites, ["PUT"]);
  assert.deepEqual(state.projectDirs, [keep]);
});

browserTest('first registration offers setup guidance without account migration or reset', async t => {
  const {page, state} = await fixture(t, {
    viewport: {width: 390, height: 844},
    status: {...runningStatus, authStatus: 'uninitialized'},
  });
  await page.addInitScript(() => localStorage.setItem('language', 'en'));
  await page.goto(origin + prefix + '#configuration');
  await expect(page.locator('#valAdminStatus')).toContainText('尚未创建管理员');
  await expect(page.getByRole('button', {name: /迁移旧账号|重置 QwenPaw 管理员密码/})).toHaveCount(0);
  await expect(page.locator('#valAuthDesc')).toContainText('注册');
  assert.equal(await page.evaluate(() => localStorage.getItem('language')), 'en');
  await page.locator('#localeModeGroup [data-locale-option="zh-CN"]').click();
  assert.equal(await page.evaluate(() => localStorage.getItem('language')), 'zh');
  assert.deepEqual(state.posts, []);
  await page.locator('#valAuthDesc').scrollIntoViewIfNeeded();
  await page.screenshot({path: join(screenshotDirectory, 'configuration-registration.png'), animations: 'disabled'});
  await page.locator('#localeModeGroup [data-locale-option="en"]').click();
  assert.equal(await page.evaluate(() => localStorage.getItem('language')), 'en');
  await page.locator('#localeModeGroup [data-locale-option="system"]').click();
  assert.equal(await page.evaluate(() => localStorage.getItem('language')), 'en');
});

browserTest('returning from the fnOS chat overlay refreshes the automatic binding state', async t => {
  const {page, state} = await fixture(t, {
    userAgent: 'Mobile FNAppType/Android', viewport: {width: 390, height: 844},
    status: {...runningStatus, authStatus: 'uninitialized'},
  });
  await page.goto(origin + prefix + '#configuration');
  await expect(page.locator('#valAuthDesc')).toContainText('注册');
  await expect(page.locator('#valWebProxyPort')).toHaveText('43126');
  await page.locator('#btnWebConsole').click();
  await expect(page.locator('#webEntryOverlay')).toBeVisible();
  state.status = runningStatus;
  state.proxy.entryLogin = true;
  await page.goBack();
  await expect(page.locator('#entryLoginState')).toContainText('使用飞牛管理员会话');
  await expect(page.locator('#resetAuthBtn')).toBeVisible();
  assert.deepEqual(state.posts, []);
});

browserTest('configuration picks up a desktop login completed in another tab', async t => {
  const {page, state} = await fixture(t, {status: runningStatus});
  await page.goto(origin + prefix + '#configuration');
  await expect(page.locator('#valAuthDesc')).toContainText('登录一次');
  await expect(page.locator('#resetAuthBtn')).toBeVisible();
  await expect(page.getByRole('button', {name: /迁移旧账号/})).toHaveCount(0);
  state.proxy.entryLogin = true;
  await page.evaluate(() => document.dispatchEvent(new Event('visibilitychange')));
  await expect(page.locator('#entryLoginState')).toContainText('使用飞牛管理员会话');
  assert.deepEqual(state.posts, []);
});

browserTest("configuration distinguishes the fnOS desktop entry from standalone proxy login", async t => {
  const { page } = await fixture(t, {
    status: runningStatus,
    proxy: { success: true, port: 43126, public: false, entryLogin: true },
  });
  await page.goto(origin + prefix + "#configuration");
  await expect(page.getByText("内核回环端口", { exact: true })).toBeVisible();
  await expect(page.getByText("独立反代登录方式", { exact: true })).toBeVisible();
  await expect(page.locator('#webProxyPublic')).toHaveAccessibleDescription(/内网.*HTTP.*HTTPS.*TLS 证书/);
  await expect(page.locator("#entryLoginState")).toContainText("飞牛桌面入口");
  await expect(page.locator("#entryLoginState")).toContainText("使用飞牛管理员会话");
  await expect(page.locator("#entryLoginDescription")).toHaveText("飞牛桌面入口使用飞牛管理员身份；独立 Web 反代使用 QwenPaw 原生账号。");
  await expect(page.getByRole("button", { name: "已切换为入口登录", exact: true })).toHaveCount(0);
  await expect(page.getByRole("button", { name: "重置 QwenPaw 管理员密码", exact: true })).toBeVisible();
  await page.screenshot({ path: join(screenshotDirectory, "configuration-entry-desktop.png"), fullPage: true });
  await page.setViewportSize({ width: 390, height: 844 });
  await page.locator('#uiStyleGroup [data-ui-style-option="miuix"]').click();
  await page.screenshot({ path: join(screenshotDirectory, "configuration-entry-mobile-miuix-390.png"), fullPage: true, animations: 'disabled' });
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), true);
  const reset = await box(page.locator("#resetAuthBtn"));
  assert.ok(reset.height >= 44, `reset touch target ${reset.height}`);
  await page.locator('#localeModeGroup [data-locale-option="en"]').click();
  await expect(page.getByText("Kernel Loopback Port", { exact: true })).toBeVisible();
  await expect(page.getByText("Standalone Proxy Login", { exact: true })).toBeVisible();
  await expect(page.locator('#webProxyPublic')).toHaveAccessibleDescription(/LAN.*HTTP only.*HTTPS.*TLS certificate/);
  await expect(page.locator("#entryLoginState")).toContainText("fnOS Desktop Entry");
  await expect(page.locator("#entryLoginDescription")).toContainText("standalone Web proxy uses your QwenPaw native account");
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), true);
});

browserTest('standalone proxy only offers native login, including upgraded installations', async t => {
  const {page, state} = await fixture(t, {proxy: {port:43126, public:false, passwordConfigured:true}});
  await page.goto(origin + prefix + '#configuration');
  await expect(page.locator('#proxyPasswordState')).toHaveText('QwenPaw 原生账号');
  await expect(page.getByRole('button', {name:/设置反代密码|更换反代密码|切换为原生登录/})).toHaveCount(0);
  assert.deepEqual(state.posts, []);
});

browserTest('log panel filters by level and keyword without extra requests and copies filtered lines', async t => {
  const { page, state } = await fixture(t, {
    logs: [
      'INFO boot completed',
      'WARN slow mirror response',
      'ERROR gateway timeout on /api/status',
      'INFO heartbeat ok',
    ],
  });
  await page.addInitScript(() => {
    window.__copiedLogs = null;
    Object.defineProperty(navigator, 'clipboard', {
      configurable: true,
      value: { writeText: async text => { window.__copiedLogs = text; } },
    });
  });
  await page.goto(origin + prefix + '#logs');
  const terminal = page.locator('#logTerminal');
  await expect(terminal).toContainText('INFO heartbeat ok');
  const beforeReads = state.liveLogQueries.length;

  await openLogTools(page);
  const instantDownload = page.waitForEvent('download');
  await page.evaluate(() => {
    const input = document.getElementById('logSearchInput');
    input.value = 'heartbeat';
    input.dispatchEvent(new Event('input', { bubbles: true }));
    document.getElementById('exportLogsBtn').click();
    input.value = 'mirror';
    input.dispatchEvent(new Event('input', { bubbles: true }));
    document.getElementById('copyLogsBtn').click();
  });
  assert.equal(await readFile(await (await instantDownload).path(), 'utf8'), 'INFO heartbeat ok\n');
  assert.equal(await page.evaluate(() => window.__copiedLogs), 'WARN slow mirror response');
  await page.locator('#logSearchInput').fill('');
  await page.locator('.log-level-btn[data-level="warn"]').click();
  await expect(terminal).toContainText('WARN slow mirror response');
  await expect(terminal).toContainText('ERROR gateway timeout');
  await expect(terminal).not.toContainText('INFO boot completed');
  await expect(page.locator('#logFilterCount')).toHaveText('显示 2 / 4 行');

  await page.locator('#logSearchInput').fill('gateway');
  await expect(terminal).toContainText('ERROR gateway timeout');
  await expect(terminal).not.toContainText('WARN slow mirror response');
  await expect(terminal.locator('mark.log-highlight')).toHaveText(['gateway']);
  await expect(page.locator('#logFilterCount')).toHaveText('显示 1 / 4 行');
  await expect(page.locator('#exportLogsBtn')).toHaveText('导出筛选');

  const downloadPromise = page.waitForEvent('download');
  await page.locator('#exportLogsBtn').click();
  const download = await downloadPromise;
  assert.match(download.suggestedFilename(), /^qwenpaw-filtered-.*\.log$/);
  const exported = await readFile(await download.path(), 'utf8');
  assert.equal(exported, 'ERROR gateway timeout on /api/status\n');

  await page.locator('#copyLogsBtn').click();
  await expect(page.locator('#toast')).toContainText('已复制 1 行日志');
  assert.equal(await page.evaluate(() => window.__copiedLogs), 'ERROR gateway timeout on /api/status');

  await page.locator('#clearLogFilterBtn').click();
  await expect(terminal).toContainText('INFO boot completed');
  await expect(terminal.locator('mark.log-highlight')).toHaveCount(0);
  await expect(page.locator('#exportLogsBtn')).toHaveText('导出');
  await expect(page.locator('#logFilterCount')).toHaveCount(0);
  assert.equal(state.liveLogQueries.length, beforeReads);
});

browserTest('section nav ignores modifier clicks and keeps the current section', async t => {
  const { page } = await fixture(t, { viewport: desktop });
  await page.goto(origin + prefix);
  const activeBefore = await page.locator('#mobileSectionNav a[aria-current="page"]').getAttribute('data-section');
  const hashBefore = new URL(page.url()).hash;
  await page.locator('#mobileSectionNav a[data-section="logs"]').click({ modifiers: ['Control'] });
  await page.waitForTimeout(200);
  assert.equal(await page.locator('#mobileSectionNav a[aria-current="page"]').getAttribute('data-section'), activeBefore);
  assert.equal(new URL(page.url()).hash, hashBefore);
});

browserTest('FAQ copy falls back to selection when clipboard write rejects', async t => {
  const { page } = await fixture(t, { viewport: desktop });
  await page.goto(origin + prefix);
  await page.evaluate(() => {
    window.selectedGroup = '';
    Object.defineProperty(navigator, 'clipboard', { configurable: true, value: {
      writeText: async () => { throw new Error('denied'); },
    }});
    document.addEventListener('copy', () => {
      window.selectedGroup = document.getSelection().toString();
    }, { once: true });
  });
  await page.locator('#aboutButton').click();
  const faq = page.locator('#aboutDialog .faq');
  await faq.getByRole('button', { name: '复制群号' }).click();
  await expect(faq.getByRole('status')).toHaveText('群号已复制');
  assert.equal(await page.evaluate(() => window.selectedGroup), '464279226');
});

browserTest('FAQ copy that settles after the dialog closed shows nothing', async t => {
  const { page } = await fixture(t, { viewport: desktop });
  await page.goto(origin + prefix);
  await page.evaluate(() => {
    window.copies = [];
    Object.defineProperty(navigator, 'clipboard', { configurable: true, value: {
      writeText: async value => { window.copies.push(value); await new Promise(resolve => setTimeout(resolve, 400)); },
    }});
  });
  await page.locator('#aboutButton').click();
  const faq = page.locator('#aboutDialog .faq');
  await faq.getByRole('button', { name: '复制群号' }).click();
  await page.keyboard.press('Escape');
  await page.waitForTimeout(600);
  assert.deepEqual(await page.evaluate(() => window.copies), ['464279226']);
  await page.locator('#aboutButton').click();
  await expect(page.locator('#aboutDialog .faq').getByRole('status')).toBeEmpty();
});

browserTest('log copy reports failure without selection fallback when clipboard rejects', async t => {
  const { page } = await fixture(t, { logs: ['INFO boot completed'], status: runningStatus });
  await page.goto(origin + prefix);
  await page.evaluate(() => {
    window.execAttempts = 0;
    Object.defineProperty(navigator, 'clipboard', { configurable: true, value: {
      writeText: async () => { throw new Error('denied'); },
    }});
    document.execCommand = () => { window.execAttempts += 1; return false; };
  });
  await page.locator('#mobileSectionNav a[data-section="logs"]').click();
  await openLogTools(page);
  await page.locator('#copyLogsBtn').click();
  await expect(page.locator('#toast')).toContainText('复制日志失败');
  assert.equal(await page.evaluate(() => window.execAttempts), 0, 'failed 写入不得回退 execCommand');
});

browserTest('mirror dropdown canonicalizes official and preset trailing-slash URLs', async t => {
  for (const [mirror, label] of [
    ['https://pypi.org/simple', 'PyPI 官方源'],
    ['https://pypi.org/simple/', 'PyPI 官方源'],
    ['https://pypi.tuna.tsinghua.edu.cn/simple/', '清华大学镜像源'],
  ]) {
    const { page } = await fixture(t, { status: runningStatus, mirror });
    await page.goto(origin + prefix);
    await page.locator('#mirrorToggleBtn').click();
    await expect(page.locator('#mirrorLabel')).toHaveText(label);
    await expect(page.locator('#mirrorDropdown .history-item[aria-pressed="true"]')).toContainText(label);
  }
});

browserTest('mirror dropdown supports keyboard navigation and restores focus on Escape', async t => {
  const { page } = await fixture(t, { status: runningStatus });
  await page.goto(origin + prefix);
  const trigger = page.locator('#mirrorToggleBtn');
  await trigger.focus();
  await page.keyboard.press('ArrowDown');
  const dropdown = page.locator('#mirrorDropdown');
  await expect(dropdown).toHaveClass(/show/);
  await page.keyboard.press('ArrowDown');
  await page.keyboard.press('Escape');
  await expect(dropdown).not.toHaveClass(/show/);
  await expect(trigger).toBeFocused();
});

for (const locale of ['zh-CN', 'en']) {
  browserTest(`proxy read failure exposes localized loading and retry recovery (${locale})`, async t => {
    const { page, state } = await fixture(t, { locale, viewport: { width: 360, height: 800 }, proxyStatus: 503, proxy: {} });
    await page.goto(origin + prefix + '#configuration');
    await expect(page.locator('#valWebProxyPort')).toHaveText(locale === 'en' ? 'Read failed' : '读取失败');
    await expect(page.locator('#proxyReadError')).toBeVisible();
    await expect(page.locator('#webProxyPublic')).toBeDisabled();
    assert.equal(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth), true);
    for (const selector of ['#valWebProxyPort', '#retryWebProxyPort']) {
      const bounds = await box(page.locator(selector));
      assert.ok(bounds.x >= 0 && bounds.x + bounds.width <= 360);
    }
    await page.locator('#configuration').screenshot({ path: join(screenshotDirectory, `proxy-read-error-${locale}-360.png`) });
    let release;
    state.proxyHeld = new Promise(resolve => { release = resolve; });
    state.proxy = { port: 43127, public: true };
    state.proxyStatus = 200;
    await page.locator('#retryWebProxyPort').click();
    await expect(page.locator('#valWebProxyPort')).toHaveText(locale === 'en' ? 'Loading…' : '读取中…');
    await expect(page.locator('#retryWebProxyPort')).toBeDisabled();
    await expect(page.locator('#webProxyPublic')).toBeDisabled();
    release();
    await expect(page.locator('#valWebProxyPort')).toHaveText('43127');
    await expect(page.locator('#retryWebProxyPort')).toHaveCount(0);
    await expect(page.locator('#proxyReadError')).toHaveCount(0);
    await expect(page.locator('#webProxyPublic')).toBeEnabled();
    await expect(page.locator('#webProxyPublic')).toBeChecked();
    assert.equal(state.posts.length, 0);
  });
}

browserTest('empty log exports show feedback without starting a download', async t => {
  const { page, state } = await fixture(t, { logs: [] });
  const downloads = [];
  page.on('download', download => downloads.push(download));
  await page.goto(origin + prefix + '#logs');
  await expect.poll(() => state.liveLogQueries.length).toBeGreaterThan(0);
  await page.locator('#exportLogsBtn').click();
  await expect(page.locator('#toast')).toHaveText('当前无日志可导出');
  await expect(page.locator('#exportLogsBtn')).toBeEnabled();
  assert.equal(downloads.length, 0);
  await openLogTools(page);
  await page.locator('#logSearchInput').fill('missing');
  await expect(page.locator('#logFilterCount')).toHaveText('显示 0 / 0 行');
  const reads = state.liveLogQueries.length;
  await expect(page.locator('#exportLogsBtn')).toBeDisabled();
  assert.equal(state.liveLogQueries.length, reads);
  assert.equal(downloads.length, 0);
});

browserTest('log colors and severity filters share explicit level precedence', async t => {
  const { page, state } = await fixture(t, { logs: [
    '[error] gateway timeout', 'warn slow mirror', 'INFO last error was handled', '0 failed, 12 passed',
  ] });
  await page.goto(origin + prefix + '#logs');
  const terminal = page.locator('#logTerminal');
  await expect(terminal.locator('.log-error')).toHaveText(['[error] gateway timeout']);
  await expect(terminal.locator('.log-warn')).toHaveText(['warn slow mirror']);
  await expect(terminal.locator('.log-info')).toHaveText(['INFO last error was handled', '0 failed, 12 passed']);
  const reads = state.liveLogQueries.length;
  await openLogTools(page);
  await page.locator('.log-level-btn[data-level="error"]').click();
  await expect(terminal.locator('.log-error')).toHaveText(['[error] gateway timeout']);
  await expect(terminal.locator('.log-info')).toHaveCount(0);
  await page.locator('.log-level-btn[data-level="warn"]').click();
  await expect(terminal.locator('.log-warn')).toHaveText(['warn slow mirror']);
  await expect(page.locator('#logFilterCount')).toHaveText('显示 2 / 4 行');
  assert.equal(state.liveLogQueries.length, reads);
});
