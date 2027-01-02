interface ApiMessageResponse {
  success?: boolean;
  code?: string;
  message?: string;
}

interface SettingsReceipt extends ApiMessageResponse {
  seq?: number;
  instance?: string;
  running?: boolean;
}

export interface VersionItem {
  version: string;
  is_beta: boolean;
  published_at?: string;
  action?: string;
}

export interface StatusResponse extends ApiMessageResponse {
  installed?: boolean;
  running?: boolean;
  pid?: number | string | null;
  startAt?: number | null;
  cpu?: number | null;
  memKB?: number | null;
  autostartPaused?: boolean;
  startup?: "starting" | "ready" | "unconfirmed" | null;
  install?: InstallStatusResponse;
  version?: string;
  authStatus?: string;
  authEnabled?: boolean;
  port?: number | string;
}

interface VersionListResponse extends ApiMessageResponse {
  versions?: VersionItem[];
  latest_stable?: string;
  recommended_version?: string | null;
  adapted_version?: string | null;
  adapted_versions?: string[];
  latest_beta?: string;
}

export interface EnvironmentReport {
  venv: boolean;
  tools: Array<{
    name: string;
    source?: 'venv' | 'fnos' | 'system';
    status: 'ready' | 'missing' | 'failed' | 'timeout';
    version?: string | null;
  }>;
}

export type Frontend = 'official' | 'dsh-web';
export interface AddonChange { revision: string; selection: Frontend }
export interface ConsoleAddon extends ApiMessageResponse, AddonChange {
  version: string;
  current: Frontend | 'stopped' | 'unknown';
  next: Frontend;
  pending_restart: boolean;
  unavailable: 'register' | 'incompatible' | 'damaged' | null;
  reason: 'legacy' | 'invalid' | 'register' | 'incompatible' | 'damaged' | null;
  official_missing: boolean;
}

interface MirrorResponse extends ApiMessageResponse {
  mirror?: string;
}

export interface TaskRequest { seq: number; instance: string; request_id: string }

interface InstallStatusResponse extends ApiMessageResponse {
  request_id?: string | null;
  expected?: string | null;
  actual?: string | null;
  reason?: string | null;
  action?: string;
  upgrading?: boolean;
  running?: boolean;
  seq?: number;
  instance?: string;
  phase?: string;
  starting_secs?: number | null;
  error?: string;
  recovery_error?: string | null;
  recovery_required?: boolean;
}

export type LogEntry = string | { message?: string };

interface LogsResponse extends ApiMessageResponse {
  logs?: LogEntry[];
}

interface ApiResult<T> {
  status: number;
  ok: boolean;
  data: T;
}

type ApiClientErrorKind = "network" | "non-json" | "json";

export class ApiClientError extends Error {
  readonly kind: ApiClientErrorKind;
  readonly status: number | null;

  constructor(kind: ApiClientErrorKind, message: string, status: number | null = null) {
    super(message);
    this.name = "ApiClientError";
    this.kind = kind;
    this.status = status;
  }
}

type FetchLike = (input: RequestInfo | URL, init?: RequestInit) => Promise<Response>;

async function withTimeout<T>(
  operation: (signal: AbortSignal | undefined) => Promise<T>,
  timeoutMs: number,
): Promise<T> {
  const controller = typeof globalThis.AbortController === "function" ? new AbortController() : undefined;
  let timeout: ReturnType<typeof setTimeout> | undefined;
  const timedOut = new Promise<never>((_resolve, reject) => {
    timeout = setTimeout(() => {
      controller?.abort();
      reject(new ApiClientError("network", `API request timed out after ${timeoutMs}ms`));
    }, timeoutMs);
  });
  try {
    return await Promise.race([operation(controller?.signal), timedOut]);
  } finally {
    clearTimeout(timeout);
  }
}

