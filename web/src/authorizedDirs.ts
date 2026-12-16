import type { TrimApp } from "@trimjs/web-app";
import { ApiClientError, fetchJson, readCsrfToken } from "./api.ts";
import { t } from "./i18n.ts";

export interface ProjectDirEntry {
  path: string;
  label?: string;
}

export interface AuthResult {
  status: string;
  error: string;
  method: string;
  state: string;
  paths: string[];
}

export function buildAuthorizationUrl(origin: string, state: string, redirectUri: string, path = ""): string {
  const url = new URL(path ? "/app-auth/authorize-user-file" : "/app-auth/pick-user-file", origin);
  url.searchParams.set("appName", "qwenpaw");
  if (path) url.searchParams.set("path", path);
  else url.searchParams.set("directory", "true");
  url.searchParams.set("redirectUri", new URL(redirectUri, origin).toString());
  url.searchParams.set("state", state);
  return url.toString();
}

export class AppAuthorizationError extends Error {
  constructor(code = "1003103") { super(t("authz.err.appAuth", { code })); }
}

function appAuthFailed(error: unknown): boolean {
  const record = error && typeof error === "object" ? error as Record<string, unknown> : null;
  return [error, record?.code, record?.msg, record?.message, record?.error].some(value =>
    value === 1003103 || (typeof value === "string" && /(?:^|\D)1003103(?:\D|$)/.test(value)));
}

function authorizationFailure(error: string): Error {
  if (appAuthFailed(error)) return new AppAuthorizationError();
  return new Error(error === "access_denied" ? t("authz.err.denied", { code: error }) : error || t("authz.err.cancelled"));
}

export function parseAuthCallback(search: string, expectedState: string): AuthResult {
  const params = new URLSearchParams(search);
  const state = params.get("state") || "";
  if (!expectedState || state !== expectedState) throw new Error(t("authz.err.stateMismatch"));
  const status = params.get("status") || "";
  const error = params.get("error") || "";
  const method = params.get("method") || "";
  if (status !== "success" || error) throw authorizationFailure(error);
  const raw = params.get("path");
  if (!raw && (method === "authorizeUserFile" || method === "authorizeSharedFile")) {
    return { status, error, method, state, paths: [] };
  }
  if (!raw) throw new Error(t("authz.err.missingDir"));
  let decoded: unknown;
  try { decoded = JSON.parse(raw); } catch { throw new Error(t("authz.err.invalidFormat")); }
  if (!Array.isArray(decoded)) throw new Error(t("authz.err.invalidFormat"));
  const paths = decoded.filter((path): path is string => typeof path === "string").map(normalizeProjectDir);
  if (!paths.length) throw new Error(t("authz.err.missingValidDir"));
  return { status, error, method, state, paths };
}

type StructuredAuthResult = Partial<Omit<AuthResult, "paths">> & { path?: unknown };

function parseStructuredAuthResult(result: StructuredAuthResult | undefined, expectedState: string, fallbackState = ""): AuthResult {
  const state = result?.state || fallbackState;
  if (!expectedState || state !== expectedState) throw new Error(t("authz.err.stateMismatch"));
  const status = result?.status || "";
  const error = result?.error || "";
  const method = result?.method || "";
  if (status !== "success" || error) throw authorizationFailure(error);
  const paths = Array.isArray(result?.path)
    ? result.path.filter((path): path is string => typeof path === "string").map(normalizeProjectDir)
    : [];
  if (!paths.length && method !== "authorizeUserFile" && method !== "authorizeSharedFile") {
    throw new Error(t("authz.err.missingValidDir"));
  }
  return { status, error, method, state, paths };
}

function normalizeProjectDir(path: string): string {
  const trimmed = path.trim();
  if (!trimmed.startsWith("/") || trimmed.includes("\\") || trimmed.includes("\0")) {
    throw new Error(t("authz.err.absoluteRequired"));
  }
  const normalized = trimmed.replace(/\/+$/, "") || "/";
  if (normalized.split("/").some((part) => part === "..")) throw new Error(t("authz.err.invalidSegment"));
  return normalized;
}

