import test from "node:test";
import assert from "node:assert/strict";
import { compareVersion, createVersionPanel } from "../src/versionPanel.ts";
import { computed, ref } from "vue";

test("version actions follow the service version without a synchronized copy", async () => {
  const current = ref("2.3.0");
  const panel = createVersionPanel({
    currentVersion: () => current.value,
    showToast() {},
    api: { versionList: async () => ({ ok: true, status: 200, data: {
      success: true, recommended_version: "2.3.0.post1",
      versions: [{ version: "2.3.0", action: "reinstall" }, { version: "2.3.0.post1", action: "upgrade" }],
    } }) },
  });
  await panel.fetchVersionList();
  const action = computed(() => panel.currentInstallActionKind());
  assert.equal(action.value, "upgrade");
  current.value = "2.3.0.post1";
  assert.equal(panel.view.current, current.value);
  assert.equal(action.value, "reinstall");
  current.value = "2.4.0";
  assert.equal(action.value, "downgrade", "old server action must not override the new running version");
  current.value = "";
  assert.equal(panel.currentRunningVersion(), "");
  assert.equal(action.value, "install");
});

test("a version change during list loading invalidates actions for the previous version", async () => {
  const current = ref("2.3.0");
  let resolve;
  const response = new Promise(done => { resolve = done; });
  const panel = createVersionPanel({
    currentVersion: () => current.value, showToast() {}, api: { versionList: () => response },
  });
  const request = panel.fetchVersionList();
  current.value = "2.4.0";
  resolve({ ok: true, status: 200, data: {
    success: true, recommended_version: "2.3.0.post1",
    versions: [{ version: "2.3.0.post1", action: "upgrade" }],
  } });
  await request;
  assert.equal(panel.currentInstallActionKind(), "downgrade");
});

test("post1 baseline adaptation is identified and preselected by default", async () => {
  const panel = createVersionPanel({
    currentVersion: () => "", showToast() {}, api: { versionList: async () => ({ ok: true, status: 200, data: {
      success: true, recommended_version: "2.3.1.post1", adapted_version: "2.3.1.post1",
      adapted_versions: ["2.3.0.post1", "2.3.1", "2.3.1.post1"],
      versions: [
        { version: "2.3.1.post1", action: "install", is_beta: false },
        { version: "2.3.1", action: "install", is_beta: false },
        { version: "2.3.0.post1", action: "install", is_beta: false },
      ],
    } }) },
  });
  await panel.fetchVersionList();
  assert.deepEqual(panel.view.adapted, ["2.3.0.post1", "2.3.1", "2.3.1.post1"]);
  assert.equal(panel.selectedVersion(), "2.3.1.post1");
  assert.equal(panel.isAdapted(), true);
  assert.ok(panel.patchLabel("2.3.1.post1"));
  assert.equal(panel.patchLabel("2.3.1b2"), "");
});

test("a beta cannot be preselected even by an older service; unbundled manual beta stays unadapted", async () => {
  const data = {
    success: true, recommended_version: "2.3.1b3", adapted_versions: ["2.3.0.post1", "2.3.1", "2.3.1.post1"],
    versions: [
      { version: "2.3.1b3", is_beta: true }, { version: "2.3.1b2", is_beta: true },
      { version: "2.3.1.post1", is_beta: false }, { version: "2.3.1", is_beta: false },
      { version: "2.3.0.post1", is_beta: false }, { version: "2.3.0", is_beta: false },
    ],
  };
  const panel = createVersionPanel({ currentVersion: () => "", showToast() {},
    api: { versionList: async () => ({ ok: true, status: 200, data }) } });
  await panel.fetchVersionList();
  assert.equal(panel.selectedVersion(), "");
  data.recommended_version = "2.3.1.post1";
  await panel.fetchVersionList();
  assert.equal(panel.selectedVersion(), "2.3.1.post1");
  assert.equal(panel.patchLabel("2.3.0"), "");
  assert.ok(panel.patchLabel("2.3.1.post1"));
  for (const beta of ["2.3.1b2", "2.3.1b3"]) {
    assert.equal(panel.patchLabel(beta), "");
    panel.pickVersion(beta);
    assert.equal(panel.isAdapted(), false);
    await panel.fetchVersionList();
    assert.equal(panel.selectedVersion(), beta);
    await panel.fetchVersionList(true);
    assert.equal(panel.selectedVersion(), "2.3.1.post1");
  }
});

test("combined pre, post and dev versions preserve PEP 440 fallback ordering", () => {
  const ordered = [
    "2.3.0.dev1",
    "2.3.0a1.dev1",
    "2.3.0a1",
    "2.3.0a1.post1.dev1",
    "2.3.0a1.post1",
    "2.3.0b1",
    "2.3.0b1.post1",
    "2.3.0",
    "2.3.0.post1.dev1",
    "2.3.0.post1",
  ];
  for (let index = 0; index < ordered.length - 1; index += 1) {
    assert.equal(compareVersion(ordered[index], ordered[index + 1]), -1, `${ordered[index]} < ${ordered[index + 1]}`);
    assert.equal(compareVersion(ordered[index + 1], ordered[index]), 1);
  }
  assert.equal(compareVersion("2.3.0.post1", "2.3.0.post1"), 0);
});
