import test from "node:test";
import assert from "node:assert/strict";
import { createSettingsPanel } from "../src/settingsPanel.ts";

function deferred() {
  let resolve, reject;
  const promise = new Promise((res, rej) => { resolve = res; reject = rej; });
  return { promise, resolve, reject };
}
const response = (port = 43126, publicAccess = false) => ({ ok: true, data: { port, public: publicAccess } });

function fixture(t, api, showModal = async () => true) {
  const messages = [];
  const apiWithDefaults = {
    checkPort: async () => ({ ok: true, status: 200, data: { success: true, valid: true } }),
    ...api,
  };
  const panel = createSettingsPanel({
    api: apiWithDefaults, service: { reachable: true, servicePort: "8088" }, showModal,
    showToast: message => messages.push(message), errorMessage: String,
    fetchStatus() {}, fetchLogs() {}, fetchVersionList: async () => true,
  });
  t.after(() => panel.destroy());
  return { panel, messages };
}

test("unresolved source defers to the server and only an explicit PyPI choice sends an empty string", async t => {
  let reply = { ok: true, data: { success: true } };
  const { panel } = fixture(t, { getMirror: async () => reply });
  assert.equal(panel.mirrors[0].value, "https://mirrors.cloud.tencent.com/pypi/simple");
  assert.equal(panel.currentMirror(), undefined);
  await panel.loadMirror();
  assert.equal(panel.currentMirror(), undefined);
  for (const mirror of ["https://mirrors.aliyun.com/pypi/simple/", "", "https://example.org/simple"]) {
    reply = { ok: true, data: { success: true, mirror } };
    await panel.loadMirror();
    assert.equal(panel.currentMirror(), mirror);
  }
  reply = { ok: false, data: {} };
  await panel.loadMirror();
  assert.equal(panel.currentMirror(), undefined);
});

const portReceipt = { seq: 4, instance: "worker-a", running: true };
const choosePort = async options => options.input ? "9988" : true;
const flushPort = () => new Promise(resolve => setImmediate(resolve));

for (const outcome of ["committed", "rollback", "replaced", "offline", "destroyed"]) {
  test(`port change posts once and waits for its own result (${outcome})`, async t => {
    t.mock.timers.enable({ apis: ["setTimeout"] });
    let writes = 0, reads = 0;
    const { panel, messages } = fixture(t, {
      changePort: async () => { writes++; return { ok: true, status: 202, data: portReceipt }; },
      settingsStatus: async (seq, instance) => {
        assert.deepEqual([seq, instance], [4, "worker-a"]);
        reads++;
        if (outcome === "offline") throw new Error("offline");
        if (reads === 1) return { ok: true, data: portReceipt };
        return { ok: true, data: { seq, instance: outcome === "replaced" ? "worker-b" : instance,
          running: false, success: outcome !== "rollback", message: outcome } };
      },
    }, choosePort);
    const pending = panel.changeServicePort();
    await flushPort();
    assert.equal(panel.state.portSeconds, 0);
    assert.equal(panel.state.saving, true);
    await panel.changeServicePort();
    if (outcome === "destroyed") panel.destroy();
    for (let i = 0; i < 3; i++) {
      t.mock.timers.tick(1000);
      await flushPort();
    }
    await pending;
    assert.equal(writes, 1);
    assert.equal(panel.state.portSeconds, null);
    assert.equal(panel.state.saving, false);
    assert.equal(reads, outcome === "destroyed" ? 0 : outcome === "offline" ? 3 : 2);
    if (outcome === "destroyed") assert.equal(messages.length, 1);
    else if (outcome === "committed") assert.equal(messages.at(-1), "committed");
    else if (outcome === "rollback") assert.match(messages.at(-1), /rollback/);
    else assert.match(messages.at(-1), /未能确认/);
  });
}

test("closing during the final port confirmation cancels submission", async t => {
  const held = deferred();
  let writes = 0;
  const { panel } = fixture(t, { changePort: async () => { writes++; } },
    async options => options.input ? "9988" : held.promise);
  const pending = panel.changeServicePort();
  await flushPort();
  panel.destroy();
  held.resolve(true);
  await pending;
  assert.equal(writes, 0);
});

test("proxy reads expose idle, loading and ready states and preserve explicit scope", async t => {
  const held = deferred();
  const { panel } = fixture(t, { webProxyPort: () => held.promise });
  assert.equal(panel.state.proxyReadState, "idle");
  const pending = panel.fetchWebProxyPort();
  assert.equal(panel.state.proxyReadState, "loading");
  held.resolve(response(43126, true));
  await pending;
  assert.equal(panel.state.proxyReadState, "ready");
  assert.equal(panel.state.proxyPort, 43126);
  assert.equal(panel.state.proxyPublic, true);
  assert.equal(panel.state.proxyDraft, true);
});