export function fetchJson<T = unknown>(
  input: RequestInfo | URL,
  init: RequestInit = {},
  timeoutMs = 5_000,
  fetcher: FetchLike = globalThis.fetch.bind(globalThis),
): Promise<ApiResult<T>> {
  // Keep body decoding inside the deadline as well as waiting for headers.
  return withTimeout(async signal => {
    let response: Response;
    try {
      response = await fetcher(input, signal ? { ...init, signal } : init);
    } catch (error) {
      const detail = error instanceof Error ? error.message : String(error);
      throw new ApiClientError("network", `API network request failed: ${detail}`);
    }

    if (!isJsonContentType(response.headers.get("content-type") || "")) {
      throw new ApiClientError("non-json", `API returned a non-JSON response (HTTP ${response.status})`, response.status);
    }

    let data: T;
    try {
      data = await response.json() as T;
    } catch (error) {
      const detail = error instanceof Error ? `: ${error.message}` : "";
      throw new ApiClientError("json", `API returned invalid or truncated JSON (HTTP ${response.status})${detail}`, response.status);
    }
    return { status: response.status, ok: response.ok, data };
  }, timeoutMs);
}

interface ApiClientOptions {
  pathname: string;
  cookie?: () => string;
  fetch?: FetchLike;
  now?: () => number;
  readTimeoutMs?: number;
  writeTimeoutMs?: number;
}

export type ServiceAction = "start" | "stop" | "restart";
export type PortTarget = "kernel" | "web-proxy";
export interface PortCheckResponse {
  ok?: boolean;
  success?: boolean;
  valid?: boolean;
  code?: string;
  message?: string;
  port?: number;
}

export function deriveApiBase(pathname: string): string {
  if (pathname !== "/app/qwenpaw" && !pathname.startsWith("/app/qwenpaw/")) {
    throw new Error("Gateway API requires the /app/qwenpaw console path");
  }
  return "/app/qwenpaw/api";
}

function cookieValue(cookie: string, name: string): string | undefined {
  let value: string | undefined;
  for (const part of cookie.split(";")) {
    const separator = part.indexOf("=");
    if (separator < 0 || part.slice(0, separator).trim() !== name) continue;
    if (value !== undefined) return "";
    value = part.slice(separator + 1).trim();
  }
  return value;
}

export function readCsrfToken(cookie: string): string {
  return cookieValue(cookie, "__Host-qwenpaw_csrf")
    ?? cookieValue(cookie, "qwenpaw_csrf")
    ?? "";
}

function isJsonContentType(contentType: string): boolean {
  const mediaType = contentType.split(";", 1)[0]?.trim().toLowerCase() || "";
  return mediaType === "application/json" || (mediaType.startsWith("application/") && mediaType.endsWith("+json"));
}

export type LogSource = "kernel" | "supervisor";

export interface ApiClient {
  readonly base: string;
  status(): Promise<ApiResult<StatusResponse>>;
  changePort(port: number): Promise<ApiResult<SettingsReceipt>>;
  settingsStatus(seq: number, instance: string): Promise<ApiResult<SettingsReceipt>>;
  checkPort(port: number, target: PortTarget): Promise<ApiResult<PortCheckResponse>>;
  webProxyPort(): Promise<ApiResult<{ port: number; public: boolean; entryLogin?: boolean }>>;
  changeWebProxyPort(port: number, publicAccess: boolean): Promise<ApiResult<ApiMessageResponse & { port: number }>>;
  resetAuth(password: string): Promise<ApiResult<ApiMessageResponse>>;
  uninstallKernel(): Promise<ApiResult<ApiMessageResponse>>;
  controlService(action: ServiceAction): Promise<ApiResult<ApiMessageResponse>>;
  consoleAddon(): Promise<ApiResult<ConsoleAddon>>;
  changeConsoleAddon(input: AddonChange): Promise<ApiResult<ConsoleAddon>>;
  getMirror(): Promise<ApiResult<MirrorResponse>>;
  setMirror(mirror: string): Promise<ApiResult<ApiMessageResponse>>;
  versionList(): Promise<ApiResult<VersionListResponse>>;
  environment(): Promise<ApiResult<EnvironmentReport>>;
  upgradeStatus(): Promise<ApiResult<InstallStatusResponse>>;
  upgrade(version: string, mirror: string | undefined, backup?: boolean, task?: TaskRequest): Promise<ApiResult<InstallStatusResponse>>;
  upgradeLogs(seq: number, instance: string): Promise<ApiResult<LogsResponse>>;
  logs(lines: number, source?: LogSource): Promise<ApiResult<LogsResponse>>;
  clearLogs(source?: LogSource): Promise<ApiResult<ApiMessageResponse>>;
}