export function mergeProjectDirs(entries: ProjectDirEntry[], path: string, label = ""): ProjectDirEntry[] {
  const normalized = normalizeProjectDir(path);
  let found = false;
  const merged = entries.map((entry) => {
    if (normalizeProjectDir(entry.path) !== normalized) return entry;
    found = true;
    return { path: normalized, label: label || entry.label };
  });
  if (!found) merged.push({ path: normalized, label });
  return merged;
}

export function removeProjectDir(entries: ProjectDirEntry[], path: string): ProjectDirEntry[] {
  const normalized = normalizeProjectDir(path);
  return entries.filter((entry) => normalizeProjectDir(entry.path) !== normalized);
}

export interface DirectoryHealth {
  path: string;
  readable: boolean;
  writable: boolean;
}

const RESULT_KEY = "qwenpaw.auth-result.v1";
const CALLBACK_PATH = "/app/qwenpaw/auth-callback.html";

function upstreamToken(): string {
  try { return localStorage.getItem("qwenpaw_auth_token") || ""; } catch { return ""; }
}

function managementToken(): string {
  try {
    return readCsrfToken(document.cookie);
  } catch { return ""; }
}

export class WorkspaceUnavailable extends Error {
  readonly saving: boolean;
  constructor(saving: boolean) {
    super(t(saving ? "authz.saveUnconfirmed" : "authz.unavailable"));
    this.saving = saving;
  }
}

async function upstreamRequest(path: string, init: RequestInit = {}) {
  const headers = new Headers(init.headers);
  const saving = init.method === "PUT" || init.method === "DELETE";
  const token = upstreamToken();
  if (token) headers.set("Authorization", `Bearer ${token}`);
  if (init.body && !headers.has("Content-Type")) headers.set("Content-Type", "application/json");
  try {
    const response = await fetchJson<{ project_dirs?: unknown; detail?: unknown; message?: unknown } | null>(
      `/app/qwenpaw/web/api${path}`, { ...init, headers }, 10_000,
    );
    if (response.status === 503 && !response.data?.detail && !response.data?.message) {
      throw new WorkspaceUnavailable(saving);
    }
    return response;
  } catch (error) {
    // An unavailable Gateway can return a bare 503 for a workspace API request.
    if (error instanceof ApiClientError && error.status === 503) {
      throw new WorkspaceUnavailable(saving);
    }
    throw error;
  }
}

function upstreamError(data: { detail?: unknown; message?: unknown } | null, fallback: string): Error {
  const detail = data?.detail ?? data?.message;
  if (typeof detail === "string") return new Error(detail);
  return new Error(detail == null ? fallback : JSON.stringify(detail));
}

export async function loadProjectDirs(): Promise<ProjectDirEntry[]> {
  const { ok, status, data } = await upstreamRequest("/workspace/project-directory/dirs");
  if (!ok) throw upstreamError(data, t("authz.err.loadFailed", { status }));
  if (!Array.isArray(data?.project_dirs)) throw new Error(t("authz.err.invalidList"));
  return data.project_dirs.map((entry: unknown) => {
    if (!entry || typeof entry !== "object" || !("path" in entry) || typeof entry.path !== "string") {
      throw new Error(t("authz.err.invalidList"));
    }
    const label = "label" in entry ? entry.label : undefined;
    if (label != null && typeof label !== "string") throw new Error(t("authz.err.invalidList"));
    return { path: normalizeProjectDir(entry.path), ...(typeof label === "string" ? { label } : {}) };
  });
}

async function saveProjectDirs(entries: ProjectDirEntry[]): Promise<void> {
  const { ok, status, data } = await upstreamRequest("/workspace/project-directory/dirs", {
    method: entries.length ? "PUT" : "DELETE",
    body: entries.length ? JSON.stringify({
      project_dirs: entries.map(entry => ({
        path: normalizeProjectDir(entry.path),
        ...(entry.label?.trim() ? { label: entry.label.trim() } : {}),
      })),
    }) : undefined,
  });
  if (!ok) throw upstreamError(data, t("authz.err.saveFailed", { status }));
}

