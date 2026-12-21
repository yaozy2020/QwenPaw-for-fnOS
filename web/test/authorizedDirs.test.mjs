import test from "node:test";
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { buildAuthorizationUrl, parseAuthCallback, mergeProjectDirs, removeProjectDir, bindAuthorizedDirectory, unlinkAuthorizedDirectory, loadProjectDirs, checkDirectory, readAuthorizationResult, authorizeDirectory, requestDirectory, AppAuthorizationError, WorkspaceUnavailable } from "../src/authorizedDirs.ts";

function jsonBody(body, init = {}) {
  return new Response(body, { ...init, headers: { "content-type": "application/json", ...init.headers } });
}

test("package declares the fnOS file authorization scopes used by the picker", async () => {
  const resource = JSON.parse(await readFile(new URL("../../config/resource", import.meta.url), "utf8"));
  assert.deepEqual(new Set(resource["api-scope"]), new Set([
    "trim.file.sharedAccess",
    "trim.file.userAccess",
    "trim.file.userAcl",
    "trim.file.path",
  ]));
  const manifest = await readFile(new URL("../../manifest", import.meta.url), "utf8");
  assert.match(manifest, /^micro_app\s*=\s*true$/m);
});

test("authorization URL preserves state, directory mode and callback", () => {
  const url = new URL(buildAuthorizationUrl("https://nas.example:5667", "state-1", "/app/qwenpaw/auth-callback.html"));
  assert.equal(url.pathname, "/app-auth/pick-user-file");
  assert.equal(url.searchParams.get("appName"), "qwenpaw");
  assert.equal(url.searchParams.get("directory"), "true");
  assert.equal(url.searchParams.get("redirectUri"), "https://nas.example:5667/app/qwenpaw/auth-callback.html");
  assert.equal(url.searchParams.get("state"), "state-1");
});

test("reauthorization URL targets the selected directory", () => {
  const url = new URL(buildAuthorizationUrl("https://nas.example", "state-2", "/callback", "/vol1/work"));
  assert.equal(url.pathname, "/app-auth/authorize-user-file");
  assert.equal(url.searchParams.get("path"), "/vol1/work");
});

test("callback accepts only the matching state and returns paths", () => {
  const result = parseAuthCallback("?status=success&method=pick-user-file&state=abc&path=%5B%22%2Fvol1%2Fwork%22%5D", "abc");
  assert.deepEqual(result.paths, ["/vol1/work"]);
  const reauthorized = parseAuthCallback("?status=success&method=authorizeUserFile&state=abc", "abc");
  assert.equal(reauthorized.method, "authorizeUserFile");
  assert.deepEqual(reauthorized.paths, []);
  assert.throws(() => parseAuthCallback("?status=success&method=pick-user-file&state=other&path=%5B%22%2Fvol1%2Fwork%22%5D", "abc"));
  assert.throws(() => parseAuthCallback("?status=cancel&method=pick-user-file&state=abc", "abc"));
});

test("merge preserves existing entries and deduplicates by normalized path", () => {
  const existing = [{ path: "/vol1/work", label: "代码" }, { path: "/vol1/docs", label: "资料" }];
  assert.deepEqual(
    mergeProjectDirs(existing, "/vol1/work/", "新名称"),
    [{ path: "/vol1/work", label: "新名称" }, { path: "/vol1/docs", label: "资料" }],
  );
  assert.deepEqual(
    mergeProjectDirs(existing, "/vol1/media", "媒体"),
    [...existing, { path: "/vol1/media", label: "媒体" }],
  );
});

test("remove only unlinks the selected directory", () => {
  const entries = [{ path: "/vol1/work" }, { path: "/vol1/docs" }];
  assert.deepEqual(removeProjectDir(entries, "/vol1/work/"), [{ path: "/vol1/docs" }]);
});

test("removing the last project directory uses the upstream DELETE route", async () => {
  const originalFetch = globalThis.fetch;
  const calls = [];
  globalThis.fetch = async (input, init = {}) => {
    calls.push({ url: String(input), method: init.method || "GET" });
    return jsonBody(JSON.stringify({ project_dirs: [{ path: "/vol1/work" }] }), { status: 200 });
  };
  try {
    await unlinkAuthorizedDirectory("/vol1/work");
  } finally {
    globalThis.fetch = originalFetch;
  }
  assert.deepEqual(calls.map(call => call.method), ["GET", "DELETE"]);
});