for (const reply of [
  { ok: false, status: 503, data: {} },
  { ok: true, data: null },
  response(0), response(65536), response("43126"),
]) {
  test(`unknown proxy port exposes a read error and can recover (${JSON.stringify(reply)})`, async t => {
    let current = reply;
    let writes = 0;
    const { panel } = fixture(t, {
      webProxyPort: async () => current,
      changeWebProxyPort: async () => { writes++; return response(); },
    });
    await panel.fetchWebProxyPort();
    assert.equal(panel.state.proxyReadState, "error");
    assert.equal(panel.state.proxyPort, null);
    await panel.setWebProxyPublic(true);
    await panel.changeWebProxyPort();
    assert.equal(writes, 0);
    current = response(43127, true);
    await panel.fetchWebProxyPort();
    assert.equal(panel.state.proxyReadState, "ready");
    assert.equal(panel.state.proxyPort, 43127);
    assert.equal(panel.state.proxyPublic, true);
  });
}

test("partial proxy replies preserve a known port while keeping scope unknown", async t => {
  const { panel } = fixture(t, { webProxyPort: async () => ({ ok: true, data: { port: 43126 } }) });
  await panel.fetchWebProxyPort();
  assert.equal(panel.state.proxyReadState, "error");
  assert.equal(panel.state.proxyPort, 43126);
  assert.equal(panel.state.proxyPublic, null);
});

test("network failure clears stale proxy facts and retry restores readiness", async t => {
  t.mock.method(console, "error", () => {});
  let fail = false;
  const { panel } = fixture(t, { webProxyPort: async () => {
    if (fail) throw new Error("network unavailable");
    return response();
  } });
  await panel.fetchWebProxyPort();
  fail = true;
  await panel.fetchWebProxyPort();
  assert.equal(panel.state.proxyReadState, "error");
  assert.equal(panel.state.proxyPort, null);
  assert.equal(panel.state.proxyPublic, null);
  assert.equal(panel.state.entryLogin, null);
  fail = false;
  await panel.fetchWebProxyPort();
  assert.equal(panel.state.proxyReadState, "ready");
});

for (const outcome of ["success", "failure"]) {
  test(`stale ${outcome} cannot overwrite a newer proxy read`, async t => {
    t.mock.method(console, "error", () => {});
    const held = deferred();
    let reads = 0;
    const { panel } = fixture(t, { webProxyPort: () => ++reads === 1 ? held.promise : Promise.resolve(response(43127, true)) });
    const old = panel.fetchWebProxyPort();
    await panel.fetchWebProxyPort();
    if (outcome === "success") held.resolve(response());
    else held.reject(new Error("old failure"));
    await old;
    assert.equal(panel.state.proxyReadState, "ready");
    assert.equal(panel.state.proxyPort, 43127);
    assert.equal(panel.state.proxyPublic, true);
  });
}

test("a proxy write invalidates in-flight reads and settles the loading state", async t => {
  const held = deferred();
  const writes = [];
  let reads = 0;
  let modals = 0;
  const { panel } = fixture(t, {
    webProxyPort: async () => ++reads === 1 ? response(43126, true) : held.promise,
    changeWebProxyPort: async (port, publicAccess) => { writes.push([port, publicAccess]); return { ok: true, data: { success: true, port } }; },
  }, async () => ++modals === 1 ? "43127" : true);
  await panel.fetchWebProxyPort();
  const old = panel.fetchWebProxyPort();
  await panel.changeWebProxyPort();
  held.resolve(response());
  await old;
  assert.deepEqual(writes, [[43127, true]]);
  assert.equal(panel.state.proxyReadState, "ready");
  assert.equal(panel.state.proxyPort, 43127);
  assert.equal(panel.state.proxyPublic, true);
  assert.equal(panel.state.pending, false);
  assert.equal(panel.state.saving, false);
});

test("destroyed settings panel ignores late reads and cannot restart them", async t => {
  const held = deferred();
  let reads = 0;
  const { panel } = fixture(t, { webProxyPort: () => { reads++; return held.promise; } });
  const pending = panel.fetchWebProxyPort();
  panel.destroy();
  held.resolve(response());
  await pending;
  assert.equal(panel.state.proxyPort, null);
  assert.notEqual(panel.state.proxyReadState, "loading");
  await panel.fetchWebProxyPort();
  assert.equal(reads, 1);
});

test("empty string modal result is treated as invalid input rather than cancel", async t => {
  const { panel, messages } = fixture(t, {
    changePort: async () => { throw new Error("must not write"); },
  }, async () => "");
  await panel.changeServicePort();
  assert.deepEqual(messages, ["端口无效：请输入 0（自动分配）或 1024–65535 之间的端口"]);
});

