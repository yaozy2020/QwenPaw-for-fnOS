<script setup lang="ts">
import { computed } from 'vue';
import { formatMem, type StatusData } from '../statusStore';
import { currentLocale, t } from '../i18n';

const props = defineProps<{ data: StatusData | null; uptime: string; cpu: number | null; memKB: number | null }>();
const running = computed(() => props.data?.running && props.data.installed !== false && !props.data.degraded);
const summary = computed(() => {
  const data = props.data;
  if (!data) return { state: 'connecting', title: t('overview.connecting'), description: t('overview.connectingDesc') };
  if (data.degraded) {
    const detail = data.degradedDetail ? (currentLocale.value === 'en' ? ` (${data.degradedDetail})` : `（${data.degradedDetail}）`) : '';
    return { state: 'degraded', title: t('status.unreachable'), description: t('status.desc.unreachable', { detail }) };
  }
  if (data.recoveryReason) return { state: 'degraded', title: t('status.recovery'), description: t('status.desc.recovery', { reason: data.recoveryReason }) };
  if (data.installed === false) return { state: 'uninstalled', title: t('status.uninstalled'), description: t('status.desc.uninstalled') };
  if (running.value && data.startup === 'starting') return { state: 'connecting', title: t('status.starting'), description: t('status.desc.starting') };
  if (running.value && data.startup === 'unconfirmed') return { state: 'degraded', title: t('status.unconfirmed'), description: t('status.desc.unconfirmed') };
  return running.value
    ? { state: 'running', title: t('status.running'), description: t('status.desc.running') }
    : { state: 'stopped', title: t('status.stopped'), description: data.autostartPaused ? t('status.desc.paused') : t('status.desc.stopped') };
});
</script>

<template>
  <div class="status-summary" aria-live="polite">
    <div class="status-head" :data-state="summary.state"><span class="status-dot" aria-hidden="true"></span><span class="status-text">{{ summary.title }}</span></div>
    <p class="status-description">{{ summary.description }}</p>
    <a v-if="data?.recoveryReason && !data.degraded" href="#logs">{{ t('status.viewLogs') }}</a>
  </div>
  <dl v-show="summary.state !== 'uninstalled'" class="stat-grid" :aria-label="t('overview.metricsAria')">
    <div class="stat">
      <dt class="stat-label">
        <svg viewBox="0 0 24 24" aria-hidden="true"><rect x="5" y="5" width="14" height="14" rx="3"/><path d="M9 9h6v6H9zM9 2v3m6-3v3M9 19v3m6-3v3M2 9h3m-3 6h3M19 9h3m-3 6h3"/></svg>
        {{ t('overview.cpu') }}
      </dt>
      <dd class="stat-value">{{ running && typeof cpu === 'number' ? `${cpu.toFixed(1)}%` : '—' }}</dd>
    </div>
    <div class="stat">
      <dt class="stat-label">
        <svg viewBox="0 0 24 24" aria-hidden="true"><rect x="2" y="5" width="20" height="12" rx="2"/><path d="M6 9v4m4-4v4m4-4v4m4-4v4M6 17v3m4-3v3m4-3v3m4-3v3"/></svg>
        {{ t('overview.memory') }}
      </dt>
      <dd class="stat-value">{{ running ? formatMem(memKB) : '—' }}</dd>
    </div>
    <div class="stat">
      <dt class="stat-label">
        <svg viewBox="0 0 24 24" aria-hidden="true"><rect x="2" y="4" width="20" height="16" rx="3"/><path d="m6 9 3 3-3 3m6 0h5"/></svg>
        {{ t('overview.pid') }}
      </dt>
      <dd class="stat-value" id="overviewPid">{{ running ? data?.pid : '—' }}</dd>
    </div>
    <div class="stat">
      <dt class="stat-label">
        <svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="12" cy="12" r="9"/><path d="M12 7v5l3 2"/></svg>
        {{ t('overview.uptime') }}
      </dt>
      <dd class="stat-value" id="statusUptime" :title="running && uptime ? t('overview.uptimePrefix', { uptime }) : undefined">{{ running && uptime ? uptime : '—' }}</dd>
    </div>
  </dl>
</template>
