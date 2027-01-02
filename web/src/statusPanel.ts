import type { ApiClient, StatusResponse } from "./api";
import { shallowReactive, shallowReadonly, watch } from "vue";
import type { StatusData } from "./statusStore.ts";
import { formatUptime, isStatusSnapshot } from "./statusStore.ts";
import { authPresentation } from "./authPresentation.ts";
import { currentLocale, t } from "./i18n.ts";

interface StatusPanelOptions {
  api: Pick<ApiClient, "status">;
  errorMessage(error: unknown): string;
  visible(): boolean;
}

export function createStatusPanel({ api, errorMessage, visible }: StatusPanelOptions) {
  let statusReqSeq = 0;
  let destroyed = false;
  let lastEventRecoveryAt = -Infinity;
  let eventRecovery: Promise<void> | null = null;
  const view = shallowReactive({
    reachable: null as boolean | null,
    recovery: "",
    data: null as Readonly<StatusData> | null,
    cpu: null as number | null,
    memKB: null as number | null,
    get busyInstall(): boolean {
      return !!this.data?.installing;
    },
    versionValue: "",
    checkedAt: null as Date | null,
    uptime: "",
    port: "—",
    auth: authPresentation(null),
    get servicePort(): string {
      return this.reachable === false ? t("status.unavailable") : this.port;
    },
    get starting(): boolean {
      return !!this.data?.running && this.data.startup === 'starting';
    },
    get consoleAvailable(): boolean {
      return this.reachable === true && !!this.data?.installed && this.data.running && !this.starting && !this.recovery;
    },
    get backupAvailable(): boolean {
      return this.consoleAvailable;
    },
    get needsInstaller(): boolean {
      return this.data?.installed === false && !this.recovery && !this.busyInstall;
    },
    get version(): string {
      if (this.reachable === null) return "—";
      if (!this.reachable) return t("status.unavailable");
      if (!this.data?.installed) return t("status.versionUninstalled");
      return this.versionValue || t("status.versionPending");
    },
    get checked(): string {
      if (this.reachable === false) return t("status.syncFailed");
      return this.checkedAt
        ? t("status.lastSync", { time: this.checkedAt.toLocaleTimeString(currentLocale.value, { hour12: false }) })
        : t("status.waitingSync");
    },
  });

  let uptimeTimer: ReturnType<typeof setInterval> | null = null;
  function syncUptimeTimer(): void {
    const running = !destroyed && !!view.data?.startAt && visible() && !document.hidden;
    if (running && uptimeTimer === null) {
      uptimeTimer = window.setInterval(() => {
        if (visible() && !document.hidden) updateUptime();
        else syncUptimeTimer();
      }, 1000);
    } else if (!running && uptimeTimer !== null) {
      window.clearInterval(uptimeTimer);
      uptimeTimer = null;
    }
  }
  function updateUptime(): void {
    view.uptime = view.data?.startAt
      ? formatUptime(Math.max(0, Math.floor(Date.now() / 1000) - view.data.startAt), currentLocale.value)
      : "";
    syncUptimeTimer();
  }

  const stopLocaleWatch = watch(currentLocale, () => {
    if (view.data?.startAt) updateUptime();
  });

  async function fetchStatus(snapshot?: unknown): Promise<void> {
    if (destroyed || document.hidden) return;
    if (snapshot !== undefined && !isStatusSnapshot(snapshot)) {
      await recoverInvalidEvent();
      return;
    }
    // 每个有效快照也推进请求序号，淘汰已在途 GET 的成功和失败。
    const mySeq = ++statusReqSeq;
    try {
      let data: StatusResponse;
      if (snapshot) {
        data = snapshot;
      } else {
        const result = await api.status();
        if (!result.ok) throw new Error("HTTP " + result.status);
        if (result.data?.success !== true || typeof result.data.installed !== "boolean"
          || typeof result.data.running !== "boolean") throw new Error(t("status.invalidSnapshot"));
        data = result.data;
      }
      if (mySeq !== statusReqSeq || document.hidden) return;
      view.reachable = true;
      view.recovery = data.install?.recovery_required === true ? data.install.recovery_error?.trim() || t("status.recoveryFallback") : "";
      const installing = !!data.install?.running;
      view.versionValue = data.installed ? data.version || "" : "";
      view.data = { installed: data.installed, recoveryReason: view.recovery, running: !!data.running,
        startup: data.startup, installing,
        install: { seq: data.install?.seq, instance: data.install?.instance },
        autostartPaused: data.autostartPaused === true && !data.running && !installing,
        pid: String(data.pid ?? "-"), startAt: data.running && data.startAt ? data.startAt : null };
      view.cpu = typeof data.cpu === "number" ? data.cpu : null;
      view.memKB = typeof data.memKB === "number" ? data.memKB : null;
      view.checkedAt = new Date();
      view.auth = authPresentation(data.installed ? data.authStatus || "unknown" : "unknown");
      view.port = String(data.port ?? "—");
    } catch (error) {
      if (mySeq !== statusReqSeq || document.hidden) return;
      console.error("fetchStatus err:", error);
      view.reachable = false;
      view.checkedAt = null;
      view.versionValue = "";
      view.data = { installed: null, running: false, pid: "-", startAt: null, degraded: true, degradedDetail: errorMessage(error) };
      view.cpu = null;
      view.memKB = null;
      view.auth = authPresentation("offline");
    }
    updateUptime();
  }

  // 坏帧/连续断线共用一次有界恢复；失败后仍由 30s 轮询保证进展。
  function recoverInvalidEvent(): Promise<void> {
    if (destroyed || document.hidden) return Promise.resolve();
    if (eventRecovery) return eventRecovery;
    const now = Date.now();
    if (now - lastEventRecoveryAt < 30000) return Promise.resolve();
    lastEventRecoveryAt = now;
    eventRecovery = fetchStatus().finally(() => { eventRecovery = null; });
    return eventRecovery;
  }

  function consumeSnapshot(rawData: unknown): Promise<void> {
    if (destroyed || document.hidden) return Promise.resolve();
    if (typeof rawData === "string") {
      try {
        const data: unknown = JSON.parse(rawData);
        return fetchStatus(data);
      } catch {}
    }
    return recoverInvalidEvent();
  }

  return {
    refresh: fetchStatus,
    consumeSnapshot,
    consumeMetrics(rawMetrics: string) {
      const current = view.data;
      if (destroyed || !current?.running || document.hidden) return;
      try {
        const m = JSON.parse(rawMetrics);
        if (m.pid === 0) { void recoverInvalidEvent(); return; }
        if (String(m.pid) !== current.pid || m.startAt !== current.startAt ||
          !(m.cpu === null || (Number.isFinite(m.cpu) && m.cpu >= 0 && m.cpu <= 100)) ||
          !Number.isSafeInteger(m.memKB) || m.memKB < 0) return;
        view.cpu = m.cpu;
        view.memKB = m.memKB;
      } catch { /* A partial resource frame never changes process or action state. */ }
    },
    recoverEvents: recoverInvalidEvent,
    viewChanged: () => {
      if (destroyed) return;
      if (visible() && !document.hidden) updateUptime();
      else syncUptimeTimer();
    },
    destroy: () => {
      destroyed = true;
      ++statusReqSeq;
      stopLocaleWatch();
      syncUptimeTimer();
    },
    view: shallowReadonly(view),
  };
}

export type StatusView = ReturnType<typeof createStatusPanel>["view"];