test('workspace distinguishes an unavailable list from a 503 with a specific explanation', async t => {
  const responses = [jsonBody('{', { status: 503 }), Response.json({}, { status: 503 }),
    Response.json({ detail: 'Workspace is being restored' }, { status: 503 })];
  t.mock.method(globalThis, 'fetch', async () => responses.shift());
  for (let i = 0; i < 2; i++) {
    await assert.rejects(loadProjectDirs(), error => error instanceof WorkspaceUnavailable && !error.saving);
  }
  await assert.rejects(loadProjectDirs(), /Workspace is being restored/);
});

for (const [method, action] of [['PUT', bindAuthorizedDirectory], ['DELETE', unlinkAuthorizedDirectory]]) {
  test(`workspace reports an unconfirmed ${method} on 503 without retrying`, async t => {
    const calls = [];
    t.mock.method(globalThis, 'fetch', async (_url, init) => {
      calls.push(init.method ?? 'GET');
      return calls.length === 1 ? Response.json({ project_dirs: [{ path: '/vol1/old' }] }) : new Response(null, { status: 503 });
    });
    await assert.rejects(action(method === 'PUT' ? '/vol1/new' : '/vol1/old'), error => {
      assert.ok(error instanceof WorkspaceUnavailable && error.saving);
      assert.match(error.message, /HTTP 503/);
      return true;
    });
    assert.deepEqual(calls, ['GET', method]);
  });
}

test("structured upstream errors remain readable", async () => {
  const originalFetch = globalThis.fetch;
  globalThis.fetch = async (_input, init = {}) => {
    if ((init.method || "GET") === "GET") {
      return jsonBody(JSON.stringify({ project_dirs: [{ path: "/vol1/work" }] }), { status: 200 });
    }
    return jsonBody(JSON.stringify({ detail: [{ msg: "empty list is not allowed" }] }), { status: 422 });
  };
  try {
    await assert.rejects(unlinkAuthorizedDirectory("/vol1/work"), error => {
      assert.match(error.message, /empty list is not allowed/);
      assert.doesNotMatch(error.message, /\[object Object\]/);
      return true;
    });
  } finally {
    globalThis.fetch = originalFetch;
  }
});

test('access_denied is distinct from cancellation in the callback page and the console', async t => {
  const html = await readFile(new URL('../src/auth-callback.html', import.meta.url), 'utf8');
  const source = html.match(/<script>([\s\S]*?)<\/script>/)[1];
  const search = '?status=error&error=access_denied&method=pickUserFile&state=abc';
  t.mock.method(globalThis, 'fetch', async () => Response.json({ ok: true }));
  for (const language of ['zh-CN', 'en']) {
    const dom = { title: {}, message: {}, close: { addEventListener() {} } };
    const win = { navigator: { language }, location: { search, origin: 'https://nas.example' },
      setTimeout() { assert.fail('a refusal must not schedule the success redirect'); } };
    win.parent = win;
    new Function('window', 'document', 'location', source)(win, { getElementById: id => dom[id], cookie: '' }, win.location);
    await new Promise(resolve => setImmediate(resolve));
    assert.match(dom.message.textContent, language === 'en' ? /permission.*access_denied/i : /权限.*access_denied/);
  }
  assert.throws(() => parseAuthCallback(search, 'abc'), /权限.*access_denied/);
  assert.throws(() => parseAuthCallback('?status=cancel&state=abc', 'abc'), /已取消/);
});