for (const scenario of [
  {
    name: "business conflict",
    reply: { ok: false, status: 400, data: { success: false, code: "supervisor_port_in_use", message: "后端中文" } },
    expected: "端口 19331 已被管理控制台占用，请改用 0 或空闲端口",
  },
  {
    name: "kernel conflict on proxy",
    reply: { ok: false, status: 400, data: { success: false, code: "kernel_port_in_use", message: "后端中文" } },
    expected: "端口 19331 已被 QwenPaw 内核占用，请改用 0 或空闲端口",
  },
  {
    name: "range code",
    reply: { ok: false, status: 400, data: { success: false, code: "invalid_port_range", message: "后端中文" } },
    expected: "端口 19331 无效，请填写 0（自动分配）或 1024–65535 之间的端口",
  },
  {
    name: "http 503 non-port error",
    reply: { ok: false, status: 503, data: { success: false, message: "中文内部错误" } },
    expected: "暂时无法校验端口 19331，请检查连接并稍后重试（未修改端口配置）",
  },
]) {
  test(`precheck ${scenario.name} stops before confirm dialog and write POST`, async t => {
    const modalCalls = [];
    const checks = [];
    const posts = [];
    const { panel, messages } = fixture(t, {
      checkPort: async (port, target) => { checks.push([port, target]); return scenario.reply; },
      changePort: async (port) => { posts.push(port); return { ok: true, data: { success: true } }; },
      changeWebProxyPort: async (port) => { posts.push(port); return { ok: true, data: { success: true, port } }; },
    }, async (opts) => {
      modalCalls.push(opts);
      return modalCalls.length === 1 ? "19331" : true;
    });
    await panel.changeServicePort();
    assert.deepEqual(checks, [[19331, "kernel"]]);
    assert.equal(modalCalls.length, 1);
    assert.deepEqual(posts, []);
    assert.deepEqual(messages, [scenario.expected]);
  });
}

test("network rejection in precheck gives honest retry hint without entering confirm dialog", async t => {
  let modalCount = 0;
  const { panel, messages } = fixture(t, {
    checkPort: async () => { throw new Error("network down"); },
    changePort: async () => { throw new Error("must not POST"); },
  }, async () => { modalCount++; return "19332"; });
  await panel.changeServicePort();
  assert.equal(modalCount, 1);
  assert.deepEqual(messages, ["暂时无法校验端口 19332，请检查连接并稍后重试（未修改端口配置）"]);
});

test("precheck success opens confirm dialog and preserves write POST and refresh contract", async t => {
  const calls = [];
  const modalTitles = [];
  const { panel } = fixture(t, {
    checkPort: async (port, target) => { calls.push(["check", port, target]); return { ok: true, status: 200, data: { success: true, valid: true } }; },
    changePort: async (port) => { calls.push(["post", port]); return { ok: true, status: 200, data: { success: true, message: "ok" } }; },
  }, async (opts) => { modalTitles.push(opts.title); return modalTitles.length === 1 ? "19333" : true; });
  await panel.changeServicePort();
  assert.deepEqual(calls, [["check", 19333, "kernel"], ["post", 19333]]);
  assert.equal(modalTitles.length, 2);
});

test("stale precheck response after panel destroy cannot open confirm dialog", async t => {
  const held = deferred();
  let modalCount = 0;
  const { panel } = fixture(t, { checkPort: () => held.promise }, async () => { modalCount++; return "19334"; });
  const pending = panel.changeServicePort();
  await new Promise(resolve => setTimeout(resolve, 10));
  panel.destroy();
  held.resolve({ ok: true, status: 200, data: { success: true, valid: true } });
  await pending;
  assert.equal(modalCount, 1);
});

test("web proxy precheck passes web-proxy target and blocks write on conflict", async t => {
  const calls = [];
  let modalCount = 0;
  const { panel, messages } = fixture(t, {
    webProxyPort: async () => response(43126, false),
    checkPort: async (port, target) => { calls.push([port, target]); return { ok: false, status: 400, data: { success: false, code: "kernel_port_in_use", message: "中文" } }; },
    changeWebProxyPort: async () => { throw new Error("must not POST"); },
  }, async () => { modalCount++; return "43127"; });
  await panel.fetchWebProxyPort();
  await panel.changeWebProxyPort();
  assert.deepEqual(calls, [[43127, "web-proxy"]]);
  assert.equal(modalCount, 1);
  assert.deepEqual(messages, ["端口 43127 已被 QwenPaw 内核占用，请改用 0 或空闲端口"]);
});

test("web proxy precheck enforces port 0 auto and conflict success flow", async t => {
  const calls = [];
  let modalCount = 0;
  const { panel } = fixture(t, {
    webProxyPort: async () => response(43126, true),
    checkPort: async (port, target) => { calls.push(["check", port, target]); return { ok: true, status: 200, data: { success: true } }; },
    changeWebProxyPort: async (port, pub) => { calls.push(["post", port, pub]); return { ok: true, status: 200, data: { success: true, port: port || 44321 } }; },
  }, async () => { modalCount++; return modalCount === 1 ? "0" : true; });
  await panel.fetchWebProxyPort();
  await panel.changeWebProxyPort();
  assert.deepEqual(calls, [["check", 0, "web-proxy"], ["post", 0, true]]);
  assert.equal(panel.state.proxyPort, 44321);
});
