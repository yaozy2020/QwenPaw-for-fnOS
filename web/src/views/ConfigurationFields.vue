<script setup lang="ts">
import { computed, useTemplateRef } from 'vue';
import ResetPasswordDialog from './ResetPasswordDialog.vue';
import type { SettingsState } from '../settingsPanel';
import type { StatusView } from '../statusPanel';
import { localeMode, setLocaleMode, t, type LocaleMode, type MessageKey } from '../i18n';
import { setThemeMode, setUiStyle, themeMode, uiStyle, type ThemeMode, type UiStyle } from '../theme';

const localeOptions: readonly { value: LocaleMode; labelKey: MessageKey }[] = [
  { value: 'system', labelKey: 'config.languageSystem' },
  { value: 'zh-CN', labelKey: 'config.languageZh' },
  { value: 'en', labelKey: 'config.languageEn' },
];

const themeOptions: readonly { value: ThemeMode; labelKey: MessageKey }[] = [
  { value: 'system', labelKey: 'config.themeSystem' },
  { value: 'light', labelKey: 'config.themeLight' },
  { value: 'dark', labelKey: 'config.themeDark' },
];

const uiStyleOptions: readonly { value: UiStyle; labelKey: MessageKey }[] = [
  { value: 'miuix', labelKey: 'config.uiStyleMiuix' },
  { value: 'fnos', labelKey: 'config.uiStyleFnos' },
];

const props = defineProps<{ state: SettingsState; service: Pick<StatusView, 'servicePort' | 'reachable' | 'auth'> }>();
const emit = defineEmits<{ servicePort: []; proxyPort: []; retryProxy: []; scope: [value: boolean]; reset: [password: string]; migrate: [] }>();
const proxyKnown = computed(() => props.state.proxyPort !== null && props.state.proxyPublic !== null);
const recovery = useTemplateRef<InstanceType<typeof ResetPasswordDialog>>('recovery');

function changeScope(event: Event) {
  if (event.currentTarget instanceof HTMLInputElement) emit('scope', event.currentTarget.checked);
}
</script>