test('fnOS app authorization failure remains distinct across SDK errors and callback pages', async t => {
  const html = await readFile(new URL('../src/auth-callback.html', import.meta.url), 'utf8');
  const source = html.match(/<script>([\s\S]*?)<\/script>/)[1];
  const search = '?status=error&error=1003103&method=pickUserFile&state=abc';
  t.mock.method(globalThis, 'fetch', async () => Response.json({ ok: true }));
  for (const language of ['zh-CN', 'en']) {
    const dom = { title: {}, message: {}, close: { addEventListener() {} } };
    const win = { navigator: { language }, location: { search, origin: 'https://nas.example' },
      setTimeout() { assert.fail('an app authorization failure must not redirect'); } };
    win.parent = win;
    new Function('window', 'document', 'location', source)(win, { getElementById: id => dom[id], cookie: '' }, win.location);
    await new Promise(resolve => setImmediate(resolve));
    assert.match(dom.message.textContent, language === 'en' ? /1003103.*App Center.*disable.*enable/ : /1003103.*应用中心停用.*再启用/);
  }
  assert.throws(() => parseAuthCallback(search, 'abc'), AppAuthorizationError);
  for (const error of [{ code: '1003103' }, { msg: '应用鉴权异常(1003103)' }, new Error('Error 1003103')]) {
    const sdk = { ready: async () => {}, pickUserFile: async () => { throw error; } };
    await assert.rejects(requestDirectory(sdk, '', {}, new AbortController().signal), AppAuthorizationError);
  }
});

test("pathless reauthorization callback renders success and closes automatically", async () => {
  const html = await readFile(new URL("../src/auth-callback.html", import.meta.url), "utf8");
  const source = html.match(/<script>([\s\S]*?)<\/script>/)?.[1];
  assert.ok(source);
  const elements = Object.fromEntries(["title", "message", "path", "close"].map(id => [id, {
    textContent: "", hidden: true, addEventListener() {},
  }]));
  const window = {
    location: { search: "?status=success&method=authorizeUserFile&state=abc", origin: "https://nas.example" },
    localStorage: { setItem() {} },
    opener: null,
    closed: false,
    close() { this.closed = true; },
    timers: [],
    setTimeout(callback, milliseconds) { this.timers.push({ callback, milliseconds }); },
  };
  window.parent = window;
  globalThis.fetch = async () => jsonBody("{}", { status: 200 });
  new Function("window", "document", "location", source)(
    window,
    { getElementById: id => elements[id], cookie: "" },
    window.location,
  );
  await Promise.resolve();
  assert.equal(elements.title.textContent, "目录授权成功");
  assert.deepEqual(window.timers.map(timer => timer.milliseconds), [300, 1500]);
  window.timers[0].callback();
  assert.equal(window.closed, true);
});

test("callback returns to the console when the WebView blocks window.close", async () => {
  const html = await readFile(new URL("../src/auth-callback.html", import.meta.url), "utf8");
  const source = html.match(/<script>([\s\S]*?)<\/script>/)?.[1];
  assert.ok(source);
  const elements = Object.fromEntries(["title", "message", "path", "close"].map(id => [id, {
    textContent: "", hidden: true, addEventListener() {},
  }]));
  const window = {
    location: { search: "?status=success&method=pickUserFile&state=abc&path=%5B%22%2Fvol1%2Fwork%22%5D", origin: "https://nas.example", replace() {} },
    localStorage: { setItem() {} },
    opener: null,
    closed: false,
    close() {},
    setTimeout(callback, milliseconds) { this.timer = { callback, milliseconds }; },
  };
  window.parent = window;
  window.top = { location: { replace(url) { this.url = url; } } };
  const requests = [];
  globalThis.fetch = async (url, init) => {
    requests.push({ url, init });
    return jsonBody("{}", { status: 200 });
  };
  new Function("window", "document", "location", source)(
    window,
    { getElementById: id => elements[id], cookie: "__Host-qwenpaw_csrf=test-token" },
    window.location,
  );
  assert.equal(requests[0].url, "/app/qwenpaw/api/authorized-dirs/result");
  assert.equal(requests[0].init.method, "POST");
  assert.equal(requests[0].init.headers["X-CSRF-Token"], "test-token");
  assert.match(requests[0].init.body, /"state":"abc"/);
  await Promise.resolve();
  window.timer.callback();
  assert.equal(window.top.location.url, "/app/qwenpaw/#authorization");
});

