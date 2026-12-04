import test from "node:test";
import assert from "node:assert/strict";
import { ApiClientError } from "../src/api.ts";
import { createInstallCoordinator } from "../src/installCoordinator.ts";

function coordinatorFixture(kind) {
  const calls = [];
  const coordinator = createInstallCoordinator({
    api: {
      upgradeStatus: async () => ({ ok: true, status: 200, data: { upgrading: false } }),
      upgrade: async () => { throw new ApiClientError(kind, "ambiguous acceptance"); },
    },
    progress: {
      begin: () => 1,
      isCurrent: () => true,
      attach: () => calls.push("attach"),
      close: () => calls.push("close"),
    },
    versionPanel: {
      selectedVersion: () => "2.3.0.post1",
      currentInstallActionKind: () => "install",
      currentRunningVersion: () => "",
      isRecommended: () => true,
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
    assert.deepEqual(calls, ["attach"]);
  });
}