<template>
  <section class="settings-group">
    <h3>{{ t('config.appearanceSection') }}</h3>
    <div class="info-row">
      <span class="info-label" id="languageFieldLabel">{{ t('config.language') }}</span>
      <div class="log-level-group" id="localeModeGroup" role="group" aria-labelledby="languageFieldLabel">
        <button v-for="option in localeOptions" :key="option.value" type="button" class="btn-outline btn-xs log-level-btn" :data-locale-option="option.value" :aria-pressed="localeMode === option.value" @click="setLocaleMode(option.value)">{{ t(option.labelKey) }}</button>
      </div>
    </div>
    <div class="info-row">
      <span class="info-label" id="themeFieldLabel">{{ t('config.theme') }}</span>
      <div class="log-level-group" id="themeModeGroup" role="group" aria-labelledby="themeFieldLabel">
        <button v-for="option in themeOptions" :key="option.value" type="button" class="btn-outline btn-xs log-level-btn" :data-theme-option="option.value" :aria-pressed="themeMode === option.value" @click="setThemeMode(option.value)">{{ t(option.labelKey) }}</button>
      </div>
    </div>
    <div class="info-row">
      <span class="info-label" id="uiStyleFieldLabel">{{ t('config.uiStyle') }}</span>
      <div class="log-level-group" id="uiStyleGroup" role="group" aria-labelledby="uiStyleFieldLabel">
        <button v-for="option in uiStyleOptions" :key="option.value" type="button" class="btn-outline btn-xs log-level-btn" :data-ui-style-option="option.value" :aria-pressed="uiStyle === option.value" @click="setUiStyle(option.value)">{{ t(option.labelKey) }}</button>
      </div>
    </div>
  </section>
  <section class="settings-group">
    <h3>{{ t('config.networkSection') }}</h3>
    <div class="info-row">
      <span class="info-label">{{ state.portSeconds === null ? t('config.servicePort') : t('settings.portApplying', { seconds: state.portSeconds }) }}</span>
      <div class="row-inline">
        <span id="valPort" class="info-val">{{ service.servicePort === '0' ? t('config.autoAssign') : service.servicePort }}</span>
        <button id="btnChangeServicePort" type="button" class="btn-outline btn-xs" :disabled="!service.reachable || state.saving" :aria-disabled="state.pending || !service.reachable" :title="service.reachable ? '' : t('config.portNotSyncedTitle')" @click="emit('servicePort')">{{ t('config.changePort') }}</button>
      </div>
    </div>
    <div class="info-row">
      <span class="info-label">{{ t('config.proxyPort') }}</span>
      <div class="row-inline">
        <span id="valWebProxyPort" class="info-val" role="status">{{ state.proxyReadState === 'loading' ? t('config.proxyLoading') : state.proxyPort ?? t(state.proxyReadState === 'error' ? 'config.proxyReadFailed' : 'config.proxyUnknown') }}</span>
        <button v-if="state.proxyReadState !== 'ready'" id="retryWebProxyPort" type="button" class="btn-outline btn-xs" :disabled="state.proxyReadState === 'loading' || state.pending" @click="emit('retryProxy')">{{ t('config.retryProxy') }}</button>
        <button type="button" class="btn-outline btn-xs" :disabled="state.saving" :aria-disabled="state.pending" @click="emit('proxyPort')">{{ t('config.changeProxyPort') }}</button>
      </div>
    </div>
    <p v-if="state.proxyReadState === 'error'" id="proxyReadError" class="card-note" role="status">{{ t('config.proxyUnknownTitle') }}</p>
    <div class="info-row">
      <span class="info-label">{{ t('config.externalLogin') }}</span>
      <div class="row-inline">
        <span id="proxyPasswordState" class="info-val">{{ t('config.proxyPasswordNative') }}</span>
      </div>
    </div>
    <label class="toggle-row">
      <input id="webProxyPublic" type="checkbox" aria-describedby="proxyProtocolHint" :disabled="!proxyKnown || state.saving" :aria-disabled="state.pending || !proxyKnown" :title="proxyKnown ? '' : t('config.proxyUnknownTitle')" :indeterminate.prop="!proxyKnown" :checked="state.proxyDraft" @click="state.pending && $event.preventDefault()" @change="changeScope" />
      <span>{{ t('config.allowExternalProxy') }}</span>
    </label>
    <p id="proxyProtocolHint" class="card-note">{{ t('config.proxyProtocolHint') }}</p>
  </section>
  <section class="settings-group">
    <h3>{{ t('config.authSection') }}</h3>
    <div class="info-row">
      <span class="info-label">{{ t('config.webLoginAuth') }}</span>
      <span id="valAuthStatus" class="info-val is-muted" :style="{ color: `var(--${service.auth.tone})` }">{{ service.auth.label }}</span>
    </div>
    <div class="info-row">
      <span class="info-label">{{ t('config.adminIdentity') }}</span>
      <span id="valAdminStatus" class="info-val is-muted" :style="{ color: `var(--${service.auth.tone})` }">{{ service.auth.admin }}</span>
    </div>
    <p id="valAuthDesc" class="card-note">{{ service.auth.description }}</p>
    <template v-if="state.entryLogin === true">
      <div class="info-row" id="entryLoginState">
        <span class="info-label">{{ t('config.desktopEntry') }}</span>
        <span class="info-val is-muted">{{ t('config.desktopEntrySession') }}</span>
      </div>
      <p id="entryLoginDescription" class="card-note">{{ t('config.entryLoginDesc') }}</p>
    </template>
    <div class="card-actions">
      <button v-if="state.entryLogin !== true" type="button" class="btn-outline btn-sm btn-block" :disabled="state.entryLogin !== false || state.saving" :aria-disabled="state.pending" @click="emit('migrate')">{{ t('config.migrateEntry') }}</button>
      <button id="resetAuthBtn" type="button" class="btn-outline btn-sm btn-block" :disabled="state.pending" @click="!state.pending && recovery?.open()">{{ t('config.resetAdminPassword') }}</button>
      <ResetPasswordDialog ref="recovery" :disabled="state.pending" @submit="p => emit('reset', p)" />
    </div>
  </section>
</template>