test("authorization result polling consumes the same-origin hand-off with CSRF", async () => {
  const originalFetch = globalThis.fetch;
  const originalDocument = globalThis.document;
  const requests = [];
  globalThis.document = { cookie: "__Host-qwenpaw_csrf=test-token" };
  globalThis.fetch = async (url, init) => {
    requests.push({ url: String(url), init });
    return jsonBody(JSON.stringify({ ok: true, state: "abc", search: "?status=success&state=abc" }), { status: 200 });
  };
  try {
    assert.equal(await readAuthorizationResult("abc"), "?status=success&state=abc");
  } finally {
    globalThis.fetch = originalFetch;
    if (originalDocument === undefined) delete globalThis.document;
    else globalThis.document = originalDocument;
  }
  assert.equal(requests.length, 1);
  assert.equal(requests[0].url, "/app/qwenpaw/api/authorized-dirs/result/consume");
  assert.equal(requests[0].init.method, "POST");
  assert.equal(requests[0].init.headers["X-CSRF-Token"], "test-token");
  assert.equal(requests[0].init.body, JSON.stringify({ state: "abc" }));
});


test("binding uses upstream validation without a separate permission gate", async () => {
  const originalFetch = globalThis.fetch;
  const calls = [];
  globalThis.fetch = async (input, init = {}) => {
    const url = String(input);
    const method = init.method || "GET";
    calls.push({ url, method, body: init.body });
    if (url === "/app/qwenpaw/web/api/workspace/project-directory/dirs" && method === "GET") {
      return jsonBody(JSON.stringify({ project_dirs: [] }), { status: 200 });
    }
    if (url === "/app/qwenpaw/web/api/workspace/project-directory/dirs" && method === "PUT") {
      return jsonBody(JSON.stringify({ project_dirs: [{ path: "/vol1/work" }] }), { status: 200 });
    }
    throw new Error(`unexpected request: ${method} ${url}`);
  };
  try {
    await bindAuthorizedDirectory("/vol1/work");
  } finally {
    globalThis.fetch = originalFetch;
  }
  assert.deepEqual(calls.map(call => `${call.method} ${call.url}`), [
    "GET /app/qwenpaw/web/api/workspace/project-directory/dirs",
    "PUT /app/qwenpaw/web/api/workspace/project-directory/dirs",
  ]);
  assert.deepEqual(JSON.parse(calls[1].body), { project_dirs: [{ path: "/vol1/work" }] });
});


test("binding strips read-only metadata returned by the upstream GET", async () => {
  const originalFetch = globalThis.fetch;
  let savedBody = "";
  globalThis.fetch = async (_input, init = {}) => {
    if ((init.method || "GET") === "GET") {
      return jsonBody(JSON.stringify({ project_dirs: [{
        path: "/vol1/existing",
        label: "已有目录",
        exists: true,
        nested_with: null,
        is_workspace: false,
      }] }), { status: 200 });
    }
    savedBody = String(init.body || "");
    return jsonBody(JSON.stringify({ project_dirs: [] }), { status: 200 });
  };
  try {
    await bindAuthorizedDirectory("/vol2/new");
  } finally {
    globalThis.fetch = originalFetch;
  }
  assert.deepEqual(JSON.parse(savedBody), { project_dirs: [
    { path: "/vol1/existing", label: "已有目录" },
    { path: "/vol2/new" },
  ] });
});

test("embedded callback does not reload the console before directory binding finishes", async () => {
  const html = await readFile(new URL("../src/auth-callback.html", import.meta.url), "utf8");
  const source = html.match(/<script>([\s\S]*?)<\/script>/)?.[1];
  assert.ok(source);
  const elements = Object.fromEntries(["title", "message", "path", "close"].map(id => [id, {
    textContent: "", hidden: true, addEventListener() {},
  }]));
  const messages = [];
  const window = {
    location: { search: "?status=success&method=pickUserFile&state=abc&path=%5B%22%2Fvol1%2Fwork%22%5D", origin: "https://nas.example" },
    localStorage: { setItem() {} },
    opener: null,
    parent: { postMessage(payload) { messages.push(payload); } },
    top: { location: { replace() { throw new Error("must not reload the embedding console"); } } },
    closed: false,
    close() {},
    timers: [],
    setTimeout(callback, milliseconds) { this.timers.push({ callback, milliseconds }); },
  };
  globalThis.fetch = async () => jsonBody("{}", { status: 200 });
  new Function("window", "document", "location", source)(
    window,
    { getElementById: id => elements[id], cookie: "" },
    window.location,
  );
  assert.equal(messages.length, 0);
  await Promise.resolve();
  assert.equal(messages.length, 1);
  window.timers.find(timer => timer.milliseconds === 1500).callback();
});

