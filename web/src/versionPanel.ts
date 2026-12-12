import type { ApiClient, VersionItem } from "./api";
import { shallowReactive } from "vue";
import { t } from "./i18n.ts";

export type InstallActionKind = "install" | "reinstall" | "downgrade" | "upgrade";

interface VersionPanelOptions {
  api: Pick<ApiClient, "versionList">;
  showToast(message: string): void;
  currentVersion(): string;
}

const emptyText = () => "";

function parseVersionForCompare(value: string): number[] {
  if (!value) return [0, 0, 0, 0, 0, 0, 0, 0, 0];
  const clean = value.replace(/^v/, "").trim();
  const match = clean.match(/^(\d+)\.(\d+)(?:\.(\d+))?(.*)$/);
  if (!match) return [0, 0, 0, 0, 0, 0, 0, 0, 0];
  const major = Number.parseInt(match[1], 10);
  const minor = Number.parseInt(match[2], 10);
  const patch = Number.parseInt(match[3] || "0", 10);
  const originalSuffix = match[4] || "";
  let suffix = originalSuffix.replace(/^[._-]/, "").toLowerCase();
  let stage = 4;
  let num = 0;
  let post: number | null = null;
  let dev: number | null = null;
  let hasPre = false;
  const pre = suffix.match(/^(alpha|beta|pre|rc|a|b|c)(\d*)/);
  if (pre) {
    stage = ({ alpha: 1, a: 1, beta: 2, b: 2, pre: 3, rc: 3, c: 3 } as Record<string, number>)[pre[1]];
    num = Number.parseInt(pre[2] || "0", 10);
    hasPre = true;
    suffix = suffix.slice(pre[0].length).replace(/^[._-]/, "");
  }
  const postMatch = suffix.match(/^post(\d*)/);
  if (postMatch) {
    post = Number.parseInt(postMatch[1] || "0", 10);
    suffix = suffix.slice(postMatch[0].length).replace(/^[._-]/, "");
  }
  const devMatch = suffix.match(/^dev(\d*)/);
  if (devMatch) {
    dev = Number.parseInt(devMatch[1] || "0", 10);
    suffix = suffix.slice(devMatch[0].length);
    if (!hasPre && post === null) stage = 0;
  }
  if (suffix) {
    stage = 0;
    num = Number.parseInt(originalSuffix.replace(/\D/g, "") || "0", 10);
    post = null;
    dev = null;
  }
  return [major, minor, patch, stage, num, post === null ? 0 : 1, post ?? 0, dev === null ? 1 : 0, dev ?? 0];
}

export function compareVersion(v1: string, v2: string): number {
  const left = parseVersionForCompare(v1);
  const right = parseVersionForCompare(v2);
  for (let index = 0; index < left.length; index++) {
    if (left[index] > right[index]) return 1;
    if (left[index] < right[index]) return -1;
  }
  return 0;
}

export function createVersionPanel({ api, showToast, currentVersion }: VersionPanelOptions) {
  const raw = shallowReactive({
    list: [] as VersionItem[], backup: false, manual: false, selected: '', recommended: '', adapted: [] as string[],
    errorText: emptyText as () => string, fresh: false, loading: false, actionsFor: '',
  });
  const view = {
    get list() { return raw.list; },
    get backup() { return raw.backup; },
    set backup(value: boolean) { raw.backup = value; },
    get selected() { return raw.selected; },
    get recommended() { return raw.recommended; },
    get adapted() { return raw.adapted; },
    get current() { return currentVersion(); },
    get error() { return raw.errorText(); },
    get fresh() { return raw.fresh; },
    get loading() { return raw.loading; },
  };
  let listRequest = 0;

  function currentInstallActionKind(): InstallActionKind {
    const current = currentVersion();
    const { selected, actionsFor, list } = raw;
    if (!current) return "install";
    const action = current === actionsFor ? list.find(item => item.version === selected)?.action : undefined;
    if (selected && (action === "reinstall" || current.replace(/^v/i, "").trim() === selected.replace(/^v/i, "").trim())) {
      return "reinstall";
    }
    const downgrade = action ? action === "downgrade" : compareVersion(current, selected) > 0;
    return downgrade ? "downgrade" : "upgrade";
  }

  function pickVersion(version: string): void {
    if (!raw.fresh || !raw.list.some(item => item.version === version)) return;
    raw.manual = true;
    raw.selected = version;
  }

  function showVersionSourceError(detail = ""): false {
    const hasPrevious = raw.list.length > 0;
    raw.errorText = () => [t("version.sourceUnavailable"), detail, hasPrevious ? t("version.staleWarning") : ''].filter(Boolean).join(' ');
    showToast(t("version.sourceUnavailable"));
    return false;
  }

  async function fetchVersionList(sourceChanged = false): Promise<boolean> {
    const request = ++listRequest;
    const currentAtRequest = currentVersion();
    if (sourceChanged) Object.assign(raw, { list: [], manual: false, selected: '', recommended: '', adapted: [], errorText: emptyText });
    raw.fresh = false;
    raw.loading = true;
    const manual = raw.manual ? raw.selected : '';
    try {
      const result = await api.versionList();
      if (request !== listRequest) return false;
      const { data } = result;
      if (result.ok && data.success && Array.isArray(data.versions)) {
        raw.list = data.versions;
        raw.actionsFor = data.versions.find(item => item.action === 'reinstall')?.version || currentAtRequest;
        const listed = (value?: string | null) => raw.list.find(v => v.version === value)?.version || "";
        const suggested = raw.list.find(item => item.version === data.recommended_version);
        raw.recommended = suggested && !suggested.is_beta && /^\d+\.\d+\.\d+(?:\.post\d+)?$/.test(suggested.version)
          ? suggested.version : '';
        const adapted = data.adapted_versions ?? [data.adapted_version ?? data.recommended_version];
        raw.adapted = adapted.map(listed).filter(Boolean);
        raw.manual = !!listed(manual);
        raw.selected = raw.manual ? manual : raw.recommended;
        raw.errorText = raw.recommended || raw.adapted.length
          ? emptyText
          : raw.list.length
            ? () => t("version.noRecommended")
            : () => t("version.emptyList");
        raw.fresh = true;
        return true;
      }
      return showVersionSourceError(data.message || `HTTP ${result.status}`);
    } catch (error) {
      if (request !== listRequest) return false;
      console.warn("fetchVersionList err:", error);
      return showVersionSourceError((error as Error).message);
    } finally { if (request === listRequest) raw.loading = false; }
  }

  async function checkOnlineVersions(): Promise<void> {
    showToast(t("version.checkingToast"));
    if (await fetchVersionList()) {
      showToast(t("version.listedToast", { count: raw.list.length }));
    }
  }

  return {
    view, fetchVersionList, checkOnlineVersions, pickVersion, currentInstallActionKind,
    selectedVersion: () => raw.fresh ? raw.selected : '',
    isAdapted: () => !!raw.selected && raw.adapted.includes(raw.selected),
    patchLabel: (version: string) => {
      if (!raw.adapted.includes(version)) return '';
      const item = raw.list.find(candidate => candidate.version === version);
      return item?.is_beta ? t('overview.previewPatch') : t('overview.bundledPatch');
    },
    hasVersion: (value: string) => raw.fresh && raw.list.some(item => item.version === value),
    currentRunningVersion: currentVersion,
  };
}
