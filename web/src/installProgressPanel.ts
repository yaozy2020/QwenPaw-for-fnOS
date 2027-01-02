import { shallowReactive, shallowReadonly, shallowRef } from "vue";
import type { ApiClient, LogEntry, TaskRequest } from "./api";
import type { InstallActionKind } from "./versionPanel";
import { currentLocale, t } from "./i18n.ts";
import {
  createInstallTask,
  acceptInstallTask,
  observeInstallStatus,
  persistInstallTask,
  restoreInstallTask,
  clearStoredInstallTask,
} from "./installTask.mjs";

interface InstallProgressPanelOptions {
  api: Pick<ApiClient, "upgradeStatus" | "upgradeLogs">;
  showToast(message: string): void;
  errorMessage(error: unknown): string;
  fetchStatus(): Promise<void>;
}

export type InstallStep = "downloading" | "installing" | "starting";
export interface InstallStepsState { current: InstallStep | null; outcome: "done" | "failed" | null }
type ProgressDisplay = "running" | "unconfirmed" | "disconnected" | "timed-out" | "done" | "failed";
const emptyText = () => "";

export function createInstallProgressPanel({ api, showToast, errorMessage, fetchStatus }: InstallProgressPanelOptions) {
  const installTask = shallowRef(restoreInstallTask(installTaskStorage()) || createInstallTask());
  let taskAction = () => t("progress.taskLabel");
  const view = shallowReactive({
    open: false, display: "running" as ProgressDisplay,
    get spinner(): boolean { return this.display === "running"; },
    get icon(): boolean { return this.display !== "running" && this.display !== "unconfirmed"; },
    get success(): boolean { return this.display === "done"; },
    get minimize(): boolean {
      return this.display === "running" || this.steps.outcome === null && (this.display === "disconnected" || this.display === "timed-out");
    },
    get close(): boolean { return this.display !== "running"; },
    get owned() { return installTask.value.claimedBy !== null; },
    get trackable(): boolean { return this.owned || !!installTask.value.requestId; },
    titleText: emptyText as () => string,
    subtitleText: emptyText as () => string,
    lines: [] as LogEntry[],
    emptyText: emptyText as () => string,
    steps: { current: null, outcome: null } as InstallStepsState,
    get title(): string { return this.titleText(); },
    get subtitle(): string { return this.subtitleText(); },
    get empty(): string { return this.emptyText(); },
  });
  const UPGRADE_POLL_MAX_MS = 10 * 60 * 1000;
  const UPGRADE_POLL_FAIL_MAX = 6;
  const INSTALL_STEP_NAMES: InstallStep[] = ["downloading", "installing", "starting"];

  function installTaskStorage(): Storage | null {
    try { return window.sessionStorage; } catch { return null; }
  }

  let upgradePollTimer: ReturnType<typeof setInterval> | null = null;
  let upgradeStartedAt = 0;
  let pollFailureStreak = 0;
  let upPollLastAt = 0;
  let statusRun: number | null = null;
  let logsRun: number | null = null;
  let upgradeRunId = 0;
  let upgradeTerminal = false;
  let destroyed = false;
  function paintTaskLog(lines: LogEntry[], fallback: () => string) {
    view.lines = lines;
    view.emptyText = fallback;
  }

  function stopUpgradePolling(): void {
    if (upgradePollTimer !== null) {
      clearInterval(upgradePollTimer);
      upgradePollTimer = null;
    }
  }

  function showUpgradePollingFailure(timedOut: boolean): void {
    view.display = timedOut ? "timed-out" : "disconnected";
    view.titleText = () => (timedOut ? t("progress.timedOutTitle") : t("progress.disconnectedTitle"));
    view.subtitleText = () => (timedOut ? t("progress.timedOutSub") : t("progress.disconnectedSub"));
  }
  function installStepOf(phase: unknown): InstallStep | null {
    return INSTALL_STEP_NAMES.find(step => step === phase) ?? null;
  }

  function isCurrent(runId: number): boolean {
    return !destroyed && runId === upgradeRunId;
  }

  function showTaskDetails(): void {
    if (destroyed || !view.trackable || view.open) return;
    if (!upgradeTerminal && upgradePollTimer === null) {
      pollFailureStreak = 0;
      upgradeStartedAt = Date.now();
      view.titleText = () => t("progress.viewingOwnedTitle");
      view.subtitleText = () => t("progress.viewingOwnedSub");
      view.display = "running";
      void pollUpgradeLogs(true);
      upgradePollTimer = setInterval(pollUpgradeLogs, 800);
    } else if (upgradeTerminal) {
      void pollUpgradeLogs(true);
    }
    view.open = true;
  }

  function openUpgradeModal(
    task: ReturnType<typeof createInstallTask>,
    request?: { version: string; action: InstallActionKind },
  ): number {
    if (destroyed) return upgradeRunId;
    ++upgradeRunId;
    upgradeTerminal = false;
    pollFailureStreak = 0;
    installTask.value = task;
    if (view.trackable) persistInstallTask(installTaskStorage(), task);
    else clearStoredInstallTask(installTaskStorage());
    upgradeStartedAt = Date.now();
    taskAction = request ? () => t(`deploy.actionShort.${request.action}`) : () => t("progress.taskLabel");
    view.titleText = request
      ? () => t("progress.runningTitle", { action: taskAction(), version: request.version })
      : () => t("progress.viewingRunningTitle");
    view.subtitleText = () => t(request ? "progress.runningSub" : "progress.viewingRunningSub");
    view.display = "running";
    view.steps = { current: null, outcome: null };
    paintTaskLog([], () => t("progress.fetchingStatus"));
    view.open = true;
    stopUpgradePolling();
    void pollUpgradeLogs();
    upgradePollTimer = setInterval(pollUpgradeLogs, 800);
    return upgradeRunId;
  }

  function begin(version: string, action: InstallActionKind, request?: TaskRequest): number {
    const task = createInstallTask();
    if (request) {
      task.taskSeq = request.seq + 1;
      task.taskInstance = request.instance;
      task.requestId = request.request_id;
    }
    return openUpgradeModal(task, { version, action });
  }

  function attach(seq?: number | null, instance?: string | null): void {
    openUpgradeModal(createInstallTask({ attach: true, attachSeq: seq, attachInstance: instance }));
  }

  function accept(seq: unknown, instance: unknown): void {
    installTask.value = acceptInstallTask(installTask.value, seq, instance);
    persistInstallTask(installTaskStorage(), installTask.value);
  }

  function closeUpgradeModal(): void {
    view.open = false;
    stopUpgradePolling();
    if (!view.trackable || (!view.owned && view.display === "running")) {
      ++upgradeRunId;
      clearStoredInstallTask(installTaskStorage());
      installTask.value = createInstallTask();
    }
    void fetchStatus();
  }

  function minimizeUpgradeModal(): void {
    view.open = false;
    showToast(t("progress.minimizedToast"));
    void fetchStatus();
  }

  async function attachRunningInstall(): Promise<void> {
    if (destroyed) return;
    const runId = upgradeRunId;
    try {
      const result = await api.upgradeStatus();
      if (!isCurrent(runId)) return;
      if (!result.ok) { showToast(t("progress.readStatusFailed", { status: result.status })); return; }
      const status = result.data;
      if (!status.upgrading) {
        showToast(t("progress.noRunningTask"));
        void fetchStatus();
        return;
      }
      attach(status.seq, status.instance);
    } catch (error) {
      if (isCurrent(runId)) showToast(t("progress.cannotConnect", { error: errorMessage(error) }));
    }
  }

  async function pollUpgradeLogs(immediate = false): Promise<void> {
    const now = Date.now();
    if (!immediate && now - upPollLastAt < 1200) return;
    if (destroyed || document.hidden) return;
    upPollLastAt = now;
    const runId = upgradeRunId;
    const taskSeq = installTask.value.taskSeq;
    const taskInstance = installTask.value.taskInstance;

    // pip has finished by Starting. Keep the last output and read once more at the terminal state.
    if (view.owned && (view.steps.current !== "starting" || upgradeTerminal) && logsRun !== runId && taskSeq !== null && taskInstance !== null) {
      logsRun = runId;
      void api.upgradeLogs(taskSeq, taskInstance).then(logsRes => {
        if (!isCurrent(runId) || installTask.value.taskSeq !== taskSeq || installTask.value.taskInstance !== taskInstance || !logsRes.ok) return;
        const data = logsRes.data;
        if (!data.success || !Array.isArray(data.logs) || data.logs.length === 0) return;
        if (data.logs.length !== view.lines.length || data.logs.some((line, i) =>
          typeof line === "string" ? line !== view.lines[i] : line?.message !== (view.lines[i] as { message?: string })?.message)) {
          paintTaskLog(data.logs, () => t("progress.waitingPip"));
        }
      }).catch(error => {
        console.warn("pollUpgradeLogs err:", error);
      }).finally(() => {
        if (logsRun === runId) logsRun = null;
      });
    }

    if (statusRun === runId) return;
    statusRun = runId;
    try {
      const statusRes = await api.upgradeStatus();
      if (!isCurrent(runId)) return;
      if (!statusRes.ok) {
        recordUpgradeStatusFailure();
        return;
      }

      const data = statusRes.data;
      pollFailureStreak = 0;
      const previousTask = installTask.value;
      const observed = observeInstallStatus(previousTask, data);
      installTask.value = observed.state;
      if (observed.state !== previousTask) {
        persistInstallTask(installTaskStorage(), observed.state);
      }
      if (observed.terminal) {
        if (!upgradeTerminal) void fetchStatus();
        const refreshLog = !upgradeTerminal && view.steps.current === "starting";
        upgradeTerminal = true;
        if (refreshLog) void pollUpgradeLogs(true);
        stopUpgradePolling();
        clearStoredInstallTask(installTaskStorage());
      }

      const observedStep = observed.owned && !observed.terminal ? installStepOf(data.phase) : null;
      if (observedStep && observedStep !== view.steps.current) {
        view.steps = { current: observedStep, outcome: null };
      }

      if (observedStep === "starting") {
        const seconds = data.starting_secs;
        if (typeof seconds === "number" && Number.isSafeInteger(seconds) && seconds >= 0) {
          view.subtitleText = () => t("progress.startWait", { seconds });
        }
      }
      if (observed.owned && data.upgrading && view.lines.length === 0) {
        const phase = typeof data.phase === "string" ? data.phase : "";
        paintTaskLog([], () => (
          phase === "downloading" ? t("progress.phase.downloading")
            : phase === "installing" ? t("progress.phase.installing")
              : phase === "starting" ? t("progress.phase.starting")
                : t("progress.phase.running")
        ));
      }

      if (observed.owned && !observed.terminal && Date.now() - upgradeStartedAt > UPGRADE_POLL_MAX_MS) {
        stopUpgradePolling();
        showUpgradePollingFailure(true);
        return;
      }

      if (!observed.owned) {
        const changed = observed.reason === "instance-mismatch" || observed.reason === "request-mismatch"
          || (observed.reason === "seq-mismatch" && typeof data.seq === "number" && previousTask.taskSeq !== null && data.seq > previousTask.taskSeq);
        if (!changed && Date.now() - upgradeStartedAt <= 10000) return;
        stopUpgradePolling();
        ++upgradeRunId;
        clearStoredInstallTask(installTaskStorage());
        installTask.value = createInstallTask();
        view.steps = { current: null, outcome: null };
        paintTaskLog([], emptyText);
        view.display = "unconfirmed";
        view.titleText = () => t("progress.unconfirmedTitle");
        view.subtitleText = () => t(changed ? "progress.unconfirmedMismatch" : "progress.unconfirmedNoReceipt");
        if (!view.open) showToast(view.subtitle);
        return;
      }

      if (observed.terminal) {
        view.steps = { current: view.steps.current, outcome: observed.outcome };

        view.display = observed.outcome === "failed" ? "failed" : "done";

        if (observed.outcome === "failed") {
          view.titleText = () => t("progress.failedTitle", { action: taskAction() });
          const detail = (typeof data.action === "string" && data.action !== "recover" && data.reason?.trim())
            || (typeof data.error === "string" && data.error.trim())
            || (typeof data.message === "string" && data.message.trim())
            || "";
          const recoveryError = typeof data.recovery_error === "string" ? data.recovery_error.trim() : "";
          const recoveryRequired = data.action === "recover" || data.recovery_required === true;
          view.subtitleText = () => {
            const recoveryNote = recoveryRequired || recoveryError
              ? (recoveryError
                ? t("progress.recoveryError", { error: recoveryError })
                : t("progress.recoveryIncomplete"))
              : t("progress.checkLogsNote");
            const sep = currentLocale.value === "en" ? "; " : "；";
            return detail ? `${detail}${sep}${recoveryNote}` : recoveryNote;
          };
        } else {
          view.titleText = () => t("progress.doneTitle", { action: taskAction() });
          view.subtitleText = () => data.actual && data.expected
            ? t("progress.versions", { expected: data.expected, actual: data.actual })
            : t("progress.doneSub");
          if (view.lines.length === 0) paintTaskLog([], () => t("progress.doneNoLogs"));
        }
        if (!view.open) {
          showToast(observed.outcome === "failed"
            ? t("progress.bgFailedToast", { action: taskAction() })
            : t("progress.bgDoneToast", { action: taskAction() }));
        }
      }
    } catch (error) {
      if (!isCurrent(runId)) return;
      console.error("pollUpgradeStatus err:", error);
      recordUpgradeStatusFailure();
    } finally {
      if (statusRun === runId) statusRun = null;
    }
  }

  function recordUpgradeStatusFailure(): void {
    pollFailureStreak += 1;
    const elapsed = Date.now() - upgradeStartedAt;
    const timedOut = elapsed > UPGRADE_POLL_MAX_MS;
    if (timedOut || pollFailureStreak >= UPGRADE_POLL_FAIL_MAX) {
      stopUpgradePolling();
      showUpgradePollingFailure(timedOut);
    }
  }

  function resume(): void {
    if (upgradePollTimer !== null) void pollUpgradeLogs(true);
  }

  function restore(): void {
    if (installTask.value.taskSeq !== null && installTask.value.taskInstance !== null) {
      openUpgradeModal(installTask.value);
    }
  }

  return {
    view: shallowReadonly(view), begin, attach, accept, isCurrent,
    get generation() { return upgradeRunId; },
    close: closeUpgradeModal,
    minimize: minimizeUpgradeModal,
    attachRunning: attachRunningInstall,
    showTaskDetails,
    resume,
    restore,
    destroy: () => {
      destroyed = true;
      ++upgradeRunId;
      stopUpgradePolling();
      view.open = false;
    },
  };
}