test("authorization accepts a structured result when the host omits the raw query", async () => {
  const originalWindow = globalThis.window;
  const originalDocument = globalThis.document;
  const originalStorage = globalThis.localStorage;
  const originalFetch = globalThis.fetch;
  const events = new EventTarget();
  let state = "";
  const popup = {
    closed: false,
    location: { replace(url) { state = new URL(url).searchParams.get("state") || ""; } },
    close() { this.closed = true; },
  };
  Object.assign(events, {
    parent: events,
    location: { origin: "https://nas.example" },
    open: () => popup,
    setInterval,
    clearInterval,
    setTimeout,
    clearTimeout,
  });
  const calls = [];
  globalThis.window = events;
  globalThis.document = new EventTarget();
  globalThis.document.hidden = false;
  globalThis.localStorage = { getItem() { return null; }, removeItem() {} };
  globalThis.fetch = async (url, init = {}) => {
    const method = init.method || "GET";
    calls.push({ url: String(url), method, body: init.body });
    if (String(url).includes("/workspace/project-directory/dirs")) {
      const entries = method === "PUT" ? [{ path: "/vol1/work", label: "" }] : [];
      return jsonBody(JSON.stringify({ project_dirs: entries }), { status: 200 });
    }
    return jsonBody("{}", { status: 404 });
  };
  try {
    const pending = authorizeDirectory();
    events.dispatchEvent(new MessageEvent("message", {
      origin: "https://nas.example",
      data: {
        type: "qwenpaw:authorized-directory",
        state,
        result: { status: "success", error: "", method: "pickUserFile", state, path: ["/vol1/work"] },
      },
    }));
    const result = await pending;
    assert.deepEqual(result.paths, ["/vol1/work"]);
    await bindAuthorizedDirectory(result.paths[0]);
    const save = calls.find(call => call.method === "PUT");
    assert.ok(save, "structured authorization result must reach the upstream save request");
    assert.deepEqual(JSON.parse(save.body), { project_dirs: [{ path: "/vol1/work" }] });
  } finally {
    globalThis.window = originalWindow;
    globalThis.document = originalDocument;
    globalThis.localStorage = originalStorage;
    globalThis.fetch = originalFetch;
  }
});

test("authorization does not miss a fast callback during surface navigation", async () => {
  const originalWindow = globalThis.window;
  const originalDocument = globalThis.document;
  const originalStorage = globalThis.localStorage;
  const originalFetch = globalThis.fetch;
  const events = new EventTarget();
  const timers = [];
  let pending;
  const popup = {
    closed: false,
    location: {
      replace(url) {
        const state = new URL(url).searchParams.get("state") || "";
        const search = `?status=success&method=pickUserFile&state=${state}&path=%5B%22%2Fvol1%2Fwork%22%5D`;
        events.dispatchEvent(new MessageEvent("message", {
          origin: "https://nas.example",
          data: { type: "qwenpaw:authorized-directory", state, result: { state }, search },
        }));
      },
    },
    close() { this.closed = true; },
  };
  Object.assign(events, {
    parent: events,
    location: { origin: "https://nas.example" },
    open: () => popup,
    setInterval,
    clearInterval,
    setTimeout(callback) { timers.push(callback); return timers.length; },
    clearTimeout() {},
  });
  globalThis.window = events;
  globalThis.document = new EventTarget();
  globalThis.document.hidden = false;
  globalThis.localStorage = { getItem() { return null; }, removeItem() {} };
  globalThis.fetch = () => new Promise(() => {});
  try {
    pending = authorizeDirectory();
    const outcome = await Promise.race([
      pending.then(() => "settled", () => "settled"),
      new Promise(resolve => setTimeout(() => resolve("timeout"), 50)),
    ]);
    assert.equal(outcome, "settled", "the listener must be installed before navigation can complete");
  } finally {
    for (const callback of timers) callback();
    await pending?.catch(() => {});
    globalThis.window = originalWindow;
    globalThis.document = originalDocument;
    globalThis.localStorage = originalStorage;
    globalThis.fetch = originalFetch;
  }
});

