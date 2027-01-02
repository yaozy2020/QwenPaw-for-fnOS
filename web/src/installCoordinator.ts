import type { ApiClient, TaskRequest } from "./api.ts";
import type { createInstallProgressPanel } from "./installProgressPanel.ts";
import type { ModalOptionsWithoutInput } from "./modal.ts";
import type { createVersionPanel } from "./versionPanel.ts";
import type { StatusView } from "./statusPanel.ts";
import { localizeBackendMessage, t } from "./i18n.ts";

interface InstallCoordinatorOptions {
  api: Pick<ApiClient, "upgradeStatus" | "upgrade">;
  progress: ReturnType<typeof createInstallProgressPanel>;
  versionPanel: ReturnType<typeof createVersionPanel>;
  currentMirror(): string | undefined;
  service: Pick<StatusView, "recovery" | "reachable" | "data" | "versionValue">;
  showModal(options: ModalOptionsWithoutInput): Promise<boolean>;
  showToast(message: string): void;
  errorMessage(error: unknown): string;
}

export function createInstallCoordinator({
  api,
  progress,
  versionPanel,
  currentMirror,
  service,
  showModal,
  showToast,
  errorMessage,
}: InstallCoordinatorOptions) {
  function blocked(): boolean {
    const reason = service.recovery;
    if (!reason && service.reachable === true) return false;
    showToast(reason ? t("install.paused", { reason }) : t("install.unreachable"));
    return true;
  }

  let submitting = false;
  async function checkOrUpgrade(): Promise<void> {
    if (submitting) return;
    submitting = true;
    try { await confirmInstall(); } finally { submitting = false; }
  }

  async function confirmInstall(): Promise<void> {
    if (service.data?.installed && !service.versionValue) {
      showToast(t("service.versionUnconfirmed"));
      return;
    }
    const requestedVersion = versionPanel.selectedVersion();
    if (!requestedVersion) {
      showToast(t("install.pickFirst"));
      return;
    }
    if (blocked()) return;
    const generation = progress.generation;
    const baseline = service.data?.install;
    const current = versionPanel.currentRunningVersion();
    const requestedMirror = currentMirror();
    const backup = versionPanel.view.backup;
    const action = versionPanel.currentInstallActionKind();
    const compatibilityNote = (backup ? t("install.backupNote") : "") + (versionPanel.isAdapted() ? "" : t("install.unpatchedNote"));
    const ok = await showModal({
      title: t(`install.confirm.${action}Title`),
      message: t(`install.confirm.${action}Msg`, {
        note: compatibilityNote,
        current,
        version: requestedVersion,
      }),
      type: action === "install" ? "primary" : action === "downgrade" ? "danger" : "warn",
      confirmText: t(`install.confirm.${action}Btn`),
      cancelText: t(action === "downgrade" ? "install.confirm.downgradeCancel" : "common.cancel"),
    });
    if (!ok || !progress.isCurrent(generation)) return;

    if (blocked()) return;
    let task: TaskRequest;
    try {
      const status = await api.upgradeStatus();
      if (!progress.isCurrent(generation)) return;
      const { seq, instance, upgrading, running } = status.data;
      if (!status.ok || status.data.success === false || typeof seq !== "number" || !Number.isSafeInteger(seq) || seq < 0 || !instance || typeof upgrading !== "boolean") {
        showToast(t("progress.readStatusFailed", { status: status.status }));
        return;
      }
      if (status.data.recovery_required) {
        showToast(status.data.recovery_error || t("install.recoveryBlocked"));
        return;
      }
      if (upgrading || running) {
        showToast(t("install.alreadyRunning"));
        progress.attach(seq, instance);
        return;
      }
      if ((baseline?.seq !== undefined && baseline.seq !== seq) || (baseline?.instance && baseline.instance !== instance)) {
        showToast(t("backend.stale_task"));
        return;
      }
      const request_id = Array.from(crypto.getRandomValues(new Uint8Array(16)), byte => byte.toString(16).padStart(2, "0")).join("");
      task = { seq, instance, request_id };
    } catch (error) {
      if (progress.isCurrent(generation)) showToast(t("progress.cannotConnect", { error: errorMessage(error) }));
      return;
    }
    if (blocked()) return;

    if (versionPanel.selectedVersion() !== requestedVersion || !versionPanel.hasVersion(requestedVersion)
      || requestedMirror !== currentMirror() || backup !== versionPanel.view.backup
      || action !== versionPanel.currentInstallActionKind() || current !== versionPanel.currentRunningVersion()) {
      showToast(t("install.changedRetry"));
      return;
    }
    const requestRunId = progress.begin(requestedVersion, action, task);

    try {
      const result = await api.upgrade(requestedVersion, requestedMirror, backup, task);
      if (!progress.isCurrent(requestRunId) || progress.view.owned) return;
      const data = result.data;
      if (result.status < 500 && data.success === false) {
        const backendMsg = localizeBackendMessage(data.code, data.message);
        showToast(t("install.notStarted", { reason: backendMsg || t("install.backendRejected") }));
        progress.close();
        return;
      }
      if (result.ok && data.success && data.seq === task.seq + 1 && data.instance === task.instance && data.request_id === task.request_id) {
        progress.accept(data.seq, data.instance);
      } else {
        progress.resume();
      }
    } catch {
      if (progress.isCurrent(requestRunId)) progress.resume();
    }
  }

  return { checkOrUpgrade };
}
