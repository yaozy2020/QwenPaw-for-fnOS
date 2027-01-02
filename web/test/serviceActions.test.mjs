import test from "node:test";
import assert from "node:assert/strict";
import { createServiceActions } from "../src/serviceActions.ts";

const success = { ok: true, status: 200, data: { success: true } };
function deferred() {
  let resolve;
  const promise = new Promise(done => { resolve = done; });
  return { promise, resolve };
}
function fixture({ confirm = async () => true, request = async () => success, refresh = async () => {} } = {}) {
  const service = { reachable: true, recovery: "", data: { installed: true }, versionValue: "2.3.0" };
  const calls = [], messages = [], confirmations = [];
  const actions = createServiceActions({
    service,
    api: {
      async controlService(action) { calls.push(action); return request(); },
      async uninstallKernel() { calls.push("uninstall"); return request(); },
    },
    showModal(options) { confirmations.push(options); return confirm(); },
    showToast(message) { messages.push(message); },
    errorMessage: String,
    async fetchStatus() { calls.push("status"); await refresh(); },
    fetchLogs() { calls.push("logs"); },
  });
  return { actions, service, calls, messages, confirmations };
}
const invoke = (actions, command) => command === "uninstall" ? actions.uninstall() : actions.control(command);

for (const command of ["restart", "uninstall"]) {
  test(`${command} cancellation leaves the service untouched`, async () => {
    const { actions, calls } = fixture({ confirm: async () => false });
    await invoke(actions, command);
    assert.deepEqual(calls, []);
    assert.equal(actions.view.pending, "");
  });

  for (const change of [{ reachable: false }, { recovery: "manual recovery required" }]) {
    test(`${command} rechecks ${Object.keys(change)[0]} after confirmation`, async () => {
      const confirmation = deferred();
      const { actions, service, calls } = fixture({ confirm: () => confirmation.promise });
      const pending = invoke(actions, command);
      Object.assign(service, change);
      confirmation.resolve(true);
      await pending;
      assert.deepEqual(calls, []);
      assert.equal(actions.view.pending, "");
    });
  }

  test(`${command} excludes other commands until the status refresh finishes`, async () => {
    const response = deferred();
    const refresh = deferred();
    const refreshing = deferred();
    const { actions, calls, confirmations } = fixture({
      request: () => response.promise,
      refresh: () => { refreshing.resolve(); return refresh.promise; },
    });
    const pending = invoke(actions, command);
    await Promise.resolve();
    assert.ok(actions.view.pending);
    await actions.control("start");
    await actions.uninstall();
    assert.deepEqual(calls, [command]);
    assert.equal(confirmations.length, 1);
    response.resolve(success);
    await refreshing.promise;
    assert.ok(actions.view.pending);
    await actions.control("stop");
    assert.deepEqual(calls, [command, "status"]);
    refresh.resolve();
    await pending;
    assert.deepEqual(calls, [command, "status", "logs"]);
    assert.equal(actions.view.pending, "");
  });
}

test("concurrent confirmations submit only the first accepted service command", async () => {
  const confirmation = deferred();
  const response = deferred();
  const { actions, calls } = fixture({ confirm: () => confirmation.promise, request: () => response.promise });
  const control = actions.control("restart");
  const uninstall = actions.uninstall();
  confirmation.resolve(true);
  await uninstall;
  assert.deepEqual(calls, ["restart"]);
  response.resolve(success);
  await control;
  assert.deepEqual(calls, ["restart", "status", "logs"]);
});

test("failed commands release pending state and can be retried", async () => {
  let attempts = 0;
  const { actions, calls, messages } = fixture({ request: async () => {
    if (++attempts === 1) throw new Error("connection lost");
    if (attempts === 2) return { ok: true, status: 200, data: { success: false, message: "busy" } };
    return success;
  } });
  await actions.control("start");
  assert.equal(actions.view.pending, "");
  assert.match(actions.view.error, /connection lost/);
  await actions.uninstall();
  assert.equal(actions.view.pending, "");
  assert.match(actions.view.uninstallError, /busy/);
  assert.deepEqual(calls, ["start", "uninstall"]);
  await actions.control("start");
  assert.deepEqual(calls, ["start", "uninstall", "start", "status", "logs"]);
  // 失败信息留到同类操作的下一次开始：启动清掉启动的错误，卸载的错误仍在。
  assert.equal(actions.view.error, "");
  assert.match(actions.view.uninstallError, /busy/);
  await actions.uninstall();
  assert.equal(actions.view.uninstallError, "");
  assert.deepEqual(calls, ["start", "uninstall", "start", "status", "logs", "uninstall", "status", "logs"]);
});

test("start submits without a prompt while stop and restart still confirm", async () => {
  const { actions, calls, confirmations } = fixture();
  await actions.control("start");
  assert.deepEqual(confirmations, []);
  assert.deepEqual(calls, ["start", "status", "logs"]);
  await actions.control("stop");
  await actions.control("restart");
  assert.equal(confirmations.length, 2);
  assert.deepEqual(confirmations.map(options => options.type), ["danger", "primary"]);
});

test("uninstall requires a confirmed installed version before opening a prompt", async () => {
  const { actions, service, calls, confirmations } = fixture();
  service.versionValue = "";
  await actions.uninstall();
  const unconfirmed = actions.view.uninstallError;
  assert.notEqual(unconfirmed, "");
  service.data.installed = false;
  await actions.uninstall();
  assert.notEqual(actions.view.uninstallError, unconfirmed);
  assert.deepEqual(calls, []);
  assert.deepEqual(confirmations, []);
});
