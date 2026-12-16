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
  const panel = createSettingsPanel({
    api, service: { reachable: true, servicePort: "8088" }, showModal,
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
