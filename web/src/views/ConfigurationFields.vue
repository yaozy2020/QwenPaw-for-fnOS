<script setup lang="ts">
import { computed, useTemplateRef } from 'vue';
import { MxPreferenceGroup } from 'fnos-console-ui/console';
import ResetPasswordDialog from './ResetPasswordDialog.vue';
import ConsoleAddon from './ConsoleAddon.vue';
import type { SettingsState } from '../settingsPanel';
import type { StatusView } from '../statusPanel';
import { localeMode, setLocaleMode, t } from '../i18n';
import { setThemeMode, setUiStyle, themeMode, uiStyle } from '../theme';

const localeOptions = computed(() => [
  { value: 'system', label: t('config.languageSystem') },
  { value: 'zh-CN', label: t('config.languageZh') },
  { value: 'en', label: t('config.languageEn') },
] as const);

const themeOptions = computed(() => [
  { value: 'system', label: t('config.themeSystem') },
  { value: 'light', label: t('config.themeLight') },
  { value: 'dark', label: t('config.themeDark') },
] as const);

const uiStyleOptions = computed(() => [
  { value: 'miuix', label: t('config.uiStyleMiuix') },
  { value: 'fnos', label: t('config.uiStyleFnos') },
] as const);

const props = defineProps<{ state: SettingsState; service: Pick<StatusView, 'servicePort' | 'reachable' | 'auth'> }>();
const emit = defineEmits<{ servicePort: []; proxyPort: []; retryProxy: []; scope: [value: boolean]; reset: [password: string] }>();
const proxyKnown = computed(() => props.state.proxyKnown);
const recovery = useTemplateRef<InstanceType<typeof ResetPasswordDialog>>('recovery');

function changeScope(event: Event) {
  if (event.currentTarget instanceof HTMLInputElement) emit('scope', event.currentTarget.checked);
}
</script>

<template>
  <section class="settings-group">
    <h3>{{ t('config.appearanceSection') }}</h3>
    <MxPreferenceGroup name="locale" :label="t('config.language')" :buttons="{ labelId: 'languageFieldLabel', groupId: 'localeModeGroup' }"
      :options="localeOptions" :active="localeMode" @select="setLocaleMode" />
    <MxPreferenceGroup name="theme" :label="t('config.theme')" :buttons="{ labelId: 'themeFieldLabel', groupId: 'themeModeGroup' }"
      :options="themeOptions" :active="themeMode" @select="setThemeMode" />
    <MxPreferenceGroup name="ui-style" :label="t('config.uiStyle')" :buttons="{ labelId: 'uiStyleFieldLabel', groupId: 'uiStyleGroup' }"
      :options="uiStyleOptions" :active="uiStyle" @select="setUiStyle" />
  </section>
  <section class="settings-group">
    <h3>{{ t('config.networkSection') }}</h3>
    <p v-if="state.error" id="settingsActionError" class="notice notice-danger" role="alert">{{ state.error }}</p>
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
        <button v-else type="button" class="btn-outline btn-xs" :disabled="!proxyKnown || state.saving" :aria-disabled="state.pending" @click="emit('proxyPort')">{{ t('config.changeProxyPort') }}</button>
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
    <p v-if="state.authError" id="authActionError" class="notice notice-danger" role="alert">{{ state.authError }}</p>
    <div class="info-row">
      <span class="info-label">{{ t('config.webLoginAuth') }}</span>
      <span id="valAuthStatus" class="info-val is-muted" :style="{ color: `var(--${service.auth.tone})` }">{{ service.auth.label }}</span>
    </div>
    <div class="info-row">
      <span class="info-label">{{ t('config.adminIdentity') }}</span>
      <span id="valAdminStatus" class="info-val is-muted" :style="{ color: `var(--${service.auth.tone})` }">{{ service.auth.admin }}</span>
    </div>
    <p id="valAuthDesc" class="card-note">{{ service.auth.state === 'protected' && state.entryLogin === false ? t('config.bindEntryHint') : service.auth.description }}</p>
    <template v-if="state.entryLogin === true">
      <div class="info-row" id="entryLoginState">
        <span class="info-label">{{ t('config.desktopEntry') }}</span>
        <span class="info-val is-muted">{{ t('config.desktopEntrySession') }}</span>
      </div>
      <p id="entryLoginDescription" class="card-note">{{ t('config.entryLoginDesc') }}</p>
    </template>
    <div v-if="service.auth.state === 'protected'" class="card-actions">
      <button id="resetAuthBtn" type="button" class="btn-outline btn-sm btn-block" :disabled="state.pending" @click="!state.pending && recovery?.open()">{{ t('config.resetAdminPassword') }}</button>
      <ResetPasswordDialog ref="recovery" :disabled="state.pending" @submit="p => emit('reset', p)" />
    </div>
  </section>
  <ConsoleAddon />
</template>