function grantPaths(raw: unknown): string[] {
  if (!Array.isArray(raw)) throw new Error(t("authz.grantsUnavailable"));
  // Upstream trims its values. Never turn a different folder ending in whitespace into a match.
  const paths = raw.filter((path): path is string => typeof path === "string" && path.trim() === path)
    .map(normalizeProjectDir).filter(path => path !== "/" && path.trim() === path);
  return [...new Set(paths)];
}

export async function loadAvailableDirectories() {
  const { ok, data } = await fetchJson<{
    success?: boolean; paths?: unknown; startup?: unknown; confirm_startup?: boolean; issues?: unknown;
  } | null>("/app/qwenpaw/api/authorized-dirs/available", { cache: "no-store" }, 6_000);
  if (!ok || data?.success !== true) throw new Error(t("authz.grantsUnavailable"));
  const paths = grantPaths(data.paths);
  const startup = grantPaths(data.startup ?? []).filter(path => !paths.includes(path));
  const issues = Array.isArray(data.issues) ? data.issues.filter((issue): issue is string =>
    typeof issue === 'string' && /^(?:HTTP \d{3}|fnOS -?\d{1,10}|transport|response)$/.test(issue)) : [];
  return { paths, startup, confirmStartup: data.confirm_startup === true, issues: [...new Set(issues)] };
}

export async function checkDirectory(path: string): Promise<DirectoryHealth> {
  const { ok, status, data } = await fetchJson<DirectoryHealth & { success?: boolean; message?: string; error?: string } | null>("/app/qwenpaw/api/authorized-dirs/check", {
    method: "POST",
    headers: { "Content-Type": "application/json", "X-CSRF-Token": managementToken() },
    body: JSON.stringify({ path }),
  });
  if (!ok || data?.success !== true || typeof data.path !== "string"
    || typeof data.readable !== "boolean" || typeof data.writable !== "boolean") {
    throw new Error(data?.message || data?.error || t("authz.err.checkFailed", { status }));
  }
  return data;
}

export async function bindAuthorizedDirectory(path: string, onStage?: (stage: "read" | "save") => void): Promise<void> {
  onStage?.("read");
  const entries = await loadProjectDirs();
  onStage?.("save");
  await saveProjectDirs(mergeProjectDirs(entries, path));
}

export async function unlinkAuthorizedDirectory(path: string, beforeSave?: () => void): Promise<void> {
  const entries = await loadProjectDirs();
  beforeSave?.();
  await saveProjectDirs(removeProjectDir(entries, path));
}

function randomState(): string {
  try { return crypto.randomUUID(); } catch { return `${Date.now()}-${Math.random().toString(16).slice(2)}`; }
}

export interface AuthSurface {
  closed: boolean;
  navigate(url: string): void;
  close(): void;
}

function openAuthorizationPopup(): AuthSurface {
  const popup = window.open("about:blank", "_blank", "width=720,height=760");
  if (!popup) throw new Error(t("authz.err.popupBlocked"));
  return {
    get closed() { return popup.closed; },
    navigate: (next) => popup.location.replace(next),
    close: () => popup.close(),
  };
}

function waitForHost<T>(request: Promise<T>, signal: AbortSignal, ms: number): Promise<T> {
  let timer: ReturnType<typeof setTimeout>;
  let abort: () => void;
  const stop = new Promise<never>((_, reject) => {
    abort = () => reject(new Error(t("authz.err.cancelled")));
    timer = setTimeout(() => reject(new Error(t("authz.err.timeout"))), ms);
    signal.addEventListener("abort", abort, { once: true });
    if (signal.aborted) abort();
  });
  return Promise.race([request, stop]).finally(() => {
    clearTimeout(timer);
    signal.removeEventListener("abort", abort);
  });
}

