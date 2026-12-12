import test from "node:test";
import assert from "node:assert/strict";
import { formatUptime, isStatusSnapshot } from "../src/statusStore.ts";
import { createStatusPanel } from "../src/statusPanel.ts";
import { authPresentation } from "../src/authPresentation.ts";
import { computed } from "vue";

test('uptime folds seconds at 24 hours and truncates to the last completed minute', () => {
  for (const [seconds, expected] of [[59, '59秒'], [60, '1分 0秒'], [3600, '01:00:00'],
    [86399, '23:59:59'], [86400, '1天 00:00'], [86459, '1天 00:00'], [86460, '1天 00:01'],
    [90065, '1天 01:01'], [172799, '1天 23:59'], [172800, '2天 00:00']]) {
    assert.equal(formatUptime(seconds), expected);
  }
});

const snapshot = {
  success: true, installed: true, running: true, pid: "421", startAt: 1794900000,
  version: "2.3.0", adopted: false, authEnabled: true, authStatus: "protected",
  port: 18088, cpu: 1.5, memKB: 102400,
  install: {
    phase: "installing", fetched: 0, message: "", error: "", seq: 42, instance: "worker-a",
    running: true, recovery_required: false, recovery_error: "",
  },
};

test("complete Rust status snapshots accept running, stopped and uninstalled states", () => {
  assert.equal(isStatusSnapshot(snapshot), true);
  assert.equal(isStatusSnapshot({ ...snapshot, pid: 421 }), true);
  assert.equal(isStatusSnapshot({ ...snapshot, cpu: null }), true, 'first CPU delta is unknown');
  assert.equal(isStatusSnapshot({ ...snapshot, port: 0 }), true, 'zero selects automatic port assignment');
  assert.equal(isStatusSnapshot({
    ...snapshot, installed: false, running: false, pid: "0", startAt: 0, version: "",
    authEnabled: false, authStatus: "unknown", cpu: 0, memKB: 0,
    install: { running: false },
  }), true);
  assert.deepEqual(snapshot.install, {
    phase: "installing", fetched: 0, message: "", error: "", seq: 42, instance: "worker-a",
    running: true, recovery_required: false, recovery_error: "",
  }, "validation must leave installation task identity untouched");
});

test("resource metrics do not replace the process snapshot object", async () => {
  const originalWindow = globalThis.window;
  const originalDocument = globalThis.document;
  globalThis.window = { setInterval, clearInterval };
  globalThis.document = { hidden: false };
  try {
    const panel = createStatusPanel({
      api: { status: async () => ({ ok: true, status: 200, data: snapshot }) },
      errorMessage: String,
      visible: () => true,
    });
    await panel.refresh();
    const before = panel.view.data;
    panel.consumeMetrics(JSON.stringify({ pid: 421, startAt: snapshot.startAt, cpu: 12.5, memKB: 2048 }));
    assert.equal(panel.view.data, before);
    assert.equal(panel.view.cpu, 12.5);
    assert.equal(panel.view.memKB, 2048);
    panel.destroy();
  } finally {
    globalThis.window = originalWindow;
    globalThis.document = originalDocument;
  }
});

function statusFixture(t, fetchStatus) {
  const originalWindow = globalThis.window;
  const originalDocument = globalThis.document;
  const timers = new Set();
  globalThis.window = {
    setInterval(callback) { timers.add(callback); return callback; },
    clearInterval(callback) { timers.delete(callback); },
  };
  globalThis.document = { hidden: false };
  const effects = { requests: 0 };
  const panel = createStatusPanel({
    api: { status: () => { effects.requests++; return fetchStatus(); } },
    errorMessage: String,
    visible: () => true,
  });
  t.after(() => {
    panel.destroy();
    globalThis.window = originalWindow;
    globalThis.document = originalDocument;
  });
  return { panel, timers, effects };
}

test("HTTP status without a port does not display the default as a real value", async t => {
  const data = { ...snapshot };
  delete data.port;
  const { panel } = statusFixture(t, async () => ({ ok: true, status: 200, data }));
  await panel.refresh();
  assert.equal(panel.view.servicePort, "—");
});

