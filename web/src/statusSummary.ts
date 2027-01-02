import { currentLocale, t } from './i18n';
import type { StatusData } from './statusStore';

export type StatusState = 'connecting' | 'degraded' | 'uninstalled' | 'running' | 'stopped';

export const statusTone = {
  running: 'success', stopped: 'danger', degraded: 'warning', uninstalled: 'neutral', connecting: 'neutral',
} as const satisfies Record<StatusState, string>;

export interface StatusSummary {
  state: StatusState;
  title: string;
  description: string;
}

export function isRunning(data: StatusData | null): boolean {
  return !!data?.running && data.installed !== false && !data.degraded;
}

export function statusSummary(data: StatusData | null): StatusSummary {
  if (!data) return { state: 'connecting', title: t('overview.connecting'), description: t('overview.connectingDesc') };
  if (data.degraded) {
    const detail = data.degradedDetail ? (currentLocale.value === 'en' ? ` (${data.degradedDetail})` : `（${data.degradedDetail}）`) : '';
    return { state: 'degraded', title: t('status.unreachable'), description: t('status.desc.unreachable', { detail }) };
  }
  if (data.recoveryReason) return { state: 'degraded', title: t('status.recovery'), description: t('status.desc.recovery', { reason: data.recoveryReason }) };
  if (data.installed === false) {
    return data.installing
      ? { state: 'connecting', title: t('status.installing'), description: t('status.desc.installing') }
      : { state: 'uninstalled', title: t('status.uninstalled'), description: t('status.desc.uninstalled') };
  }
  const running = isRunning(data);
  if (running && data.startup === 'starting') return { state: 'connecting', title: t('status.starting'), description: t('status.desc.starting') };
  if (running && data.startup === 'unconfirmed') return { state: 'degraded', title: t('status.unconfirmed'), description: t('status.desc.unconfirmed') };
  return running
    ? { state: 'running', title: t('status.running'), description: t('status.desc.running') }
    : { state: 'stopped', title: t('status.stopped'), description: data.autostartPaused ? t('status.desc.paused') : t('status.desc.stopped') };
}