export function createApiClient(options: ApiClientOptions): ApiClient {
  const base = deriveApiBase(options.pathname);
  const cookie = options.cookie || (() => typeof document === "undefined" ? "" : document.cookie);
  const fetcher = options.fetch || globalThis.fetch.bind(globalThis);
  const now = options.now || Date.now;
  const readTimeoutMs = options.readTimeoutMs ?? 5_000;
  const writeTimeoutMs = options.writeTimeoutMs ?? 10_000;

  function get<T>(route: string, routeParams = ""): Promise<ApiResult<T>> {
    const query = routeParams ? `${routeParams}&_t=${now()}` : `_t=${now()}`;
    return fetchJson<T>(`${base}/${route}?${query}`, undefined, readTimeoutMs, fetcher);
  }

  function post<T>(route: string, body?: unknown, keepalive = false): Promise<ApiResult<T>> {
    const headers = new Headers();
    if (route === "port") headers.set("Prefer", "respond-async");
    const token = readCsrfToken(cookie());
    if (token) headers.set("X-CSRF-Token", token);
    const init: RequestInit = { method: "POST", headers, keepalive };
    if (body !== undefined) {
      headers.set("Content-Type", "application/json");
      init.body = JSON.stringify(body);
    }
    // A restart can wait through the managed process group's stop grace period.
    const timeout = route === "restart" || route === "stop" ? options.writeTimeoutMs ?? 30_000 : writeTimeoutMs;
    return fetchJson<T>(`${base}/${route}`, init, timeout, fetcher);
  }

  function upgrade(version: string, mirror: string | undefined, backup?: boolean, task?: TaskRequest): Promise<ApiResult<InstallStatusResponse>> {
    return post<InstallStatusResponse>("kernel/install", { version, mirror, task, ...(backup ? { backup: true } : {}) }, true);
  }

  return {
    base,
    status: () => get<StatusResponse>("status"),
    changePort: (port) => post<SettingsReceipt>("port", { port }),
    settingsStatus: (seq, instance) => get<SettingsReceipt>("settings/status",
      `seq=${encodeURIComponent(String(seq))}&instance=${encodeURIComponent(instance)}`),
    checkPort: (port, target) => get<PortCheckResponse>("port/check", `port=${port}&target=${target}`),
    webProxyPort: () => get<{ port: number; public: boolean; entryLogin?: boolean }>("web-proxy/port"),
    changeWebProxyPort: (port, publicAccess) => post<ApiMessageResponse & { port: number }>("web-proxy/port", { port, public: publicAccess }),
    resetAuth: (password) => post<ApiMessageResponse>("kernel/admin-password", { password }),
    uninstallKernel: () => post<ApiMessageResponse>("kernel/uninstall"),
    controlService: (action) => post<ApiMessageResponse>(action),
    consoleAddon: () => get<ConsoleAddon>("console-addon"),
    changeConsoleAddon: input => post<ConsoleAddon>("console-addon", input),
    getMirror: () => get<MirrorResponse>("mirror"),
    setMirror: (mirror) => post<ApiMessageResponse>("mirror", { mirror }),
    versionList: () => get<VersionListResponse>("kernel/versions"),
    environment: () => get<EnvironmentReport>("kernel/environment"),
    upgradeStatus: () => get<InstallStatusResponse>("kernel/install-status"),
    upgrade,
    upgradeLogs: (seq, instance) => get<LogsResponse>(
      "kernel/install-log",
      `tail=40&seq=${encodeURIComponent(String(seq))}&instance=${encodeURIComponent(instance)}`,
    ),
    logs: (lines, source = "kernel") => get<LogsResponse>(
      "logs",
      source === "supervisor" ? `tail=${lines}&source=supervisor` : `tail=${lines}`,
    ),
    clearLogs: (source = "kernel") => post<ApiMessageResponse>(
      source === "supervisor" ? "logs/clear?source=supervisor" : "logs/clear",
    ),
  };
}
