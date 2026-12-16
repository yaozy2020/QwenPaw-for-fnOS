import { ApiClientError, type ApiClient } from "./api.ts";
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

  async function checkOrUpgrade(): Promise<void> {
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
    const requestedMirror = currentMirror();
    const backup = versionPanel.view.backup;
    const action = versionPanel.currentInstallActionKind();
    const compatibilityNote = (backup ? t("install.backupNote") : "") + (versionPanel.isAdapted() ? "" : t("install.unpatchedNote"));
    const ok = await showModal({
      title: t(`install.confirm.${action}Title`),
      message: t(`install.confirm.${action}Msg`, {
        note: compatibilityNote,
        current: versionPanel.currentRunningVersion(),
        version: requestedVersion,
      }),
      type: action === "install" ? "primary" : action === "downgrade" ? "danger" : "warn",
      confirmText: t(`install.confirm.${action}Btn`),
      cancelText: t(action === "downgrade" ? "install.confirm.downgradeCancel" : "common.cancel"),
    });
    if (!ok) return;

    if (blocked()) return;
    try {
      const status = await api.upgradeStatus();
      if (status.ok && status.data.recovery_required === true) {
        showToast(status.data.recovery_error || t("install.recoveryBlocked"));
        return;
      }
      if (status.ok && status.data.upgrading) {
        showToast(t("install.alreadyRunning"));
        await progress.attachRunning();
        return;
      }
    } catch {}
    if (blocked()) return;

    if (!versionPanel.hasVersion(requestedVersion) || requestedMirror !== currentMirror()) {
      showToast(t("install.changedRetry"));
      return;
    }
    const requestRunId = progress.begin(requestedVersion, action);

    try {
      const result = await api.upgrade(requestedVersion, requestedMirror, backup);
      if (!progress.isCurrent(requestRunId)) return;
      const data = result.data;
      if (data.success === false) {
        const backendMsg = localizeBackendMessage(data.code, data.message);
        if (data.running) {
          showToast(backendMsg || t("install.alreadyRunningFallback"));
          progress.attach(data.seq, data.instance);
          return;
        }
        showToast(t("install.notStarted", { reason: backendMsg || t("install.backendRejected") }));
        progress.close();
        return;
      }
      if (!result.ok || data.success !== true) {
        throw new Error(localizeBackendMessage(data.code, data.message) || t("install.acceptFailed", { status: result.status }));
      }
      progress.accept(data.seq, data.instance);
    } catch (error) {
      if (!progress.isCurrent(requestRunId)) return;
      if (!(error instanceof ApiClientError)) {
        showToast(t("install.requestFailed", { error: errorMessage(error) }));
        progress.close();
        return;
      }
      progress.attach();
    }
  }

  return { checkOrUpgrade };
}
