import test from "node:test";
import assert from "node:assert/strict";
import { createInstallProgressPanel } from "../src/installProgressPanel.ts";
import { INSTALL_TASK_STORAGE_KEY } from "../src/installTask.mjs";

function deferred() {
  let resolve, reject;
  const promise = new Promise((yes, no) => { resolve = yes; reject = no; });
  return { promise, resolve, reject };
}
const flush = () => new Promise(resolve => setImmediate(resolve));
const response = data => ({ ok: true, status: 200, data });
const running = (seq = 42, instance = "worker-a") => ({
  success: true, seq, instance, upgrading: true, running: true, phase: "installing",
});

function fixture(t, { status = async () => response(running()), logs = async () => response({ success: true, logs: ["task output"] }) } = {}) {
  const originalWindow = globalThis.window;
  const originalDocument = globalThis.document;
  const timers = new Map();
  const stored = new Map();
  const messages = [], logQueries = [];
  let statusReads = 0, refreshes = 0, now = 100000, nextTimer = 0;
  t.mock.method(Date, "now", () => now);
  t.mock.method(globalThis, "setInterval", callback => { const id = ++nextTimer; timers.set(id, callback); return id; });
  t.mock.method(globalThis, "clearInterval", id => timers.delete(id));
  t.mock.method(console, "warn", () => {});
  t.mock.method(console, "error", () => {});
  globalThis.document = { hidden: false };
  globalThis.window = { sessionStorage: {
    getItem: key => stored.get(key) ?? null,
    setItem: (key, value) => stored.set(key, value),
    removeItem: key => stored.delete(key),
  } };
  const panel = createInstallProgressPanel({
    api: {
      upgradeStatus: () => { statusReads++; return status(); },
      upgradeLogs: (seq, instance) => { logQueries.push({ seq, instance }); return logs(seq, instance); },
    },
    showToast: message => messages.push(message), errorMessage: String,
    fetchStatus: async () => { refreshes++; },
  });
  t.after(() => {
    panel.destroy();
    globalThis.window = originalWindow;
    globalThis.document = originalDocument;
  });
  return {
    panel, timers, messages, logQueries,
    identity: () => JSON.parse(stored.get(INSTALL_TASK_STORAGE_KEY) ?? "null"),
    get statusReads() { return statusReads; },
    get refreshes() { return refreshes; },
    async tick(ms = 1600) {
      now += ms;
      for (const callback of [...timers.values()]) await callback();
      await flush();
    },
  };
}

test("lost receipt only accepts the exact request, even when a different task is active", async t => {
  const result = { ...running(43), request_id: "other" };
  const host = fixture(t, { status: async () => response(result) });
  host.panel.begin("2.4.0", "upgrade", { seq: 42, instance: "worker-a", request_id: "mine" });
  await host.tick();
  assert.equal(host.panel.view.display, "unconfirmed");
  assert.equal(host.panel.view.owned, false);
  assert.equal(host.timers.size, 0);
  assert.deepEqual(host.logQueries, []);
  assert.equal(host.identity(), null);
});

test("lost receipt recognizes its own fast terminal result and clears persisted identity", async t => {
  const request = { seq: 42, instance: "worker-a", request_id: "mine" };
  const host = fixture(t, { status: async () => response({ ...request, seq: 43, phase: "done", upgrading: false, success: true }) });
  host.panel.begin("2.4.0", "upgrade", request);
  assert.equal(host.identity().request_id, "mine");
  await host.tick();
  assert.equal(host.panel.view.display, "done");
  assert.equal(host.identity(), null);
});

test("a restarted supervisor cannot keep the previous task polling forever", async t => {
  const host = fixture(t, { status: async () => response(running(42, "worker-b")) });
  host.panel.attach(42, "worker-a");
  await host.tick();
  assert.equal(host.panel.view.display, "unconfirmed");
  assert.equal(host.timers.size, 0);
  assert.equal(host.identity(), null);
});

test("install output is retained before a terminal element is mounted", async t => {
  const { panel, logQueries } = fixture(t);
  panel.attach(42, "worker-a");
  await flush();
  assert.deepEqual(panel.view.lines, ["task output"]);
  assert.deepEqual(logQueries, [{ seq: 42, instance: "worker-a" }]);
});

for (const outcome of ["success", "failure"]) {
  test(`late running-task ${outcome} cannot replace a newer install`, async t => {
    const held = deferred();
    let reads = 0;
    const host = fixture(t, { status: () => ++reads === 1 ? held.promise : Promise.resolve(response(running(99, "worker-b"))) });
    const pending = host.panel.attachRunning();
    const run = host.panel.begin("2.4.0", "upgrade");
    host.panel.accept(99, "worker-b");
    await flush();
    if (outcome === "success") held.resolve(response(running()));
    else held.reject(new Error("old request failed"));
    await pending;
    assert.equal(host.panel.isCurrent(run), true);
    assert.deepEqual(host.identity(), { seq: 99, instance: "worker-b" });
    assert.match(host.panel.view.title, /2\.4\.0/);
    assert.deepEqual(host.messages, []);
  });

  test(`late running-task ${outcome} cannot reopen a destroyed panel`, async t => {
    const held = deferred();
    const host = fixture(t, { status: () => held.promise });
    const pending = host.panel.attachRunning();
    host.panel.destroy();
    if (outcome === "success") held.resolve(response(running()));
    else held.reject(new Error("old request failed"));
    await pending;
    assert.equal(host.panel.view.open, false);
    assert.equal(host.timers.size, 0);
    assert.equal(host.identity(), null);
    assert.deepEqual(host.messages, []);
    assert.equal(host.statusReads, 1);
  });
}

