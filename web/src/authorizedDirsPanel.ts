import { computed, reactive, watch } from "vue";
import { TrimApp } from "@trimjs/web-app";
import { currentLocale, t } from "./i18n";
import type { StatusView } from "./statusPanel";
import {
  requestDirectory,
  bindAuthorizedDirectory,
  checkDirectory,
  clearStoredAuthorizationResult,
  loadProjectDirs,
  loadAvailableDirectories,
  readStoredAuthorizationResult,
  unlinkAuthorizedDirectory,
  AppAuthorizationError,
  WorkspaceUnavailable,
  type ProjectDirEntry,
  type AuthResult,
  type AuthSurface,
} from "./authorizedDirs";

interface AuthorizedDirsPanelOptions {
  service: StatusView;
  visible(): boolean;
  showToast(message: string): void;
  confirm(options: { title: string; message: string; type: "warn" | "primary" | "danger"; confirmText: string }): Promise<boolean>;
  sdk?: TrimApp;
}

const emptyText = () => "";

export function createAuthorizedDirsPanel({ service, visible, showToast, confirm, sdk = new TrimApp() }: AuthorizedDirsPanelOptions) {
  const canOpenDirectory = () => window.parent !== window || !sdk.isWeb;
  const blocked = computed(() => {
    if (service.reachable === null) return "status.waitingSync";
    if (!service.reachable) return "authz.unreachable";
    if (service.recovery) return "authz.recovery";
    if (service.busyInstall) return "authz.installBusy";
    if (service.data?.installed === false) return "authz.installFirst";
    if (!service.data?.installed) return "authz.unreachable";
    if (service.starting) return "status.starting";
    return service.data.running ? null : "authz.startFirst";
  });
  const raw = reactive({
    busy: false, confirmingRemove: "", canOpen: canOpenDirectory(), entries: null as ProjectDirEntry[] | null,
    available: [] as string[], startup: [] as string[], confirmStartup: false, grantIssues: [] as string[], grantsUnavailable: false,
    messageText: emptyText as () => string, error: false, hostAuthFailed: false,
    surfaceOpen: false, surfaceUrl: "about:blank", surfaceTrigger: null as HTMLElement | null,
  });
  const authorizationSurface: AuthSurface = {
    get closed() { return !raw.surfaceOpen; },
    navigate(url) { raw.surfaceUrl = url; raw.surfaceOpen = true; },
    close() { raw.surfaceOpen = false; raw.surfaceUrl = "about:blank"; },
  };
  let picker: AbortController | undefined;
  async function selectDirectory(path = ""): Promise<string> {
    raw.surfaceTrigger = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    setStage(() => t("authz.opening"));
    picker = new AbortController();
    try {
      const result = await requestDirectory(sdk, path, authorizationSurface, picker.signal);
      raw.hostAuthFailed = false;
      return result;
    } catch (error) {
      if (error instanceof AppAuthorizationError) raw.hostAuthFailed = true;
      throw error;
    } finally {
      picker = undefined;
    }
  }
  const state = {
    get busy() { return raw.busy; },
    get confirmingRemove() { return raw.confirmingRemove; },
    get canOpen() { return raw.canOpen; },
    get entries() { return raw.entries; },
    get available() { return raw.entries ? raw.available.filter(path => !raw.entries?.some(entry => entry.path === path)) : []; },
    get startup() { return raw.entries ? raw.startup.filter(path => !raw.entries?.some(entry => entry.path === path)) : []; },
    get confirmStartup() { return raw.confirmStartup && !raw.hostAuthFailed; },
    get grantIssue() {
      if (!raw.entries || !raw.grantIssues.length) return "";
      const code = grantAuthCode(raw.grantIssues);
      if (code) {
        return /1003103|HTTP 401/.test(raw.messageText()) ? "" : t("authz.err.appAuth", { code });
      }
      return t("authz.grantIssue", { code: raw.grantIssues.join(", ") });
    },
    get grantsUnavailable() { return raw.entries !== null && raw.grantsUnavailable; },
    get blockedReason() { return blocked.value ? t(blocked.value) : ""; },
    get canAdd() { return !blocked.value && !raw.busy && raw.entries !== null; },
    get message() { return raw.messageText(); },
    get error() { return raw.error; },
    surface: {
      get open() { return raw.surfaceOpen; },
      get url() { return raw.surfaceUrl; },
      get trigger() { return raw.surfaceTrigger; },
      close: authorizationSurface.close,
    },
  };

  function setStage(message: () => string, error = false): void {
    raw.messageText = message;
    raw.error = error;
  }

  // A picker or a read can outlive the kernel it was opened for.
  let generation = 0;
  let destroyed = false;
  const stopWatching = watch(() => blocked.value ? null : `${service.data?.pid}/${service.data?.startAt}`, kernel => {
    ++generation;
    picker?.abort();
    raw.entries = null;
    setStage(emptyText);
    authorizationSurface.close();
    if (kernel && !raw.busy) void onReady();
  });

  async function run(action: (check: () => void) => Promise<void>, failure?: "authz.bindFailed" | "authz.reauthFailed"): Promise<void> {
    if (raw.busy || blocked.value || destroyed) return;
    const current = generation;
    const check = () => {
      if (current !== generation || blocked.value || destroyed) throw new Error("Workspace changed");
    };
    raw.busy = true;
    try {
      await action(check);
    } catch (error) {
      if (current !== generation || blocked.value || destroyed) return;
      if (error instanceof WorkspaceUnavailable) {
        raw.entries = null;
        setStage(() => t(error.saving ? "authz.saveUnconfirmed" : "authz.unavailable"), true);
      } else {
        const detail = error instanceof Error ? error.message : String(error);
        if (failure) setStage(() => t(failure, { error: detail }), true);
        else showToast(detail);
      }
    } finally {
      raw.busy = false;
      raw.confirmingRemove = "";
      if (!destroyed && current !== generation && !blocked.value && visible()) void refresh();
    }
  }

  function grantAuthCode(issues: string[]): string {
    if (issues.includes("fnOS 1003103")) return "1003103";
    return issues.includes("HTTP 401") ? "HTTP 401" : "";
  }

  // The NAS grant list is independent of the kernel list. A slow lookup cannot hold up normal binding.
  let grantRead = 0;
  async function refreshGrants(selected?: string, confirmedStartup = false): Promise<void> {
    const seq = ++grantRead;
    const current = generation;
    const clear = () => {
      raw.available = [];
      raw.startup = [];
      raw.confirmStartup = false;
      raw.grantIssues = [];
    };
    if (!selected) clear();
    raw.grantsUnavailable = false;
    const active = () => !destroyed && current === generation && seq === grantRead;
    let grants: Awaited<ReturnType<typeof loadAvailableDirectories>>;
    try {
      grants = await loadAvailableDirectories();
    } catch {
      if (active()) {
        clear();
        raw.grantsUnavailable = !selected;
      }
      if (selected) throw new Error(t("authz.grantsUnavailable"));
      return;
    }
    if (active()) {
      raw.available = grants.paths;
      raw.startup = grants.startup;
      raw.confirmStartup = grants.confirmStartup;
      raw.grantIssues = grants.issues;
    }
    // A normal bind must never silently switch to the startup list during a failed read.
    if (selected && (!active() || !(grants.paths.includes(selected) ||
      (confirmedStartup && grants.confirmStartup && grants.startup.includes(selected))))) {
      const code = grantAuthCode(grants.issues);
      if (code) throw new AppAuthorizationError(code);
      throw new Error(t(grants.issues.length ? "authz.grantsUnavailable" : "authz.grantChanged"));
    }
  }

  async function readEntries(check: () => void): Promise<boolean> {
    try {
      const entries = await loadProjectDirs();
      check();
      raw.entries = entries;
      void refreshGrants();
      setStage(emptyText);
      return true;
    } catch (error) {
      check();
      if (error instanceof WorkspaceUnavailable) throw error;
      raw.entries = null;
      const detail = error instanceof Error ? error.message : String(error);
      setStage(() => t("authz.readFailed", { error: detail }), true);
      return false;
    }
  }

  function refresh(): Promise<void> {
    return run(async check => { await readEntries(check); });
  }

  function bind(restored?: AuthResult, availablePath?: string): Promise<void> {
    return run(async check => {
      const path = availablePath ?? (restored ? restored.paths[0] : await selectDirectory());
      check();
      if (!path) throw new Error(t("authz.noSelectableDir"));
      if (availablePath) {
        const startup = state.startup.includes(availablePath);
        if (startup) {
          if (!state.confirmStartup || !(await confirm({
            title: t("authz.confirmStartup"), message: t("authz.startupMessage", { path }),
            confirmText: t("authz.bindAvailable"), type: "warn",
          }))) return;
          check();
        }
        setStage(() => t("authz.rechecking"));
        await refreshGrants(availablePath, startup);
        check();
      }
      await bindAuthorizedDirectory(path, stage => {
        check();
        // Consume before sending the PUT. Reloading after a lost reply must not replay it.
        if (stage === "save" && restored && !clearStoredAuthorizationResult(restored.state)) {
          throw new Error(t("authz.err.stateMismatch"));
        }
        setStage(() => (stage === "read" ? t("authz.readingExisting") : t("authz.savingWorkspace")));
      });
      check();
      if (await readEntries(check)) {
        if (availablePath && !raw.entries?.some(entry => entry.path === path)) {
          throw new Error(t("authz.grantNotSaved"));
        }
        setStage(() => t(restored ? "authz.restored" : "authz.bindSuccess"));
        if (!restored) showToast(t("authz.bindSuccess"));
      }
    }, "authz.bindFailed");
  }

  function add(): void {
    if (state.canAdd) void bind();
  }

  async function mobileAppMessageDiagnostics(): Promise<string> {
    try {
      const result: unknown = await sdk.callAppMethod("getAppMessage");
      if (result == null) return `getAppMessage=${String(result)}`;
      if (typeof result !== "object") return t("authz.diag.type", { type: typeof result });
      const record = result as Record<string, unknown>;
      const keys = Object.keys(record).sort().join(",");
      const appApi = typeof record.appApi === "string" ? record.appApi : t("authz.diag.missing");
      return t("authz.diag.fields", { keys: keys || t("authz.diag.none"), appApi });
    } catch (error) {
      return t("authz.diag.readFailed", { error: error instanceof Error ? error.message : String(error) });
    }
  }

  async function openDirectory(path: string): Promise<void> {
    if (raw.busy || !canOpenDirectory()) return;
    try {
      await sdk.ready();
      const result: unknown = await sdk.openFileManager(path);
      const record = result && typeof result === "object" ? result as Record<string, unknown> : null;
      const failed = result === false
        || record?.success === false
        || record?.ok === false
        || (typeof record?.code === "number" && record.code !== 0);
      const detail = result === undefined ? "" : typeof result === "string" ? result : JSON.stringify(result);
      if (failed) throw new Error((typeof record?.message === "string" && record.message) || detail || t("authz.noReturn"));
      setStage(() => t("authz.openReturned", { detail: result === undefined ? t("authz.noReturn") : (detail || t("authz.emptyResult")) }));
    } catch (error) {
      const message = error instanceof Error ? error.message : String(error);
      const diagText = sdk.isWeb ? "" : await mobileAppMessageDiagnostics();
      const formatFailed = () => {
        const sep = currentLocale.value === "en" ? "; " : "；";
        const diagnostics = diagText ? `${sep}${diagText}` : "";
        return t("authz.openFailed", { error: message, diagnostics });
      };
      setStage(formatFailed, true);
      showToast(formatFailed());
    }
  }

  function reauthorize(path: string): Promise<void> {
    return run(async check => {
      await selectDirectory(path);
      check();
      const health = await checkDirectory(path);
      check();
      if (await readEntries(check)) {
        showToast(health.readable && health.writable ? t("authz.reauthOk") : t("authz.reauthLimited"));
      }
    }, "authz.reauthFailed");
  }

  function remove(path: string): Promise<void> {
    return run(async check => {
      raw.confirmingRemove = path;
      if (!(await confirm({
        title: t("authz.removeTitle"),
        message: t("authz.removeMsg", { path }),
        type: "warn",
        confirmText: t("authz.removeConfirm"),
      }))) return;
      check();
      raw.confirmingRemove = "";
      await unlinkAuthorizedDirectory(path, check);
      check();
      if (await readEntries(check)) showToast(t("authz.removedToast"));
    });
  }

  // Only resume a callback present at page load and still valid when the kernel is ready.
  let pendingState = readStoredAuthorizationResult()?.state;
  function onReady(): void {
    if (pendingState) {
      const result = readStoredAuthorizationResult();
      const matches = result?.state === pendingState;
      pendingState = undefined;
      if (matches) {
        if (result.method === 'pickUserFile' && result.paths[0]) {
          void bind(result);
          return;
        }
        clearStoredAuthorizationResult(result.state);
      }
    }
    if (visible()) void refresh();
  }

  const onPlatformReady = () => { raw.canOpen = canOpenDirectory(); };
  window.addEventListener("flutterInAppWebViewPlatformReady", onPlatformReady);
  return {
    state, refresh, add, openDirectory, reauthorize, remove,
    bindAvailable(path: string) {
      if (state.canAdd && (state.available.includes(path) || (state.confirmStartup && state.startup.includes(path)))) {
        void bind(undefined, path);
      }
    },
    destroy: () => {
      destroyed = true;
      picker?.abort();
      stopWatching();
      window.removeEventListener("flutterInAppWebViewPlatformReady", onPlatformReady);
      authorizationSurface.close();
      raw.surfaceTrigger = null;
    },
  };
}
export type AuthorizedDirsState = ReturnType<typeof createAuthorizedDirsPanel>["state"];
