<script setup lang="ts">
import { computed, ref, useTemplateRef, watch } from 'vue';
import type { ConsoleAddon, Frontend } from '../api';
import { t, type MessageKey } from '../i18n';
import { usePanel } from '../panelContext';

const panel = usePanel();
const details = useTemplateRef<HTMLDetailsElement>('details');
const status = ref<ConsoleAddon>();
const choice = ref<Frontend>('official');
const busy = ref(false);
const message = ref<MessageKey>();
const locked = computed(() => busy.value || panel.settings.state.pending || panel.status.view.busyInstall);
const visible = computed(() => !panel.navigation.hides('configuration'));
const canSave = computed(() => {
  const s = status.value;
  return s && !locked.value && (choice.value !== s.selection || s.reason === 'invalid' || s.reason === 'legacy')
    && (choice.value === 'official' || !s.unavailable);
});
const labels = { official: 'addon.official', 'dsh-web': 'addon.builtin', stopped: 'addon.stopped', unknown: 'addon.unconfirmed' } as const;
let generation = 0;

function refresh() {
  generation++;
  status.value = undefined;
  message.value = undefined;
  if (!busy.value && visible.value && details.value?.open) void request(false);
}
watch(visible, refresh);

async function request(save: boolean) {
  if (busy.value || !visible.value || !details.value?.open || (save && !canSave.value)) return;
  const id = generation;
  busy.value = true;
  try {
    const result = save && status.value
      ? await panel.changeConsoleAddon({ selection: choice.value, revision: status.value.revision })
      : await panel.consoleAddon();
    if (generation !== id) return;
    const data = result.data;
    if (!result.ok || !data?.success || !data.revision || !['official', 'dsh-web'].includes(data.selection)) {
      status.value = undefined;
      message.value = save ? 'addon.changeFailed' : 'addon.failed';
      return;
    }
    status.value = data;
    choice.value = data.selection;
    message.value = save ? 'addon.saved' : undefined;
  } catch {
    status.value = undefined;
    message.value = save ? 'addon.unknown' : 'addon.failed';
  } finally {
    busy.value = false;
    if (generation !== id) refresh();
  }
}
</script>

<template>
  <details id="consoleAddon" ref="details" class="settings-group" @toggle="refresh">
    <summary>{{ t('addon.title') }}</summary>
    <form method="post" @submit.prevent="request(true)">
      <template v-if="status">
        <div v-for="field in (['current', 'selected', 'next'] as const)" :key="field" class="info-row">
          <span class="info-label">{{ t(`addon.${field}`) }}</span>
          <span class="info-val">{{ t(labels[field === 'selected' ? status.selection : status[field]]) }}</span>
        </div>
        <p v-if="status.pending_restart" class="card-note">{{ t('addon.restart') }}</p>
        <p v-if="status.reason" class="card-note">{{ t(`addon.${status.reason}`) }}</p>
        <p v-if="status.unavailable && status.unavailable !== status.reason" class="card-note">{{ t(`addon.${status.unavailable}`) }}</p>
        <p v-if="status.official_missing" class="card-note">{{ t('addon.repair') }}</p>
        <fieldset :disabled="locked" @change="message = undefined">
          <legend>{{ t('addon.choose') }}</legend>
          <label for="consoleOfficial"><input id="consoleOfficial" v-model="choice" type="radio" name="frontend" value="official" />{{ t('addon.official') }}</label>
          <label for="consoleBuiltin"><input id="consoleBuiltin" v-model="choice" type="radio" name="frontend" value="dsh-web" :disabled="!!status.unavailable" />{{ t('addon.builtin') }} {{ status.version }}</label>
        </fieldset>
      </template>
      <p class="card-note" role="status">{{ t(busy ? 'addon.pending' : message || 'addon.note') }}</p>
      <div class="addon-actions">
        <button type="button" class="btn-outline btn-sm" :disabled="busy" @click="refresh">{{ t('authz.refresh') }}</button>
        <button v-if="status" type="submit" class="btn-primary btn-sm" :disabled="!canSave">{{ t('addon.save') }}</button>
      </div>
    </form>
  </details>
</template>

<style scoped>
summary { cursor: pointer; color: var(--text-sub); font-weight: 600; padding-block: 14px; font-size: var(--fs-footnote1); }
summary::marker { color: var(--text-muted); }
fieldset { border: 0; padding: 0; min-inline-size: 0; margin: var(--sp-3) 0 0; }
legend { color: var(--text-sub); font-size: var(--fs-footnote1); font-weight: 600; padding: 0; }
label, .addon-actions { display: flex; gap: var(--sp-2); align-items: center; }
label, #consoleAddon button { min-height: 48px; cursor: pointer; }
#consoleAddon :is(.info-label, .info-val, button) { font-weight: 600; }
label:has(:disabled) { color: var(--text-muted); cursor: default; }
input { width: 20px; height: 20px; margin: 0; flex: none; }
.info-val { text-align: end; overflow-wrap: anywhere; }
.addon-actions { flex-wrap: wrap; justify-content: flex-end; margin-top: var(--sp-3); }
</style>