test("callback reports result publication failure and stays open", async () => {
  const html = await readFile(new URL("../src/auth-callback.html", import.meta.url), "utf8");
  const source = html.match(/<script>([\s\S]*?)<\/script>/)?.[1];
  assert.ok(source);
  const originalFetch = globalThis.fetch;
  const elements = Object.fromEntries(["title", "message", "path", "close"].map(id => [id, {
    textContent: "", hidden: true, listeners: {}, addEventListener(name, callback) { this.listeners[name] = callback; },
  }]));
  const window = {
    location: { search: "?status=success&method=pickUserFile&state=abc&path=%5B%22%2Fvol1%2Fwork%22%5D", origin: "https://nas.example" },
    localStorage: { setItem() {} },
    opener: null,
    closed: false,
    close() { this.closed = true; },
    timers: [],
    setTimeout(callback, milliseconds) { this.timers.push({ callback, milliseconds }); },
  };
  window.parent = window;
  const notifications = [];
  window.opener = { postMessage() { notifications.push('opener'); } };
  window.localStorage.setItem = () => notifications.push('storage');
  let finish;
  globalThis.fetch = () => new Promise(resolve => { finish = resolve; });
  try {
    new Function("window", "document", "location", source)(
      window,
      { getElementById: id => elements[id], cookie: "" },
      window.location,
    );
    for (const timer of window.timers) timer.callback();
    assert.equal(window.closed, false, 'keep the page open while publication is pending');
    finish(jsonBody('{}', { status: 503 }));
    await Promise.resolve();
    await Promise.resolve();
    assert.match(elements.title.textContent, /回传失败/);
    assert.match(elements.message.textContent, /503/);
    assert.deepEqual(notifications, []);
    for (const timer of window.timers) timer.callback();
    assert.equal(window.closed, false, "failed publication must not hide the diagnostic by closing the callback");
  } finally {
    globalThis.fetch = originalFetch;
  }
});

test("embedded callback close asks the parent to cancel the matching authorization", async () => {
  const html = await readFile(new URL("../src/auth-callback.html", import.meta.url), "utf8");
  const source = html.match(/<script>([\s\S]*?)<\/script>/)?.[1];
  assert.ok(source);
  const originalFetch = globalThis.fetch;
  const elements = Object.fromEntries(["title", "message", "path", "close"].map(id => [id, {
    textContent: "", hidden: true, listeners: {}, addEventListener(name, callback) { this.listeners[name] = callback; },
  }]));
  const messages = [];
  const window = {
    location: { search: "?status=success&method=pickUserFile&state=embedded-state&path=%5B%22%2Fvol1%2Fwork%22%5D", origin: "https://nas.example" },
    localStorage: { setItem() {} },
    opener: null,
    closed: false,
    close() { this.closed = true; },
    setTimeout() {},
    parent: { postMessage(message, origin) { messages.push({ message, origin }); } },
  };
  globalThis.fetch = async () => jsonBody("{}", { status: 503 });
  try {
    new Function("window", "document", "location", source)(
      window,
      { getElementById: id => elements[id], cookie: "" },
      window.location,
    );
    await Promise.resolve();
    await Promise.resolve();
    elements.close.listeners.click();
    assert.equal(window.closed, false);
    assert.deepEqual(messages, [{
      message: { type: "qwenpaw:authorized-directory-cancel", state: "embedded-state" },
      origin: "https://nas.example",
    }]);
  } finally {
    globalThis.fetch = originalFetch;
  }
});

test("callback uses host-first CSRF parsing and rejects duplicate cookie names", async () => {
  const html = await readFile(new URL("../src/auth-callback.html", import.meta.url), "utf8");
  const source = html.match(/<script>([\s\S]*?)<\/script>/)?.[1];
  assert.ok(source);
  const originalFetch = globalThis.fetch;
  for (const [cookie, expected] of [
    ["qwenpaw_csrf=legacy; __Host-qwenpaw_csrf=host-token", "host-token"],
    ["__Host-qwenpaw_csrf=first; __Host-qwenpaw_csrf=second; qwenpaw_csrf=legacy", ""],
  ]) {
    const elements = Object.fromEntries(["title", "message", "path", "close"].map(id => [id, {
      textContent: "", hidden: true, addEventListener() {},
    }]));
    const win = {
      location: { search: "?status=success&method=authorizeUserFile&state=en-1", origin: "https://nas.example" },
      navigator: { language: "en-US", languages: ["en-US"] },
      localStorage: { getItem() { return null; }, setItem() {} },
      matchMedia: () => ({ matches: false, addEventListener() {} }),
      addEventListener() {},
      opener: null,
      closed: false,
      close() {},
      setTimeout() {},
    };
    win.parent = win;
    let csrf;
    globalThis.fetch = async (_url, init) => {
      csrf = init.headers["X-CSRF-Token"];
      return jsonBody("{}", { status: 200 });
    };
    try {
      new Function("window", "document", "location", source)(win, {
        title: "", cookie,
        documentElement: { lang: "", setAttribute() {} },
        querySelector() { return null; },
        getElementById: id => elements[id],
      }, win.location);
      await Promise.resolve();
      assert.equal(csrf, expected);
    } finally {
      globalThis.fetch = originalFetch;
    }
  }
});

