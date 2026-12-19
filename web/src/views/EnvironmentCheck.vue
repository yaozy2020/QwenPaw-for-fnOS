<script setup lang="ts">
import { ref } from 'vue';
import type { EnvironmentReport } from '../api';
import { t } from '../i18n';
import { usePanel } from '../panelContext';

const panel = usePanel();
const report = ref<EnvironmentReport>();
const checking = ref(false);
const failed = ref(false);
const labels: Record<string, string> = {
  python3: 'Python', node: 'Node.js', git: 'Git', go: 'Go', rustc: 'Rust', java: 'Java', php: 'PHP',
};

async function check() {
  if (checking.value || panel.status.view.busyInstall) return;
  checking.value = true;
  failed.value = false;
  report.value = undefined;
  try {
    const { ok, data } = await panel.checkEnvironment();
    if (ok && Array.isArray(data?.tools)) report.value = data;
    else failed.value = true;
  } catch {
    failed.value = true;
  } finally {
    checking.value = false;
  }
}

function onToggle(event: Event) {
  if ((event.currentTarget as HTMLDetailsElement).open) void check();
}
</script>

<template>
  <details class="environment" @toggle="onToggle">
    <summary>{{ t('env.title') }}</summary>
    <div class="env-body" :aria-busy="checking">
      <div class="env-header">
        <span class="card-note">{{ t('env.note') }}</span>
        <button class="btn-outline btn-xs" type="button" :disabled="checking || panel.status.view.busyInstall" @click="check">
          {{ t(checking ? 'env.checking' : 'env.refresh') }}
        </button>
      </div>
      <p v-if="panel.status.view.busyInstall" class="card-note" role="status">{{ t('env.busy') }}</p>
      <p v-else-if="failed" class="card-note" role="status">{{ t('env.retry') }}</p>
      <template v-else-if="report">
        <p v-if="!report.venv" class="card-note">{{ t('env.noVenv') }}</p>
        <dl>
          <div v-for="tool in report.tools" :key="tool.name" class="env-row">
            <dt>{{ labels[tool.name] || tool.name }} <small v-if="tool.version">{{ tool.version }}</small></dt>
            <dd>{{ tool.source ? t(`env.${tool.source}`) : '—' }}</dd>
            <dd :class="{ available: tool.status === 'ready' }">{{ t(`env.${tool.status}`) }}</dd>
          </div>
        </dl>
      </template>
    </div>
  </details>
</template>

<style scoped>
.environment { min-width: 0; font-size: var(--fs-footnote1); }
summary { cursor: pointer; color: var(--text-sub); font-weight: 600; padding-block: 4px; }
summary::marker { color: var(--text-muted); }
.env-body { display: grid; gap: var(--sp-2); padding-top: var(--sp-2); }
.env-header { display: flex; gap: var(--sp-3); align-items: center; }
.env-header button { flex-shrink: 0; }
dl, dd { margin: 0; }
.env-row { display: grid; grid-template-columns: 1.5fr 1fr 1fr; align-items: center; gap: var(--sp-2); padding-block: 8px; border-top: 1px solid var(--divider); overflow-wrap: anywhere; }
dt { font-weight: 600; }
small { display: inline-block; font: var(--fs-caption) var(--mono); color: var(--text-muted); }
dd { color: var(--text-muted); font-size: var(--fs-caption); }
dd:last-child { text-align: end; }
.available { color: var(--success); }
</style>
