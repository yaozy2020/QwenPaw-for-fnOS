import "./styles/console.css";
import "./styles/theme.css";
import "./styles/local.css";
import { createApp, reactive, watch } from "vue";
import { useToast } from "fnos-console-ui/toast";
import App from "./App.vue";
import { panelKey } from "./panelContext";
declare const __PANEL_TEST__: boolean;
import { createApiClient } from "./api";
import { createAuthorizedDirsPanel } from "./authorizedDirsPanel";
import { createInstallCoordinator } from "./installCoordinator";
import { createInstallProgressPanel } from "./installProgressPanel";
import { createLogPanel } from "./logPanel";
import { createPollingLifecycle } from "./pollingLifecycle";
import { createConsoleRouter, createNavigation, type ConsoleView } from "./navigation";
import { createPrompt } from "./modal";
import { createServiceActions } from "./serviceActions";
import { createSettingsPanel } from "./settingsPanel";
import { createStatusPanel } from "./statusPanel";
import { createVersionPanel } from "./versionPanel";
import { createHostTitle } from "./hostTitle";
import { TrimApp } from "@trimjs/web-app";

const api = createApiClient({ pathname: window.location.pathname, cookie: () => document.cookie });
const prompt = createPrompt();
const showModal = prompt.show;
const trimApp = new TrimApp();

const { toasts, push, dismiss } = useToast();
const toast = reactive({
  id: 0,
  message: "",
  get visible(): boolean { return toasts.some(item => item.id === this.id); },
});
function showToast(message: string) {
  if (toast.id) dismiss(toast.id);
  toast.message = message;
  toast.id = push({ message, timeout: 2500 });
}