function hostDirectory(response: unknown, path: string): string {
  if (appAuthFailed(response)) throw new AppAuthorizationError();
  if (!response || typeof response !== "object") throw new Error(t("authz.err.noResult"));
  const { code, msg, data, error } = response as Record<string, unknown>;
  if (code === 1003201) throw new Error(t("authz.err.adminOnly", { code }));
  if (code === 1000002 || msg === "access_denied" || error === "access_denied") {
    throw new Error(t("authz.err.denied", { code: typeof code === "number" && code !== 0 ? code : "access_denied" }));
  }
  if (typeof code !== "number" || error) throw new Error(t("authz.err.invalidFormat"));
  if (code !== 0) {
    const detail = typeof msg === "string" && msg.trim() ? msg : t("authz.err.notGranted");
    throw new Error(`${detail} (${code})`);
  }
  // SDK 0.5.0 types reauthorization as boolean. fnOS also documents a path array.
  if (path && data === true) return path;
  if (data === false) throw new Error(t("authz.err.notGranted"));
  if (!Array.isArray(data) || data.length !== 1 || typeof data[0] !== "string") {
    throw new Error(t("authz.err.noResult"));
  }
  const selected = normalizeProjectDir(data[0]);
  if (path && selected !== normalizeProjectDir(path)) throw new Error(t("authz.err.pathMismatch"));
  return selected;
}

export async function requestDirectory(sdk: TrimApp, path: string, surface: AuthSurface, signal: AbortSignal): Promise<string> {
  if (!sdk.isStandaloneWeb) {
    // The Web SDK probes its parent for 1.5 s. A plain iframe may never finish ready().
    const ready = await waitForHost(sdk.ready(), signal, sdk.isWeb ? 2000 : 5000).then(() => true, error => {
      if (appAuthFailed(error)) throw new AppAuthorizationError();
      return false;
    });
    if (signal.aborted) throw new Error(t("authz.err.cancelled"));
    if (ready) {
      let response: unknown;
      try {
        const request = path ? sdk.authorizeUserFile(path) : sdk.pickUserFile({ directory: true });
        response = await waitForHost<unknown>(request, signal, 5 * 60 * 1000);
      } catch (error) {
        if (appAuthFailed(error)) throw new AppAuthorizationError();
        const detail = error instanceof Error ? error.message : String(error);
        if (detail.includes("requires appApi")) throw new Error(t("authz.err.hostUnavailable"));
        throw authorizationFailure(detail);
      }
      return hostDirectory(response, path);
    }
    if (!sdk.isWeb) throw new Error(t("authz.err.hostUnavailable"));
  }
  // Only use the web route before a host picker has been invoked. Never retry a refusal.
  const result = await authorizeDirectory(path, sdk.isStandaloneWeb ? undefined : surface);
  if (path && result.paths.length && (result.paths.length !== 1 || result.paths[0] !== normalizeProjectDir(path))) {
    throw new Error(t("authz.err.pathMismatch"));
  }
  return path || result.paths[0];
}

