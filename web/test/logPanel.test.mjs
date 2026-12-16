import test from "node:test";
import assert from "node:assert/strict";
import { createLogPanel, matchesLogFilter } from "../src/logPanel.ts";

const cases = [
  ["ERROR gateway timeout", "error"],
  ["error gateway timeout", "error"],
  ["[Error] gateway timeout", "error"],
  ["2026-12-16 10:20:30 | WARNING | slow mirror", "warn"],
  ["2026-12-16T10:20:30.000Z error gateway timeout", "error"],
  ["warn slow mirror", "warn"],
  ["CRITICAL service unavailable", "error"],
  ["[fatal] service unavailable", "error"],
  ["INFO error counter reset after failed request", "info"],
  ["[debug] last ERROR was handled", "info"],
  ["0 failed, 12 passed", "info"],
  ["error_count=0", "info"],
  ["Failed to download package", "error"],
  ["Connection failed", "error"],
  ["下载失败，请重试", "error"],
  ["警告：连接缓慢", "warn"],
  ["Successfully installed qwenpaw", "info"],
];

for (const [text, expected] of cases) {
  test(`log severity filters classify ${JSON.stringify(text)}`, () => {
    for (const entry of [text, { message: text }, { entry: { message: text }, seq: 42 }]) {
      assert.equal(matchesLogFilter(entry, "error", ""), expected === "error");
      assert.equal(matchesLogFilter(entry, "warn", ""), expected !== "info");
      assert.equal(matchesLogFilter(entry, "all", ""), true);
    }
  });
}

test("log filters combine severity with a trimmed case-insensitive literal query", () => {
  assert.equal(matchesLogFilter("[error] Gateway /API/status", "error", "  /api/STATUS "), true);
  assert.equal(matchesLogFilter("[error] Gateway /API/status", "error", "timeout"), false);
  assert.equal(matchesLogFilter("INFO Gateway /API/status", "error", "gateway"), false);
});

function fixture(t, logs) {
  const downloads = [];
  const messages = [];
  const blobs = [];
  let reads = 0;
  t.mock.method(URL, "createObjectURL", blob => { blobs.push(blob); return "blob:test"; });
  t.mock.method(URL, "revokeObjectURL", () => {});
  const document = globalThis.document;
  const window = globalThis.window;
  globalThis.document = {
    addEventListener() {}, removeEventListener() {},
    body: { appendChild() {} },
    createElement(tag) {
      assert.equal(tag, "a");
      return { click() { downloads.push(this.download); }, remove() {} };
    },
  };
  globalThis.window = { setTimeout(callback) { callback(); } };
  const panel = createLogPanel({
    api: { logs: async tail => { reads++; assert.equal(tail, 2000); return logs(); } },
    showToast: message => messages.push(message), confirm: async () => true,
    errorMessage: String, visible: () => true,
  });
  t.after(() => { panel.destroy(); globalThis.document = document; globalThis.window = window; });
  return { panel, downloads, messages, blobs, get reads() { return reads; } };
}

test("empty unfiltered logs do not create a download and release the export guard", async t => {
  const f = fixture(t, () => ({ ok: true, data: { success: true, logs: [] } }));
  await f.panel.exportLogs();
  assert.equal(f.reads, 1);
  assert.deepEqual(f.downloads, []);
  assert.deepEqual(f.blobs, []);
  assert.match(f.messages.at(-1), /当前无日志可导出/);
  assert.equal(f.panel.view.exportBusy, false);
});

test("empty filtered logs do not read the API or create a download", async t => {
  const f = fixture(t, () => { throw new Error("unexpected read"); });
  await f.panel.exportLogs([]);
  assert.equal(f.reads, 0);
  assert.deepEqual(f.downloads, []);
  assert.match(f.messages.at(-1), /当前无筛选日志可导出/);
  assert.equal(f.panel.view.exportBusy, false);
});

test("nonempty exports preserve messages and trailing newlines", async t => {
  const f = fixture(t, () => ({ ok: true, data: { success: true, logs: ["one", { message: "two" }] } }));
  await f.panel.exportLogs();
  assert.match(f.downloads[0], /^qwenpaw-.*\.log$/);
  assert.equal(await f.blobs[0].text(), "one\ntwo\n");
  await f.panel.exportLogs([{ entry: "filtered", seq: 7 }]);
  assert.equal(f.reads, 1);
  assert.match(f.downloads[1], /^qwenpaw-filtered-.*\.log$/);
  assert.equal(await f.blobs[1].text(), "filtered\n");
  assert.equal(f.panel.view.exportBusy, false);
});

for (const reply of [
  { ok: false, status: 500, data: { message: "read rejected" } },
  { ok: true, status: 200, data: { success: false, logs: [] } },
  { ok: true, status: 200, data: { success: true, logs: null } },
]) {
  test(`failed export response creates no download (${JSON.stringify(reply)})`, async t => {
    const f = fixture(t, () => reply);
    await f.panel.exportLogs();
    assert.deepEqual(f.downloads, []);
    assert.match(f.messages.at(-1), /导出日志失败/);
    assert.equal(f.panel.view.exportBusy, false);
  });
}