function errorMessage(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

const router = createConsoleRouter();
const navigation = createNavigation(router, enterView);
const statusPanel = createStatusPanel({
  api, errorMessage, visible: () => navigation.section === 'overview' || navigation.section === null,
});
const versionPanel = createVersionPanel({ api, showToast, currentVersion: () => statusPanel.view.versionValue });
const logPanel = createLogPanel({ api, showToast, confirm: showModal, errorMessage, visible: () => navigation.section === 'logs' });
const fetchStatus = statusPanel.refresh;
const fetchLogs = logPanel.refresh;
const settingsPanel = createSettingsPanel({
  api, service: statusPanel.view, showModal, showToast, errorMessage,
  fetchStatus, fetchLogs, fetchVersionList: versionPanel.fetchVersionList,
});
const serviceActions = createServiceActions({
  api, service: statusPanel.view, showModal, showToast, errorMessage, fetchStatus, fetchLogs,
});
const installProgress = createInstallProgressPanel({ api, showToast, errorMessage, fetchStatus });
const installCoordinator = createInstallCoordinator({
  api, progress: installProgress, versionPanel, currentMirror: settingsPanel.currentMirror,
  service: statusPanel.view, showModal, showToast, errorMessage,
});
const checkOrUpgrade = installCoordinator.checkOrUpgrade;

let deploymentLoaded = false;
function loadDeployment(): void {
  if (deploymentLoaded) return;
  deploymentLoaded = true;
  void settingsPanel.loadMirror();
  void versionPanel.fetchVersionList();
}
async function checkOnlineVersions(): Promise<void> {
  if (versionPanel.view.loading) return;
  deploymentLoaded = true;
  if (!settingsPanel.mirror.ready) void settingsPanel.loadMirror();
  await versionPanel.checkOnlineVersions();
}
const stopInstallerWatch = watch(
  () => navigation.section === 'overview' && statusPanel.view.needsInstaller,
  needed => { if (needed) loadDeployment(); },
);

function toggleAutoRefresh(enabled: boolean): void {
  logPanel.setAutoRefresh(enabled);
  syncStatusEvents();
}

const webEntry = reactive({ open: false, url: "about:blank" });
let webEntryHistoryPushed = false;
let webTrigger: HTMLElement | null = null;
function closeWebEntryOverlay(): void {
  if (!webEntry.open) return;
  webEntry.open = false;
  webEntry.url = "about:blank";
  document.documentElement.classList.remove("web-entry-open");
  webEntryHistoryPushed = false;
  if (settingsPanel.state.entryLogin !== true) {
    void fetchStatus();
    if (visited.configuration) void settingsPanel.fetchWebProxyPort();
  }
  const trigger = webTrigger;
  webTrigger = null;
  // History traversal restores browser focus after popstate, not inside it.
  requestAnimationFrame(() => trigger?.focus({ preventScroll: true }));
}
function dismissWeb(): void {
  if (webEntryHistoryPushed && history.state?.qwenpawWebEntry) history.back();
  else closeWebEntryOverlay();
}
function openWebPage(url: string, trigger: HTMLElement | null): void {
  if (!/FNAppType\//.test(navigator.userAgent || "")) {
    window.open(url, "_blank", "noopener");
    return;
  }
  webTrigger = trigger;
  if (!webEntry.open) {
    try {
      history.pushState({ ...history.state, qwenpawWebEntry: true }, "", location.href);
      webEntryHistoryPushed = true;
    } catch { webEntryHistoryPushed = false; }
  }
  webEntry.url = url;
  webEntry.open = true;
  document.documentElement.classList.add("web-entry-open");
}
function openConsole(event: MouseEvent): void {
  const link = event.currentTarget;
  if (!(link instanceof HTMLAnchorElement) || link.getAttribute("href") !== "/app/qwenpaw/web/") return;
  event.preventDefault();
  openWebPage("/app/qwenpaw/web/", link);
}
function handleOverlayKeydown(event: KeyboardEvent): void {
  if (event.key === "Escape" && webEntry.open) dismissWeb();
}
window.addEventListener("popstate", closeWebEntryOverlay);
document.addEventListener("keydown", handleOverlayKeydown);
let statusEvents: EventSource | null = null;
let eventQuery = '';

function syncStatusEvents(): void {
  if (document.hidden) {
    statusEvents?.close();
    statusEvents = null;
    return;
  }
  const logs = logPanel.watching();
  const query = logs ? '?watch=logs' : navigation.section === 'overview' ? '?watch=metrics' : '';
  if (typeof EventSource !== 'function' || (statusEvents && eventQuery === query)) return;
  statusEvents?.close();
  statusEvents = null;
  eventQuery = query;
  let stream: EventSource;
  try { stream = new EventSource(`${api.base}/events${query}`); }
  catch { return; }
  statusEvents = stream;
  if (query === '?watch=metrics') stream.addEventListener('metrics', event => {
    if (statusEvents === stream) statusPanel.consumeMetrics((event as MessageEvent).data);
  });
  if (logs) stream.addEventListener('log-change', () => {
    if (statusEvents === stream) logPanel.notifyChange();
  });
  stream.addEventListener("snapshot", event => {
    if (statusEvents !== stream) return;
    void statusPanel.consumeSnapshot((event as MessageEvent).data);
  });
  stream.addEventListener("error", () => {
    if (statusEvents !== stream) return;
    void statusPanel.recoverEvents();
  });
}

const visited = reactive({ configuration: false, authorization: false });
const authorizedDirsPanel = createAuthorizedDirsPanel({
  service: statusPanel.view, showToast, confirm: showModal, sdk: trimApp,
  visible: () => visited.authorization && !navigation.hides('authorization'),
});
const statusPolling = createPollingLifecycle({ refresh: fetchStatus, intervalMs: 30000 });
const panel = {
  toast, webEntry,
  navigation, visited, prompt, settings: settingsPanel, dirs: authorizedDirsPanel, status: statusPanel,
  versions: versionPanel, logs: logPanel, progress: installProgress, service: serviceActions,
  checkOrUpgrade, checkOnlineVersions, checkEnvironment: api.environment, toggleAutoRefresh,
  consoleAddon: api.consoleAddon, changeConsoleAddon: api.changeConsoleAddon,
  openConsole, dismissWeb, openBackup: () => openWebPage("/app/qwenpaw/web/backups", document.getElementById("openBackupBtn")),
};
export type PanelContext = typeof panel;
const stopHostTitle = createHostTitle(() => (webEntry.open ? "" : navigation.title), trimApp);
const app = createApp(App).provide(panelKey, panel);
app.use(router);
navigation.start();
app.onUnmount(() => {
  stopHostTitle();
  stopInstallerWatch();
  navigation.stop();
  statusPolling.destroy();
  statusPanel.destroy();
  logPanel.destroy();
  installProgress.destroy();
  settingsPanel.destroy();
  authorizedDirsPanel.destroy();
  statusEvents?.close();
  statusEvents = null;
  if (toast.id) dismiss(toast.id);
  window.removeEventListener("popstate", closeWebEntryOverlay);
  document.removeEventListener("keydown", handleOverlayKeydown);
  document.removeEventListener("visibilitychange", resumeVisiblePage);
  window.removeEventListener("pageshow", resumeVisiblePage);
});
app.mount('#consoleRoot');
logPanel.connect();

function enterView(view: ConsoleView | null): void {
  statusPanel.viewChanged();
  logPanel.viewChanged();
  syncStatusEvents();
  if (view === null || view === 'version' || (view === 'overview' && statusPanel.view.needsInstaller)) loadDeployment();
  if (view === null || view === 'configuration') {
    visited.configuration = true;
    void settingsPanel.fetchWebProxyPort();
  }
  if (view === null || view === 'authorization') {
    visited.authorization = true;
    void authorizedDirsPanel.refresh();
  }
}
fetchStatus();
statusPolling.start();

function resumeVisiblePage(): void {
  statusPanel.viewChanged();
  syncStatusEvents();
  if (document.hidden) return;
  installProgress.resume();
  if (visited.configuration && !navigation.hides('configuration') && settingsPanel.state.entryLogin === false && !settingsPanel.state.pending) {
    void settingsPanel.fetchWebProxyPort();
  }
}
document.addEventListener("visibilitychange", resumeVisiblePage);
window.addEventListener("pageshow", resumeVisiblePage);
installProgress.restore();

if (__PANEL_TEST__) Object.assign(window, {
  fetchStatus, fetchLogs, pickVersion: versionPanel.pickVersion, clearTerminalLogs: logPanel.clear,
  checkOrUpgrade, checkOnlineVersions, attachRunningInstall: installProgress.attachRunning,
});