export async function authorizeDirectory(path = "", providedSurface?: AuthSurface): Promise<AuthResult> {
  const state = randomState();
  const url = buildAuthorizationUrl(window.location.origin, state, CALLBACK_PATH, path);
  const surface = providedSurface ?? openAuthorizationPopup();
  return new Promise((resolve, reject) => {
    let settled = false;
    let resultPolling: Promise<void> | null = null;
    let closing = false;
    const finish = (error?: Error, result?: AuthResult) => {
      if (settled) return;
      settled = true;
      window.removeEventListener("message", onMessage);
      window.removeEventListener("storage", onStorage);
      window.removeEventListener("focus", lookupStored);
      document.removeEventListener("visibilitychange", onVisibility);
      clearInterval(pollTimer);
      clearInterval(resultPollTimer);
      clearTimeout(timeout);
      clearStoredAuthorizationResult(state);
      surface.close();
      if (error) reject(error);
      else if (result) resolve(result);
    };
    const accept = (payload: { state?: string; result?: StructuredAuthResult; search?: string }) => {
      if (!payload || (payload.state && payload.state !== state) || (payload.result?.state && payload.result.state !== state) || (payload.state === undefined && payload.result?.state === undefined && !payload.search?.includes(`state=${state}`))) return;
      try {
        const result = payload.search
          ? parseAuthCallback(payload.search, state)
          : parseStructuredAuthResult(payload.result, state, payload.state);
        finish(undefined, result);
      } catch (error) { finish(error as Error); }
    };
    const onMessage = (event: MessageEvent) => {
      if (event.origin !== window.location.origin) return;
      const payload = event.data || {};
      if (payload.type === "qwenpaw:authorized-directory-cancel") {
        if (payload.state === state) finish(new Error(t("authz.err.cancelled")));
        return;
      }
      if (typeof payload.type === "string" && payload.type !== "qwenpaw:authorized-directory") return;
      accept(payload);
    };
    const onStorage = (event: StorageEvent) => {
      if (event.key !== RESULT_KEY || !event.newValue) return;
      try { accept(JSON.parse(event.newValue)); } catch {}
    };
    const lookupStored = () => {
      try {
        const raw = localStorage.getItem(RESULT_KEY);
        if (raw) accept(JSON.parse(raw));
      } catch {}
    };
    const onVisibility = () => {
      if (!document.hidden) lookupStored();
    };
    const pollResult = (): Promise<void> => {
      if (settled) return Promise.resolve();
      if (resultPolling) return resultPolling;
      resultPolling = readAuthorizationResult(state)
        .then(search => { if (search) accept({ state, search }); })
        .catch(() => {})
        .finally(() => { resultPolling = null; });
      return resultPolling;
    };
    const pollTimer = window.setInterval(() => {
      if (!surface.closed || closing) return;
      closing = true;
      void pollResult().finally(() => {
        if (!settled) finish(new Error(t("authz.err.cancelled")));
      });
    }, 500);
    const resultPollTimer = window.setInterval(() => void pollResult(), 900);
    const timeout = window.setTimeout(() => finish(new Error(t("authz.err.timeout"))), 5 * 60 * 1000);
    window.addEventListener("message", onMessage);
    window.addEventListener("storage", onStorage);
    window.addEventListener("focus", lookupStored);
    document.addEventListener("visibilitychange", onVisibility);
    lookupStored();
    if (!settled) {
      try { surface.navigate(url); }
      catch (error) { finish(error instanceof Error ? error : new Error(String(error))); }
    }
    void pollResult();
  });
}

export function readStoredAuthorizationResult(now = Date.now()): AuthResult | null {
  try {
    const raw = localStorage.getItem(RESULT_KEY);
    if (!raw) return null;
    const stored = JSON.parse(raw) as { ts?: number; state?: string; result?: StructuredAuthResult; search?: string };
    if (typeof stored.state !== "string" || !stored.state) return null;
    if (typeof stored.ts !== "number" || !Number.isFinite(stored.ts) || Math.abs(now - stored.ts) > 5 * 60 * 1000) {
      localStorage.removeItem(RESULT_KEY);
      return null;
    }
    return stored.search
      ? parseAuthCallback(stored.search, stored.state)
      : parseStructuredAuthResult(stored.result, stored.state, stored.state);
  } catch {
    return null;
  }
}

export function clearStoredAuthorizationResult(state: string): boolean {
  try {
    const stored = localStorage.getItem(RESULT_KEY);
    if (!stored || JSON.parse(stored)?.state !== state) return false;
    localStorage.removeItem(RESULT_KEY);
    return true;
  } catch { return false; }
}

export async function readAuthorizationResult(state: string): Promise<string> {
  const { ok, data } = await fetchJson<{ ok?: boolean; search?: string } | null>(
    "/app/qwenpaw/api/authorized-dirs/result/consume", {
      method: "POST",
      headers: { "Content-Type": "application/json", "X-CSRF-Token": managementToken() },
      body: JSON.stringify({ state }),
      cache: "no-store",
    },
  );
  return ok && data?.ok === true && typeof data.search === "string" ? data.search : "";
}
