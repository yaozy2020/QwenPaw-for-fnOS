import type { ApiClient } from "./api";
import { operationSucceeded } from "./apiResult.ts";
import { computed, reactive, shallowReadonly } from "vue";
import type { StatusView } from "./statusPanel";
import type { ShowModal } from "./modal";
import { currentLocale, localizeBackendMessage, t, type MessageKey } from "./i18n.ts";

const PORT_CHECK_CODES = new Set(["invalid_port_range", "supervisor_port_in_use", "kernel_port_in_use", "port_in_use"]);

function isValidPortInput(value: string): boolean {
  return /^[0-9]+$/.test(value) && (Number(value) === 0 || Number(value) >= 1024 && Number(value) <= 65535);
}

const MIRROR_SPECS: readonly { value: string; labelKey: MessageKey }[] = [
  { value: "https://mirrors.cloud.tencent.com/pypi/simple", labelKey: "mirror.tencent" },
  { value: "https://mirrors.aliyun.com/pypi/simple/", labelKey: "mirror.aliyun" },
  { value: "https://pypi.tuna.tsinghua.edu.cn/simple", labelKey: "mirror.tsinghua" },
  { value: "https://pypi.mirrors.ustc.edu.cn/simple/", labelKey: "mirror.ustc" },
  { value: "", labelKey: "mirror.pypi" },
];

function canonicalMirror(value: string): string {
  const normalized = value.replace(/\/+$/, "");
  if (normalized === "https://pypi.org/simple") return "";
  return MIRROR_SPECS.find(item => item.value && item.value.replace(/\/+$/, "") === normalized)?.value ?? value;
}

interface SettingsPanelOptions {
  service: Pick<StatusView, "reachable" | "servicePort">;
  api: Pick<ApiClient,
    "changePort" | "settingsStatus" | "checkPort" | "webProxyPort" | "changeWebProxyPort" | "resetAuth" | "getMirror" | "setMirror">;
  showModal: ShowModal;
  showToast(message: string): void;
  errorMessage(error: unknown): string;
  fetchStatus(): void;
  fetchLogs(): void;
  fetchVersionList(sourceChanged?: boolean): Promise<boolean>;
}

