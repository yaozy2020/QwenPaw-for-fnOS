import { localizeBackendMessage, t } from "./i18n.ts";

export function operationSucceeded<T extends { success?: boolean; code?: string; message?: string }>(
  result: { ok: boolean; status: number; data: T },
): T {
  if (!result.ok || result.data.success !== true) {
    const port = result.data && (result.data as { port?: unknown }).port;
    const params = typeof port === "number" || typeof port === "string" ? { port } : undefined;
    throw new Error(localizeBackendMessage(result.data.code, result.data.message, undefined, params) || t("common.opFailed", { status: result.status }));
  }
  return result.data;
}
