<script setup lang="ts">
import StatusCard from "./StatusCard.vue";
import { computed, ref } from "vue";
import { usePanel } from "../panelContext";
import { t } from "../i18n";
const panel = usePanel();
const status = panel.status.view;
const usable = computed(() => !!status.data?.installed && status.reachable && !status.recovery);
const target = computed(() => panel.versions.selectedVersion());
const refreshing = ref(false);
async function refreshDashboard() {
  if (refreshing.value) return;
  refreshing.value = true;
  try { await panel.status.refresh(); }
  finally { refreshing.value = false; }
}
</script>

<template>
  <section class="card" id="overview" tabindex="-1" data-mobile-panel="overview" :hidden="panel.navigation.hides('overview')" aria-labelledby="overviewTitle">
    <div class="card-title">
      <h2 class="card-title-left" id="overviewTitle">
        <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" aria-hidden="true">
          <polyline points="22 12 18 12 15 21 9 3 6 12 2 12"/>
        </svg>
        QwenPaw
      </h2>
      <div class="overview-tools">
        <span class="card-meta" id="statusCheckedAt" :aria-live="panel.service.view.pending ? 'polite' : 'off'">{{ panel.service.view.pending || status.checked }}</span>
        <button type="button" class="btn-outline btn-xs icon-button" id="refreshDashboardBtn" :disabled="refreshing" :aria-busy="refreshing || undefined" @click="refreshDashboard" :title="t('overview.refreshTitle')" :aria-label="t('overview.refreshTitle')">
          <svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="2" aria-hidden="true">
            <path d="M23 4v6h-6M1 20v-6h6"/>
            <path d="M3.51 9a9 9 0 0114.85-3.36L23 10M1 14l4.64 4.36A9 9 0 0020.49 15"/>
          </svg>
        </button>
      </div>
    </div>
    <div class="card-body" :class="{ 'first-use': status.needsInstaller }">
      <div id="statusCardMount">
        <StatusCard :data="status.data" :uptime="status.uptime" :cpu="status.cpu" :memKB="status.memKB" />
      </div>
      <details class="service-details" :hidden="!status.data?.installed && !status.data?.degraded">
        <summary>{{ t('overview.detailsAria') }}</summary>
        <dl class="overview-details">
          <div><dt>{{ t('overview.currentVersion') }}</dt><dd id="overviewVersion">{{ status.reachable ? status.version : '—' }}</dd></div>
          <div><dt>{{ t('overview.servicePort') }}</dt><dd id="overviewPort">{{ status.reachable ? (status.servicePort === '0' ? t('config.autoAssign') : status.servicePort) : '—' }}</dd></div>
          <div><dt>{{ t('overview.authStatus') }}</dt><dd id="overviewAuth">{{ status.reachable ? status.auth.label : '—' }}</dd></div>
        </dl>
      </details>
    </div>
    <div class="overview-installer" id="overviewInstaller" :hidden="!status.needsInstaller">
      <div class="installer-summary">
        <div>
          <span>{{ t('overview.targetVersion') }}</span>
          <strong id="overviewInstallVersion">{{ target ? `v${target}${panel.versions.isAdapted() ? ` · ${panel.versions.patchLabel(target)}` : ''}` : t('overview.selectVersion') }}</strong>
        </div>
      </div>
      <div class="installer-actions">
        <a class="btn btn-outline" id="overviewGoInstall" href="#version">{{ t('overview.goInstall') }}</a>
      </div>
      <p class="card-note">{{ t('overview.changeTargetNote') }}</p>
    </div>
    <button type="button" id="overviewRunningInstall" class="btn-outline" :hidden="!status.busyInstall || panel.progress.view.open" aria-haspopup="dialog" @click="panel.progress.attachRunning()">{{ t('overview.runningInstall') }}</button>
    <div class="card-actions service-actions" :hidden="!usable">
      <a v-if="status.data?.installed && status.data?.running && status.data.startup !== 'starting' && status.reachable" class="btn-primary btn-sm overview-web-cta" href="/app/qwenpaw/web/" @click="panel.openConsole">{{ t('overview.openChat') }}</a>
      <button class="btn-primary btn-sm" id="btnStartService" :disabled="!!panel.service.view.pending" @click="panel.service.control('start')" :hidden="!!status.data?.running">
        <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M6 4v16l14-8z"/></svg>{{ t('overview.startService') }}
      </button>
      <button class="btn-outline btn-sm" id="btnRestartService" :disabled="!!panel.service.view.pending" @click="panel.service.control('restart')" :hidden="!status.data?.running">
        <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M3 4v6h6M3.5 10a9 9 0 1 1 .8 6"/></svg>{{ t('overview.restartService') }}
      </button>
      <button class="btn-danger-ghost btn-sm" id="btnStopService" :disabled="!!panel.service.view.pending" @click="panel.service.control('stop')" :hidden="!status.data?.running">
        <svg viewBox="0 0 24 24" aria-hidden="true"><rect x="5" y="5" width="14" height="14" rx="2"/></svg>{{ t('overview.stopService') }}
      </button>
    </div>
    <div class="overview-guide" id="overviewGuide" :hidden="!status.needsInstaller">
      <h3>{{ t('overview.firstUse') }}</h3>
      <ol>
        <li>{{ t('overview.guideStep1') }}</li>
        <li>{{ t('overview.guideStep2') }}</li>
        <li>{{ t('overview.guideStep3') }}</li>
      </ol>
    </div>
  </section>
</template>