export function createSettingsPanel({
  api, service, showModal, showToast, errorMessage, fetchStatus, fetchLogs, fetchVersionList,
}: SettingsPanelOptions) {
  const state = reactive({
    proxyPort: null as number | null, proxyPublic: null as boolean | null, proxyDraft: false,
    entryLogin: null as boolean | null,
    pending: false, saving: false, portSeconds: null as number | null,
    proxyReadState: 'idle' as 'idle' | 'loading' | 'ready' | 'error',
    // 失败信息留在配置卡片里，直到下一次操作；成功提示才走 toast。
    error: "", authError: "",
    get proxyKnown(): boolean {
      return this.proxyReadState === 'ready' && this.proxyPort !== null && this.proxyPublic !== null;
    },
  });
  let webProxyReadSeq = 0;
  let destroyed = false;
  let endWait: (() => void) | undefined;
  function waitForNextRead(): Promise<void> {
    return new Promise(resolve => {
      const timer = setTimeout(finish, 1000);
      function finish() {
        clearTimeout(timer);
        endWait = undefined;
        resolve();
      }
      endWait = finish;
    });
  }
  let portPrecheckSeq = 0;
  const mirror = reactive({ value: '', ready: false, open: false, saving: false });
  const mirrors = computed(() => MIRROR_SPECS.map(item => ({ value: item.value, label: t(item.labelKey) })));
  let mirrorRead = 0;

  function setWebProxyScope(value: boolean | null): void {
    state.proxyPublic = value;
    if (value !== null) state.proxyDraft = value;
  }

  async function runAction(action: () => Promise<void>): Promise<void> {
    if (destroyed || state.pending) return;
    state.pending = true;
    try { await action(); }
    finally { state.pending = false; state.saving = false; }
  }

  // 返回 null 表示端口可用；返回文案时由弹窗就地显示，弹窗保持打开。
  async function precheckPort(port: number, target: "kernel" | "web-proxy"): Promise<string | null> {
    const seq = ++portPrecheckSeq;
    try {
      const result = await api.checkPort(port, target);
      if (destroyed || seq !== portPrecheckSeq) return null;
      if (result.ok && result.data && (result.data.success === true || result.data.valid === true)) return null;
      const code = result.data?.code;
      if (typeof code === "string" && PORT_CHECK_CODES.has(code)) {
        return localizeBackendMessage(code, "", currentLocale.value, { port });
      }
      return t("settings.portPrecheckFailed", { port });
    } catch {
      if (destroyed || seq !== portPrecheckSeq) return null;
      return t("settings.portPrecheckFailed", { port });
    }
  }

  async function changeServicePort(): Promise<void> {
    state.error = "";
    if (service.reachable !== true) {
      state.error = t("settings.portNotSyncedToast");
      fetchStatus();
      return;
    }
    const currentPort = service.servicePort;
    const raw = await showModal({
      title: t("settings.changePortTitle"),
      message: t("settings.changePortMsg"),
      type: "warn",
      confirmText: t("settings.changePortConfirm"),
      input: {
        label: t("settings.newPortLabel"),
        value: currentPort,
        inputMode: "numeric",
        placeholder: t("settings.servicePortPlaceholder"),
        validate: isValidPortInput,
        invalidMessage: t("settings.invalidPort"),
        check: value => value === currentPort ? Promise.resolve(null) : precheckPort(Number.parseInt(value, 10), "kernel"),
      },
    });
    if (destroyed || raw === null || raw === false || raw === currentPort) return;
    const newPort = Number.parseInt(raw, 10);
    if (!Number.isInteger(newPort) || newPort < 0 || newPort > 65535 || (newPort > 0 && newPort < 1024)) {
      state.error = t("settings.invalidPort");
      return;
    }
    if (service.reachable !== true) {
      state.error = t("settings.portNotSyncedToast");
      return;
    }
    state.saving = true;
    const started = performance.now();
    let confirmed = false;
    try {
      showToast(t(newPort === 0 ? "settings.savingAutoPort" : "settings.savingPort", { port: newPort }));
      let result = await api.changePort(newPort);
      if (destroyed) return;
      if (result.status === 202) {
        const { seq, instance, running } = result.data;
        if (!result.ok || running !== true || typeof seq !== "number" || !Number.isSafeInteger(seq)
            || seq < 1 || typeof instance !== "string" || !instance.trim()) throw new Error();
        // Never replay a write. A missing or superseded receipt cannot confirm a change.
        let misses = 0;
        while (!destroyed) {
          state.portSeconds = Math.floor((performance.now() - started) / 1000);
          if (state.portSeconds >= 170) throw new Error();
          await waitForNextRead();
          if (destroyed) return;
          try {
            result = await api.settingsStatus(seq, instance);
          } catch (error) {
            if (++misses >= 3) throw error;
            continue;
          }
          if (destroyed) return;
          if (!result.ok || result.data.seq !== seq || result.data.instance !== instance) throw new Error();
          misses = 0;
          if (result.data.running === false && typeof result.data.success === "boolean") break;
          if (result.data.running !== true) throw new Error();
        }
      }
      if (destroyed) return;
      confirmed = typeof result.data?.success === "boolean";
      const data = operationSucceeded(result);
      showToast(data.message || t("settings.portChanged", { port: newPort }));
    } catch (error) {
      if (!destroyed) state.error = confirmed ? t("settings.changePortFailed", { error: errorMessage(error) }) : t("settings.portUnconfirmed");
    } finally {
      state.portSeconds = null;
      if (!destroyed) { fetchStatus(); fetchLogs(); }
    }
  }

  function clearWebProxy(): void {
    state.proxyPort = null;
    state.entryLogin = null;
    setWebProxyScope(null);
    state.proxyReadState = 'error';
  }

  async function fetchWebProxyPort(): Promise<void> {
    if (destroyed) return;
    const seq = ++webProxyReadSeq;
    state.proxyReadState = 'loading';
    try {
      const result = await api.webProxyPort();
      if (seq !== webProxyReadSeq) return;
      const { data } = result;
      if (!result.ok || !data) {
        clearWebProxy();
        return;
      }
      state.entryLogin = data.entryLogin === true;
      const validPort = Number.isInteger(data.port) && data.port > 0 && data.port <= 65535;
      state.proxyPort = validPort ? data.port : null;
      setWebProxyScope(typeof data.public === "boolean" ? data.public : null);
      state.proxyReadState = validPort && state.proxyPublic !== null ? 'ready' : 'error';
    } catch (error) {
      if (seq !== webProxyReadSeq) return;
      clearWebProxy();
      console.error("fetchWebProxyPort err:", error);
    }
  }

  function proxySnapshot() {
    if (!state.proxyKnown || state.proxyPort === null || state.proxyPublic === null) {
      state.error = t("settings.proxyUnknownToast");
      return null;
    }
    const revision = webProxyReadSeq;
    return {
      port: state.proxyPort,
      publicAccess: state.proxyPublic,
      current() {
        if (destroyed) return false;
        if (revision === webProxyReadSeq && state.proxyKnown) return true;
        state.error = t("settings.proxyChangedDuringEdit");
        return false;
      },
    };
  }

  async function changeWebProxyPort(): Promise<void> {
    state.error = "";
    const snapshot = proxySnapshot();
    if (!snapshot) return;
    const currentPort = String(snapshot.port);
    const raw = await showModal({
      title: t("settings.changeProxyTitle"),
      message: t("settings.changeProxyMsg"),
      type: "warn",
      confirmText: t("settings.changeProxyConfirm"),
      input: {
        label: t("settings.proxyPortLabel"),
        value: currentPort,
        inputMode: "numeric",
        placeholder: t("settings.proxyPortPlaceholder"),
        validate: isValidPortInput,
        invalidMessage: t("settings.invalidProxyPort"),
        check: value => value === currentPort ? Promise.resolve(null) : precheckPort(Number(value), "web-proxy"),
      },
    });
    if (raw === null || raw === false) return;
    const newPort = Number(raw);
    if (!Number.isInteger(newPort) || newPort < 0 || newPort > 65535 || (newPort > 0 && newPort < 1024)) {
      state.error = t("settings.invalidProxyPort");
      return;
    }
    if (!snapshot.current()) return;
    const { publicAccess } = snapshot;
    state.saving = true;
    ++webProxyReadSeq;
    setWebProxyScope(null);
    try {
      const data = operationSucceeded(await api.changeWebProxyPort(newPort, publicAccess));
      if (!Number.isInteger(data.port) || data.port <= 0 || data.port > 65535) {
        throw new Error(t("settings.proxyInvalidBackend"));
      }
      state.proxyPort = data.port;
      setWebProxyScope(publicAccess);
      state.proxyReadState = 'ready';
      showToast(t("settings.proxyChanged", { port: data.port }));
    } catch (error) {
      state.error = t("settings.proxyChangeFailed", { error: errorMessage(error) });
      await fetchWebProxyPort();
    }
  }

  async function setWebProxyPublic(publicAccess: boolean): Promise<void> {
    state.error = "";
    const snapshot = proxySnapshot();
    if (!snapshot) return;
    const { port } = snapshot;
    state.proxyDraft = publicAccess;
    if (publicAccess) {
      const ok = await showModal({
        title: t("settings.allowPublicTitle"),
        message: t("settings.allowPublicMsg"),
        type: "warn",
        confirmText: t("settings.allowPublicConfirm"),
      });
      if (!ok) {
        state.proxyDraft = state.proxyPublic ?? false;
        return;
      }
    }
    if (!snapshot.current()) {
      state.proxyDraft = state.proxyPublic ?? false;
      return;
    }
    state.saving = true;
    ++webProxyReadSeq;
    setWebProxyScope(null);
    try {
      operationSucceeded(await api.changeWebProxyPort(port, publicAccess));
      setWebProxyScope(publicAccess);
      state.proxyReadState = 'ready';
      showToast(publicAccess ? t("settings.publicEnabled") : t("settings.publicDisabled"));
    } catch (error) {
      state.error = t("settings.scopeChangeFailed", { error: errorMessage(error) });
      await fetchWebProxyPort();
    }
  }

  async function resetAuth(password: string): Promise<void> {
    state.authError = "";
    state.saving = true;
    try {
      operationSucceeded(await api.resetAuth(password));
      showToast(t("settings.resetDone"));
    } catch (error) {
      state.authError = t("settings.resetFailed", { error: errorMessage(error) });
    }
  }

  async function pickMirror(value: string): Promise<void> {
    if (mirror.saving || !MIRROR_SPECS.some(item => item.value === value)) return;
    mirror.saving = true;
    mirror.open = false;
    ++mirrorRead;
    try {
      operationSucceeded(await api.setMirror(value));
      mirror.value = value;
      mirror.ready = true;
      await fetchVersionList(true);
      showToast(t("mirror.saved"));
    } catch (error) {
      showToast(t("mirror.saveFailed", { error: errorMessage(error) }));
      await loadMirror();
    } finally { mirror.saving = false; }
  }

  async function loadMirror(): Promise<void> {
    const request = ++mirrorRead;
    try {
      const {data, ok} = await api.getMirror();
      if (request !== mirrorRead) return;
      if (ok && data.success === true && typeof data.mirror === 'string') {
        mirror.value = canonicalMirror(data.mirror);
        mirror.ready = true;
      } else {
        mirror.ready = false;
      }
    } catch { if (request === mirrorRead) mirror.ready = false; }
  }

  return {
    state: shallowReadonly(state),
    changeServicePort: () => runAction(changeServicePort),
    fetchWebProxyPort: () => state.saving ? Promise.resolve() : fetchWebProxyPort(),
    changeWebProxyPort: () => runAction(changeWebProxyPort),
    setWebProxyPublic: (value: boolean) => runAction(() => setWebProxyPublic(value)),
    resetAuth: (password: string) => runAction(() => resetAuth(password)),
    loadMirror,
    mirror,
    get mirrors() { return mirrors.value; },
    toggleMirrorDropdown: () => { mirror.open = !mirror.open; if (mirror.open && !mirror.ready) void loadMirror(); },
    pickMirror,
    currentMirror: () => mirror.ready ? mirror.value : undefined,
    destroy: () => {
      destroyed = true;
      ++portPrecheckSeq;
      ++webProxyReadSeq;
      if (state.proxyReadState === 'loading') state.proxyReadState = 'idle';
      endWait?.();
    },
  };
}

export type SettingsState = ReturnType<typeof createSettingsPanel>["state"];