test("HTTP status never infers authentication from a missing authStatus", async t => {
  let data = { ...snapshot };
  const { panel } = statusFixture(t, async () => ({ ok: true, status: 200, data }));
  for (const authStatus of ["protected", "disabled", "uninitialized", "unknown"]) {
    data = { ...snapshot, authStatus };
    await panel.refresh();
    assert.equal(panel.view.auth.label, authPresentation(authStatus).label);
  }
  for (const authStatus of ["initial", "unexpected"]) {
    data = { ...snapshot, authStatus };
    await panel.refresh();
    assert.equal(panel.view.auth.label, authPresentation("unknown").label);
  }
  for (const authEnabled of [undefined, false, true]) {
    data = { ...snapshot, authEnabled };
    delete data.authStatus;
    await panel.refresh();
    assert.equal(panel.view.auth.label, authPresentation("unknown").label, `authEnabled=${authEnabled} is not an auth status`);
  }
});

for (const outcome of ["success", "failure"]) {
  test(`destroyed status panel ignores late ${outcome} and cannot restart its timer`, async t => {
    let resolve, reject;
    const held = new Promise((yes, no) => { resolve = yes; reject = no; });
    const { panel, timers, effects } = statusFixture(t, () => held);
    t.mock.method(console, "error", () => {});
    const pending = panel.refresh();
    panel.destroy();
    if (outcome === "success") resolve({ ok: true, status: 200, data: snapshot });
    else reject(new Error("late network failure"));
    await pending;
    assert.equal(panel.view.data, null);
    assert.equal(panel.view.reachable, null);
    assert.equal(panel.view.backupAvailable, false);
    assert.equal(timers.size, 0);
    assert.deepEqual(effects, { requests: 1 });
    await panel.refresh();
    await panel.consumeSnapshot(JSON.stringify(snapshot));
    await panel.recoverEvents();
    panel.viewChanged();
    assert.equal(panel.view.data, null);
    assert.equal(timers.size, 0);
    assert.deepEqual(effects, { requests: 1 });
  });
}

test("service consumers derive installation and backup availability across snapshot transitions", async t => {
  let data = { ...snapshot };
  const { panel } = statusFixture(t, async () => {
    if (!data) throw new Error("offline");
    return { ok: true, status: 200, data };
  });
  t.mock.method(console, "error", () => {});
  const available = computed(() => [panel.view.needsInstaller, panel.view.backupAvailable]);
  assert.deepEqual(available.value, [false, false]);
  await panel.refresh();
  assert.deepEqual(available.value, [false, true]);
  assert.equal(panel.view.servicePort, "18088");
  data = { ...snapshot, install: { running: false, recovery_required: true, recovery_error: "blocked" } };
  await panel.refresh();
  assert.deepEqual(available.value, [false, false]);
  data = { ...snapshot, installed: false, running: false, install: { running: false } };
  await panel.refresh();
  assert.deepEqual(available.value, [true, false]);
  assert.equal(panel.view.versionValue, "");
  data = { ...data, install: { running: true } };
  await panel.refresh();
  assert.deepEqual(available.value, [false, false]);
  data = null;
  await panel.refresh();
  assert.deepEqual(available.value, [false, false]);
  assert.equal(panel.view.auth.label, authPresentation("offline").label);
  data = { ...snapshot, version: "2.3.0.post1", port: 18089 };
  await panel.refresh();
  assert.deepEqual(available.value, [false, true]);
  assert.equal(panel.view.versionValue, "2.3.0.post1");
  assert.equal(panel.view.servicePort, "18089");
});

test("partial, failed, malformed and wrongly typed event data cannot become service state", () => {
  for (const value of [null, [], "snapshot", {}, { ok: false }, { success: false },
    { success: true, installed: true, running: false }]) {
    assert.equal(isStatusSnapshot(value), false, JSON.stringify(value));
  }
  for (const field of ["success", "installed", "running", "pid", "startAt", "version", "port", "cpu", "memKB", "authEnabled", "authStatus", "install"]) {
    const partial = { ...snapshot };
    delete partial[field];
    assert.equal(isStatusSnapshot(partial), false, `missing ${field}`);
  }
  for (const patch of [
    { success: false }, { installed: "true" }, { running: "false" },
    { pid: "<script>" }, { pid: -1 }, { pid: 0.5 }, { pid: null },
    { startAt: -1 }, { startAt: Infinity }, { startAt: "1794900000" },
    { cpu: NaN }, { cpu: "1.5" }, { cpu: -1 }, { memKB: -1 },
    { version: {} }, { port: "18088" }, { port: 65536 },
    { authEnabled: "false" }, { authStatus: "unexpected" },
    { install: null }, { install: {} }, { install: { running: "false" } },
  ]) {
    assert.equal(isStatusSnapshot({ ...snapshot, ...patch }), false, JSON.stringify(patch));
  }
});