test("starting shows server elapsed seconds and reads pip output again only at completion", async t => {
  let current = running(), line = "pip";
  const host = fixture(t, { status: async () => response(current),
    logs: async () => response({ success: true, logs: [{ message: line }] }) });
  host.panel.attach(42, "worker-a");
  await flush();
  const initial = host.panel.view.lines;
  current = { ...running(), phase: "starting", starting_secs: 20 };
  await host.tick();
  assert.equal(host.panel.view.lines, initial);
  assert.equal(host.logQueries.length, 2);
  current = { ...current, starting_secs: 40 };
  await host.tick();
  assert.match(host.panel.view.subtitle, /40/);
  assert.equal(host.logQueries.length, 2);
  line = "done";
  current = { ...current, phase: "done", running: false, upgrading: false, success: true };
  await host.tick();
  assert.equal(host.logQueries.length, 3);
  assert.deepEqual(host.panel.view.lines, [{ message: "done" }]);
  assert.equal(host.timers.size, 0);
});

test("late task logs are discarded after switching task identities", async t => {
  const held = deferred();
  const host = fixture(t, {
    logs: seq => seq === 42 ? held.promise : Promise.resolve(response({ success: true, logs: ["new task"] })),
    status: async () => response(running(43)),
  });
  host.panel.attach(42, "worker-a");
  host.panel.attach(43, "worker-a");
  held.resolve(response({ success: true, logs: ["old task"] }));
  await flush();
  assert.deepEqual(host.panel.view.lines, []);
  host.panel.resume();
  await flush();
  assert.deepEqual(host.panel.view.lines, ["new task"]);
  assert.deepEqual(host.identity(), { seq: 43, instance: "worker-a" });
});

for (const outcome of ["done", "failed"]) {
  test(`verified ${outcome} stops polling and preserves output when the last log read is empty`, async t => {
    let data = running(), lines = ["task output"];
    const host = fixture(t, {
      status: async () => response(data),
      logs: async () => response({ success: true, logs: lines }),
    });
    host.panel.attach(42, "worker-a");
    await flush();
    lines = [];
    data = { ...data, phase: outcome, upgrading: false, running: false };
    await host.tick();
    assert.equal(host.panel.view.spinner, false);
    assert.equal(host.panel.view.icon, true);
    assert.equal(host.panel.view.success, outcome === "done");
    assert.equal(host.panel.view.minimize, false);
    assert.equal(host.panel.view.close, true);
    assert.equal(host.panel.view.steps.outcome, outcome);
    assert.deepEqual(host.panel.view.lines, ["task output"]);
    assert.equal(host.timers.size, 0);
    assert.equal(host.identity(), null);
    assert.equal(host.refreshes, 1);
  });
}

test("a disconnected owned task can resume observation without changing identity", async t => {
  let connected = false;
  const host = fixture(t, { status: async () => connected ? response(running()) : { ok: false, status: 503 } });
  host.panel.attach(42, "worker-a");
  await flush();
  for (let i = 0; i < 5; i++) await host.tick();
  assert.equal(host.timers.size, 0);
  assert.equal(host.panel.view.spinner, false);
  assert.equal(host.panel.view.minimize, true);
  assert.equal(host.panel.view.close, true);
  assert.deepEqual(host.identity(), { seq: 42, instance: "worker-a" });
  host.panel.close();
  connected = true;
  host.panel.showTaskDetails();
  await flush();
  assert.equal(host.panel.view.spinner, true);
  assert.equal(host.panel.view.icon, false);
  assert.equal(host.panel.view.close, false);
  assert.equal(host.timers.size, 1);
  assert.deepEqual(host.identity(), { seq: 42, instance: "worker-a" });
});

test("unconfirmed requests stop observation without claiming a task or reporting success", async t => {
  const host = fixture(t, { status: async () => response({ ...running(), phase: "idle", upgrading: false, running: false }) });
  host.panel.begin("2.4.0", "install");
  await flush();
  await host.tick(10001);
  assert.equal(host.panel.view.spinner, false);
  assert.equal(host.panel.view.icon, false);
  assert.equal(host.panel.view.close, true);
  assert.equal(host.panel.view.minimize, false);
  assert.equal(host.panel.view.owned, false);
  assert.equal(host.timers.size, 0);
  assert.equal(host.identity(), null);
  assert.equal(host.refreshes, 0);
});

test("observation timeout retains the owned task for later recovery", async t => {
  const host = fixture(t);
  host.panel.attach(42, "worker-a");
  await flush();
  await host.tick(10 * 60 * 1000 + 1);
  assert.equal(host.panel.view.spinner, false);
  assert.equal(host.panel.view.icon, true);
  assert.equal(host.panel.view.success, false);
  assert.equal(host.panel.view.close, true);
  assert.equal(host.panel.view.minimize, true);
  assert.equal(host.panel.view.steps.outcome, null);
  assert.equal(host.timers.size, 0);
  assert.deepEqual(host.identity(), { seq: 42, instance: "worker-a" });
});

test("failure to reread a completed task does not turn it into a background installation", async t => {
  let connected = true;
  const host = fixture(t, { status: async () => connected
    ? response({ ...running(), phase: "done", upgrading: false, running: false })
    : { ok: false, status: 503 } });
  host.panel.attach(42, "worker-a");
  await flush();
  connected = false;
  for (let i = 0; i < 6; i++) {
    host.panel.close();
    host.panel.showTaskDetails();
    await flush();
  }
  assert.equal(host.panel.view.icon, true);
  assert.equal(host.panel.view.success, false);
  assert.equal(host.panel.view.close, true);
  assert.equal(host.panel.view.minimize, false);
  assert.equal(host.panel.view.steps.outcome, "done");
  assert.equal(host.timers.size, 0);
});
