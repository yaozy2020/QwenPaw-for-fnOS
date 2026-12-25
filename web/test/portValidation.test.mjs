import test from "node:test";
import assert from "node:assert/strict";
import { createApiClient } from "../src/api.ts";
import { localizeBackendMessage, tFor } from "../src/i18n.ts";
import { operationSucceeded } from "../src/apiResult.ts";

test("api.checkPort issues a read-only GET to port/check with port and target query", async () => {
  const calls = [];
  const client = createApiClient({
    pathname: "/app/qwenpaw/",
    cookie: () => "qwenpaw_csrf=csrf-token",
    now: () => 777,
    fetch: async (url, init = {}) => {
      calls.push({ url, method: init.method || "GET", body: init.body ?? null });
      return new Response(JSON.stringify({ ok: true, success: true, valid: true, port: 19340 }), {
        status: 200,
        headers: { "content-type": "application/json" },
      });
    },
  });
  const result = await client.checkPort(19340, "web-proxy");
  assert.equal(result.ok, true);
  assert.equal(result.data.valid, true);
  assert.deepEqual(calls, [{
    url: "/app/qwenpaw/api/port/check?port=19340&target=web-proxy&_t=777",
    method: "GET",
    body: null,
  }]);
});

test("new port error codes localize with port parameter in zh-CN and en without fallback leakage", () => {
  for (const [code, zh, en] of [
    ["invalid_port_range", "端口 19340 无效，请填写 0（自动分配）或 1024–65535 之间的端口", "Port 19340 is invalid. Enter 0 for automatic assignment or a port from 1024 to 65535."],
    ["supervisor_port_in_use", "端口 19340 已被管理控制台占用，请改用 0 或空闲端口", "Port 19340 is already in use by the management console. Use 0 or another available port instead."],
    ["kernel_port_in_use", "端口 19340 已被 QwenPaw 内核占用，请改用 0 或空闲端口", "Port 19340 is already in use by the QwenPaw kernel. Use 0 or another available port instead."],
  ]) {
    assert.equal(localizeBackendMessage(code, "raw", "zh-CN", { port: 19340 }), zh);
    assert.equal(localizeBackendMessage(code, "raw", "en", { port: 19340 }), en);
    assert.equal(/[\u4e00-\u9fff]/.test(localizeBackendMessage(code, "raw", "en", { port: 19340 })), false);
  }
  assert.equal(localizeBackendMessage("unknown_code", "fallback raw", "en", { port: 1 }), "fallback raw");
  assert.equal(localizeBackendMessage("service_started", "raw", "en"), tFor("en", "backend.service_started"));
});

test("operationSucceeded localizes write-path port conflict codes without requiring params", () => {
  assert.throws(
    () => operationSucceeded({ ok: false, status: 400, data: { success: false, code: "unknown_port_code", message: "fallback detail" } }),
    /fallback detail/,
  );
});