test("callback renders English copy and tracks system theme changes dynamically", async () => {
  const html = await readFile(new URL("../src/auth-callback.html", import.meta.url), "utf8");
  const source = html.match(/<script>([\s\S]*?)<\/script>/)?.[1];
  assert.ok(source);
  const originalFetch = globalThis.fetch;
  const elements = Object.fromEntries(["title", "message", "path", "close"].map(id => [id, {
    textContent: "", hidden: true, addEventListener() {},
  }]));
  const rootAttrs = {};
  const metaAttrs = {};
  let onMediaChange = null;
  const media = {
    matches: false,
    addEventListener(type, cb) { if (type === "change") onMediaChange = cb; },
  };
  const win = {
    location: { search: "?status=success&method=authorizeUserFile&state=en-1", origin: "https://nas.example" },
    navigator: { language: "en-US", languages: ["en-US"] },
    localStorage: { getItem() { return null; }, setItem() {} },
    matchMedia: () => media,
    addEventListener() {},
    opener: null,
    closed: false,
    close() { this.closed = true; },
    setTimeout() {},
  };
  win.parent = win;
  const doc = {
    title: "",
    cookie: "",
    documentElement: { lang: "", setAttribute(k, v) { rootAttrs[k] = v; } },
    querySelector(sel) {
      return sel === 'meta[name="theme-color"]' ? { setAttribute(k, v) { metaAttrs[k] = v; } } : null;
    },
    getElementById: id => elements[id],
  };
  globalThis.fetch = async () => jsonBody("{}", { status: 200 });
  try {
    new Function("window", "document", "location", source)(win, doc, win.location);
    assert.equal(doc.documentElement.lang, "en");
    assert.equal(doc.title, "fnOS Folder Authorization");
    await Promise.resolve();
    assert.equal(elements.title.textContent, "Folder Authorized");
    assert.equal(elements.close.textContent, "Close");
    assert.equal(rootAttrs["data-theme"], "light");
    assert.equal(rootAttrs["data-ui-style"], "miuix");
    assert.equal(metaAttrs.content, "#f4f3f0");

    media.matches = true;
    assert.equal(typeof onMediaChange, "function");
    onMediaChange();
    assert.equal(rootAttrs["data-theme"], "dark");
    assert.equal(metaAttrs.content, "#131315");
  } finally {
    globalThis.fetch = originalFetch;
  }
});

for (const [description, body] of [
  ["truncated JSON", '{"project_dirs":'],
  ["missing list", '{}'],
  ["null list", '{"project_dirs":null}'],
  ["object instead of list", '{"project_dirs":{}}'],
  ["null response", 'null'],
  ["invalid entry among valid directories", '{"project_dirs":[{"path":"/vol1/existing"},null]}'],
  ["invalid label", '{"project_dirs":[{"path":"/vol1/existing","label":true}]}'],
]) {
  for (const [operation, change] of [["bind", bindAuthorizedDirectory], ["unlink", unlinkAuthorizedDirectory]]) {
    test(`${operation} refuses to write after reading ${description}`, async t => {
      const calls = [];
      t.mock.method(globalThis, "fetch", async (_input, init = {}) => {
        calls.push(init.method ?? "GET");
        return jsonBody(body, { status: 200, headers: { "content-type": "application/json" } });
      });
      await assert.rejects(change("/vol1/work"));
      assert.deepEqual(calls, ["GET"], "an unreadable list cannot become a replacement PUT or DELETE");
    });
  }
}

