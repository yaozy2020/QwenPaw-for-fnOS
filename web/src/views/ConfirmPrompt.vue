<script setup lang="ts">
import { nextTick, ref, watch } from 'vue';
import { MxDialog } from 'fnos-console-ui';
import { usePanel } from '../panelContext';
import { t } from '../i18n';
const { prompt } = usePanel();
const input = ref<HTMLInputElement>();
const invalid = ref(false);
const checkError = ref('');
const checking = ref(false);
const value = ref('');
const panelAttrs = { 'aria-labelledby': 'modalTitle', 'aria-describedby': 'modalMessage' };
watch(() => prompt.state.options, async options => {
  invalid.value = false;
  checkError.value = '';
  checking.value = false;
  value.value = options?.input?.value || '';
  if (!options?.input) return;
  // 初始焦点由 MxDialog 落在带 data-mx-autofocus 的元素上，这里只补选中文本。
  await nextTick();
  if (prompt.state.options === options) input.value?.select();
}, {flush:'post'});
function validate() {
  const spec = prompt.state.options?.input;
  const result = spec?.type === 'password' ? value.value : value.value.trim();
  invalid.value = !!spec && (input.value?.validity.valid === false || spec.validate?.(result) === false);
  return result;
}
function onInput() {
  checkError.value = '';
  if (invalid.value) validate();
}
async function submit() {
  if (checking.value) return;
  const options = prompt.state.options;
  if (!options?.input) { prompt.finish(true); return; }
  const result = validate();
  if (invalid.value) { input.value?.focus(); return; }
  const check = options.input.check;
  if (!check) { prompt.finish(result); return; }
  checking.value = true;
  let message: string | null = null;
  try { message = await check(result); }
  finally { if (prompt.state.options === options) checking.value = false; }
  if (prompt.state.options !== options) return;
  if (message) {
    checkError.value = message;
    invalid.value = true;
    input.value?.focus();
    return;
  }
  prompt.finish(result);
}
function cancel() { prompt.finish(prompt.state.options?.input ? null : false); }
function onDialogClose(open: boolean) { if (!open) cancel(); }
</script>

<template>
  <MxDialog id="customModal" keep-mounted hide-close :open="!!prompt.state.options" :panel-attrs="panelAttrs" @update:open="onDialogClose">
    <template #head>
      <div class="modal-header"><div id="modalBadge" class="modal-icon-badge" :class="prompt.state.options?.type || 'primary'" aria-hidden="true">!</div><div id="modalTitle" class="modal-title">{{ prompt.state.options?.title || t('common.promptTitle') }}</div></div>
    </template>
    <form id="modalForm" class="modal-form" novalidate @submit.prevent="submit">
      <div id="modalMessage" class="modal-msg">{{ prompt.state.options?.message }}</div>
      <div class="modal-field" id="modalFieldWrap" :hidden="!prompt.state.options?.input">
        <label class="modal-label" id="modalFieldLabel" for="modalInput">{{ prompt.state.options?.input?.label || t('common.inputLabel') }}</label>
        <input ref="input" id="modalInput" class="modal-input" v-model="value" :type="prompt.state.options?.input?.type || 'text'" :pattern="prompt.state.options?.input?.pattern" :required="!!prompt.state.options?.input?.invalidMessage" :placeholder="prompt.state.options?.input?.placeholder" :inputmode="prompt.state.options?.input?.inputMode" :autocomplete="prompt.state.options?.input?.type === 'password' ? 'new-password' : 'off'" :aria-invalid="invalid" :aria-describedby="invalid ? 'modalMessage modalFieldError' : 'modalMessage'" :data-mx-autofocus="prompt.state.options?.input ? '' : undefined" @input="onInput" />
        <span id="modalFieldError" role="alert" :hidden="!invalid">{{ invalid ? checkError || prompt.state.options?.input?.invalidMessage || t('common.invalidInput') : '' }}</span>
      </div>
    </form>
    <template #actions>
      <button type="button" class="btn-outline" id="modalCancelBtn" :data-mx-autofocus="!prompt.state.options?.input && prompt.state.options?.type === 'danger' ? '' : undefined" @click="cancel">{{ prompt.state.options?.cancelText || t('common.cancel') }}</button>
      <button type="submit" form="modalForm" class="btn" :class="prompt.state.options?.type === 'danger' ? 'btn-danger' : 'btn-primary'" id="modalConfirmBtn" :disabled="checking" :aria-busy="checking || undefined" :data-mx-autofocus="!prompt.state.options?.input && prompt.state.options?.type !== 'danger' ? '' : undefined">{{ prompt.state.options?.confirmText || t('common.confirm') }}</button>
    </template>
  </MxDialog>
</template>
