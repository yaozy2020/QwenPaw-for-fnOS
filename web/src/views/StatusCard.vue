<script setup lang="ts">
import { computed } from 'vue';
import { formatMem, type StatusData } from '../statusStore';
import { MxBadge } from 'fnos-console-ui';
import { isRunning, statusSummary, statusTone } from '../statusSummary';
import { t } from '../i18n';

const props = defineProps<{ data: StatusData | null; uptime: string; cpu: number | null; memKB: number | null }>();
const running = computed(() => isRunning(props.data));
const summary = computed(() => statusSummary(props.data));
</script>

<template>
  <div class="status-summary" aria-live="polite">
    <div class="status-head" :data-state="summary.state">
      <MxBadge :tone="statusTone[summary.state]"><template #dot /><span class="status-text">{{ summary.title }}</span></MxBadge>
    </div>
    <p class="status-description">{{ summary.description }}</p>
    <a v-if="!data?.degraded && (summary.state === 'degraded' || data?.autostartPaused)" href="#logs">{{ t('status.viewLogs') }}</a>
  </div>
  <dl v-show="!data || running" class="stat-grid" :aria-label="t('overview.metricsAria')">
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
