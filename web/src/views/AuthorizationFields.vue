<script setup lang="ts">
import type { AuthorizedDirsState } from '../authorizedDirsPanel';
import { t } from '../i18n';
defineProps<{ state: AuthorizedDirsState; backupAvailable: boolean }>();
const emit = defineEmits<{ refresh: []; add: []; bindAvailable: [path: string]; open: [path: string]; reauthorize: [path: string]; remove: [path: string]; backup: [] }>();
</script>

<template>
  <div id="authorized-dirs">
    <div class="info-row">
      <span id="authorizedDirsTitle" class="info-label">{{ t('authz.workspaceDirs') }}</span>
      <div class="row-inline">
        <button id="refreshAuthorizedDirsBtn" type="button" class="btn-outline btn-xs" :disabled="state.busy || !!state.blockedReason" @click="emit('refresh')">{{ t('authz.refresh') }}</button>
        <button id="addAuthorizedDirBtn" type="button" class="btn-primary btn-xs" :disabled="!state.canAdd" @click="emit('add')">{{ t('authz.addDir') }}</button>
      </div>
    </div>
    <p v-if="!state.blockedReason" class="section-subtitle">{{ t('authz.subtitle') }}</p>
    <p id="authorizedDirsStatus" class="card-note" role="status" aria-live="polite" :data-error="state.error">{{ state.blockedReason || state.message }}</p>
    <div v-if="!state.blockedReason" id="authorizedDirsList" aria-live="polite">
      <span v-if="state.entries === null && !state.error && !state.message" class="log-empty" role="status">{{ t('authz.loading') }}</span>
      <span v-else-if="state.entries?.length === 0" class="log-empty">{{ t('authz.empty') }}</span>
      <div v-for="entry in state.entries" :key="entry.path" class="info-row">
        <span class="authorized-dir-value" :title="entry.path">{{ entry.label ? `${entry.label} · ${entry.path}` : entry.path }}</span>
        <div class="authorized-dir-actions">
          <button v-if="state.canOpen" type="button" class="btn-outline btn-xs" :disabled="state.busy" @click="emit('open', entry.path)">{{ t('authz.openDir') }}</button>
          <button type="button" class="btn-outline btn-xs" :disabled="state.busy" @click="emit('reauthorize', entry.path)">{{ t('authz.reauthorize') }}</button>
          <button type="button" class="btn-danger-ghost btn-xs" :disabled="state.busy && state.confirmingRemove !== entry.path" :aria-disabled="state.busy" @click="emit('remove', entry.path)">{{ t('authz.removeBind') }}</button>
        </div>
      </div>
    </div>
    <div v-if="!state.blockedReason && state.available.length" id="availableDirsList">
      <div class="section-label">{{ t('authz.available') }}</div>
      <div v-for="path in state.available" :key="path" class="info-row">
        <span class="authorized-dir-value" :title="path">{{ path }}</span>
        <div class="authorized-dir-actions">
          <button type="button" class="btn-primary btn-xs" :disabled="!state.canAdd" @click="emit('bindAvailable', path)">{{ t('authz.bindAvailable') }}</button>
        </div>
      </div>
    </div>
    <div v-if="!state.blockedReason && state.startup.length" id="startupDirsList">
      <div class="section-label">{{ t('authz.startup') }}</div>
      <p class="card-note">{{ t(state.confirmStartup ? 'authz.startupHint' : 'authz.startupBlocked') }}</p>
      <div v-for="path in state.startup" :key="path" class="info-row">
        <span class="authorized-dir-value" :title="path">{{ path }}</span>
        <div v-if="state.confirmStartup" class="authorized-dir-actions">
          <button type="button" class="btn-primary btn-xs" :disabled="!state.canAdd" @click="emit('bindAvailable', path)">{{ t('authz.confirmStartup') }}</button>
        </div>
      </div>
    </div>
    <p v-if="!state.blockedReason && state.grantIssue" class="card-note">{{ state.grantIssue }}</p>
    <p v-else-if="!state.blockedReason && state.grantsUnavailable" class="card-note">{{ t('authz.grantsUnavailable') }}</p>
  </div>
  <div class="section-label">{{ t('authz.backupSection') }}</div>
  <div class="info-row">
    <div>
      <span class="info-label">{{ t('authz.backupTitle') }}</span>
      <p class="card-note">{{ t('authz.backupDesc') }}</p>
    </div>
    <button id="openBackupBtn" type="button" class="btn-outline btn-xs" :disabled="!backupAvailable" :title="backupAvailable ? t('authz.openBackupReadyTitle') : t('authz.openBackupDisabledTitle')" @click="emit('backup')">{{ t('authz.openBackup') }}</button>
  </div>
  <details class="card-note">
    <summary>{{ t('authz.offlineRecoverySummary') }}</summary>
    <p>{{ t('authz.offlineRecoveryP1') }}<code>preinstall-data.tar</code>{{ t('authz.offlineRecoveryP1End') }}</p>
    <p>{{ t('authz.offlineRecoveryP2a') }}<code>.qwenpaw</code>{{ t('authz.offlineRecoveryP2b') }}<code>.qwenpaw.secret</code>{{ t('authz.offlineRecoveryP2c') }}</p>
    <p>{{ t('authz.offlineRecoveryP3') }}</p>
  </details>
</template>
