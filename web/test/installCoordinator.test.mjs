import test from "node:test";
import assert from "node:assert/strict";
import { ApiClientError } from "../src/api.ts";
import { createInstallCoordinator } from "../src/installCoordinator.ts";

function coordinatorFixture(kind, overrides = {}) {
  const calls = [];
  const coordinator = createInstallCoordinator({
    api: {
      upgradeStatus: async () => ({ ok: true, status: 200, data: { upgrading: false, seq: 0, instance: "worker-a" } }),
      upgrade: async () => { throw new ApiClientError(kind, "ambiguous acceptance"); },
      ...overrides,
    },
    progress: {
      view: { owned: false },
      begin: (version, action, task) => { calls.push(task); return 1; },
      resume: () => calls.push("reconcile"),
      isCurrent: () => true,
      attach: () => calls.push("attach"),
      close: () => calls.push("close"),
    },
    versionPanel: {
      selectedVersion: () => "2.3.0.post1",
      currentInstallActionKind: () => "install",
      currentRunningVersion: () => "",
      isAdapted: () => true,
      hasVersion: () => true,
      view: { backup: false },
    },
    currentMirror: () => "mirror",
    service: { recovery: "", reachable: true, data: { installed: false }, versionValue: "" },
    showModal: async () => true,
    showToast: message => calls.push(`toast:${message}`),
    errorMessage: String,
  });
  return { coordinator, calls };
}

for (const kind of ["network", "non-json", "json"]) {
  test(`${kind} acceptance failure reattaches instead of guessing failure`, async () => {
    const { coordinator, calls } = coordinatorFixture(kind);
    await coordinator.checkOrUpgrade();
    assert.deepEqual(calls, [{ seq: 0, instance: "worker-a", request_id: calls[0]?.request_id }, "reconcile"]);
    assert.match(calls[0].request_id, /^[0-9a-f]{32}$/);
  });
}

for (const status of [async () => { throw new Error("offline"); }, async () => ({ ok: true, data: { upgrading: false } })]) {
  test(`no write without an idle supervisor snapshot: ${status}`, async () => {
    let writes = 0;
    const { coordinator, calls } = coordinatorFixture("network", { upgradeStatus: status, upgrade: () => { writes++; } });
    await coordinator.checkOrUpgrade();
    assert.equal(writes, 0);
    assert.match(calls[0], /^toast:/);
  });
}

test("duplicate clicks share a single install attempt", async () => {
  let writes = 0;
  const { coordinator } = coordinatorFixture("network", { upgrade: async () => { writes++; throw new ApiClientError("network", "offline"); } });
  await Promise.all([coordinator.checkOrUpgrade(), coordinator.checkOrUpgrade()]);
  assert.equal(writes, 1);
});