test("authorization directory reads time out while the JSON body is stalled", async t => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  let signal, outcome = "pending";
  t.mock.method(globalThis, "fetch", async (_input, init) => {
    signal = init.signal;
    return { ok: true, status: 200, headers: new Headers({ "content-type": "application/json" }), json: () => new Promise(() => {}) };
  });
  void loadProjectDirs().then(() => { outcome = "resolved"; }, error => { outcome = error.message; });
  await new Promise(resolve => setImmediate(resolve));
  t.mock.timers.tick(10000);
  await new Promise(resolve => setImmediate(resolve));
  assert.match(outcome, /timed out after 10000ms/);
  assert.equal(signal.aborted, true);
});

test("closing the authorization window awaits a result read already in flight", async t => {
  t.mock.timers.enable({ apis: ["setInterval", "setTimeout"] });
  const oldWindow = globalThis.window, oldDocument = globalThis.document, oldStorage = globalThis.localStorage;
  const events = new EventTarget();
  let state = "", resolveRead, outcome = "pending";
  const popup = {
    closed: false,
    location: { replace(url) { state = new URL(url).searchParams.get("state"); } },
    close() { this.closed = true; },
  };
  Object.assign(events, { parent: events, location: { origin: "https://nas.example" }, open: () => popup, setInterval, setTimeout });
  globalThis.window = events;
  globalThis.document = new EventTarget();
  globalThis.document.hidden = false;
  globalThis.localStorage = { getItem() { return null; }, removeItem() {} };
  t.mock.method(globalThis, "fetch", () => new Promise(resolve => { resolveRead = resolve; }));
  t.after(() => {
    t.mock.timers.tick(5 * 60 * 1000);
    globalThis.window = oldWindow;
    globalThis.document = oldDocument;
    globalThis.localStorage = oldStorage;
  });
  const pending = authorizeDirectory().then(result => { outcome = "accepted"; return result; }, error => { outcome = error.message; });
  popup.closed = true;
  t.mock.timers.tick(500);
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(outcome, "pending", "closing must join the existing read rather than treating it as an empty result");
  resolveRead(Response.json({ ok: true, search: `?status=success&method=pickUserFile&state=${state}&path=%5B%22%2Fvol1%2Fwork%22%5D` }));
  const result = await pending;
  assert.equal(outcome, "accepted");
  assert.deepEqual(result.paths, ["/vol1/work"]);
});

test("directory health requires explicit acknowledgement and boolean access results", async t => {
  const health = { success: true, path: "/vol1/work", readable: true, writable: false };
  let data = health;
  t.mock.method(globalThis, "fetch", async () => Response.json(data));
  assert.deepEqual(await checkDirectory(health.path), health);
  for (const patch of [{ success: "true" }, { success: undefined }, { readable: "false" }, { writable: undefined }, { path: undefined }]) {
    data = { ...health, ...patch };
    await assert.rejects(checkDirectory(health.path));
  }
  data = null;
  await assert.rejects(checkDirectory(health.path));
});

test("failed authorization navigation closes the surface and stops result polling", async t => {
  t.mock.timers.enable({ apis: ["setInterval", "setTimeout"] });
  const oldWindow = globalThis.window, oldDocument = globalThis.document, oldStorage = globalThis.localStorage;
  const events = new EventTarget();
  Object.assign(events, { location: { origin: "https://nas.example" }, setInterval, setTimeout });
  globalThis.window = events;
  globalThis.document = new EventTarget();
  globalThis.document.hidden = false;
  globalThis.localStorage = { getItem() { return null; }, removeItem() {} };
  let requests = 0;
  t.mock.method(globalThis, "fetch", async () => { requests++; return Response.json({}, { status: 404 }); });
  t.after(() => {
    t.mock.timers.tick(5 * 60 * 1000);
    globalThis.window = oldWindow;
    globalThis.document = oldDocument;
    globalThis.localStorage = oldStorage;
  });
  const surface = { closed: false, close() { this.closed = true; }, navigate() { throw new Error("navigation blocked"); } };
  await assert.rejects(authorizeDirectory("", surface), /navigation blocked/);
  assert.equal(surface.closed, true);
  t.mock.timers.tick(1800);
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(requests, 0);
});
