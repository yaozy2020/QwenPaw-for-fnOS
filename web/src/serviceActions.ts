import { reactive, ref } from "vue";
import type { ApiClient } from "./api";
import { operationSucceeded } from "./apiResult.ts";
import type { ModalOptionsWithoutInput } from "./modal";
import type { StatusView } from "./statusPanel";
import { localizeBackendMessage, t, type MessageKey } from "./i18n.ts";

type ServiceAction = "start" | "stop" | "restart";
const actionKeys: Record<ServiceAction, MessageKey> = {
  start: "service.act.start",
  stop: "service.act.stop",
  restart: "service.act.restart",
};

interface ServiceActionsOptions {
  api: Pick<ApiClient, "controlService" | "uninstallKernel">;
  service: Pick<StatusView, "reachable" | "recovery" | "data" | "versionValue">;
  showModal(options: ModalOptionsWithoutInput): Promise<boolean>;
  showToast(message: string): void;
  errorMessage(error: unknown): string;
  fetchStatus(): Promise<void>;
  fetchLogs(): void;
}

export function createServiceActions({ api, service, showModal, showToast, errorMessage, fetchStatus, fetchLogs }: ServiceActionsOptions) {
  const action = ref<"" | ServiceAction | "uninstall">("");
  const view = reactive({
    // 失败信息留在对应卡片里，直到下一次操作；成功提示才走 toast。
    error: "",
    uninstallError: "",
    get pending(): string {
      if (action.value === "uninstall") return t("service.uninstalling");
      return action.value ? t("service.pending", { action: t(actionKeys[action.value]) }) : "";
    },
  });

  // 启动不打断当前工作；停止与重启会中断服务，需要确认。
  async function control(act: ServiceAction): Promise<void> {
    if (action.value) return;
    view.error = "";
    const actionName = t(actionKeys[act]);
    if (act !== "start") {
      const ok = await showModal({
        title: t("service.confirmTitle", { action: actionName }),
        message: t("service.confirmMsg", { action: actionName, extra: act === "restart" ? t("service.restartExtra") : "" }),
        type: act === "stop" ? "danger" : "primary",
        confirmText: t("service.confirmBtn", { action: actionName }),
      });
      if (!ok) return;
    }
    if (action.value || service.recovery || service.reachable !== true) return;
    action.value = act;
    try {
      showToast(view.pending);
      const data = operationSucceeded(await api.controlService(act));
      showToast(data.code === "service_started" || data.code === "service_restarted"
        ? t("status.desc.starting") : localizeBackendMessage(data.code, data.message) || t("service.done", { action: actionName }));
      await fetchStatus();
      fetchLogs();
    } catch (error) {
      view.error = t("service.failed", { error: errorMessage(error) });
    } finally {
      action.value = "";
    }
  }

  async function uninstall(): Promise<void> {
    if (action.value) return;
    view.uninstallError = "";
    if (!service.versionValue) {
      view.uninstallError = service.data?.installed ? t("service.versionUnconfirmed") : t("service.notInstalled");
      return;
    }
    const ok = await showModal({
      title: t("service.uninstallTitle"),
      message: t("service.uninstallMsg", { version: service.versionValue }),
      type: "danger",
      confirmText: t("service.uninstallConfirm"),
    });
    if (!ok || action.value || service.recovery || service.reachable !== true) return;
    action.value = "uninstall";
    try {
      showToast(view.pending);
      const data = operationSucceeded(await api.uninstallKernel());
      showToast(localizeBackendMessage(data.code, data.message) || t("service.uninstalled"));
      await fetchStatus();
      fetchLogs();
    } catch (error) {
      view.uninstallError = t("service.uninstallFailed", { error: errorMessage(error) });
    } finally {
      action.value = "";
    }
  }

  return { view, control, uninstall };
}
