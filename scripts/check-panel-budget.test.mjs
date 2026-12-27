import test from "node:test";
import assert from "node:assert/strict";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { BUDGETS, checkPanelBudget } from "./check-panel-budget.mjs";

const INDEX = '<!doctype html><html><head><style>body{color:#000}</style></head><body><script>console.log("ok")</script></body></html>';
const CALLBACK = '<!doctype html><html><head><style>body{color:#111}</style></head><body><script>console.log("callback")</script></body></html>';

function fixture(t, { index = INDEX, callback = CALLBACK } = {}) {
  const directory = mkdtempSync(path.join(tmpdir(), "qwenpaw-panel-test-"));
  t.after(() => rmSync(directory, { recursive: true, force: true }));
  if (index !== null) writeFileSync(path.join(directory, "index.html"), index);
  if (callback !== null) writeFileSync(path.join(directory, "auth-callback.html"), callback);
  return directory;
}

test("a self-contained console within budget passes", t => {
  const report = checkPanelBudget({ dist: fixture(t) });
  assert.equal(report.ok, true, report.errors.join("; "));
  assert.deepEqual(report.errors, []);
  assert.ok(report.sizes.indexBrotli > 0 && report.sizes.indexGzip > 0);
});

test("exceeding a byte budget fails", t => {
  const report = checkPanelBudget({ dist: fixture(t), budgets: { ...BUDGETS, indexRaw: 16 } });
  assert.equal(report.ok, false);
  assert.ok(report.errors.some(message => message.includes("indexRaw")), report.errors.join("; "));
});

test("an oversized inline style block fails", t => {
  const report = checkPanelBudget({ dist: fixture(t), budgets: { ...BUDGETS, inlineCss: 4 } });
  assert.equal(report.ok, false);
  assert.ok(report.errors.some(message => message.includes("inlineCss")), report.errors.join("; "));
});

test("external script and stylesheet references fail", t => {
  const index = INDEX.replace("<script>", '<link rel="stylesheet" href="/app.css"><script src="/app.js"></script><script>');
  const report = checkPanelBudget({ dist: fixture(t, { index }) });
  assert.equal(report.ok, false);
  assert.equal(report.errors.filter(message => message.includes("external resource")).length, 2, report.errors.join("; "));
});

test("tags written inside an inline script body are not external references", t => {
  const index = INDEX.replace('console.log("ok")', 'console.log(\'<script src="/app.js"></script>\')');
  const report = checkPanelBudget({ dist: fixture(t, { index }) });
  assert.equal(report.ok, true, report.errors.join("; "));
});

test("data uri references stay self-contained", t => {
  const index = INDEX.replace("<script>", '<img src="data:image/png;base64,iVBORw0KGgo="><script>');
  const report = checkPanelBudget({ dist: fixture(t, { index }) });
  assert.equal(report.ok, true, report.errors.join("; "));
});

test("an unreplaced build placeholder fails", t => {
  const report = checkPanelBudget({ dist: fixture(t, { index: `${INDEX}<!-- __BUILD_ID__ -->` }) });
  assert.equal(report.ok, false);
  assert.ok(report.errors.some(message => message.includes("__BUILD_ID__")), report.errors.join("; "));
});

test("a missing console file is reported instead of silently passing", t => {
  const report = checkPanelBudget({ dist: fixture(t, { callback: null }) });
  assert.equal(report.ok, false);
  assert.ok(report.errors.some(message => message.includes("auth-callback.html is missing")), report.errors.join("; "));
});

test("a console without an inline style block fails", t => {
  const report = checkPanelBudget({ dist: fixture(t, { index: "<!doctype html><html><body><script>1</script></body></html>" }) });
  assert.equal(report.ok, false);
  assert.ok(report.errors.some(message => message.includes("inline <style>")), report.errors.join("; "));
});
