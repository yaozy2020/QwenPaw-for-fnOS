<script setup lang="ts">
import { ref } from 'vue';
import { MxDialog } from 'fnos-console-ui';
import { t } from '../i18n';

const props = defineProps<{ disabled: boolean }>();
const emit = defineEmits<{ submit: [password: string] }>();
const visible = ref(false);
const passwordField = ref<HTMLInputElement>();
const confirmation = ref<HTMLInputElement>();
const panelAttrs = { 'aria-labelledby': 'recoveryTitle', 'aria-describedby': 'recoveryHint' };

function close() { visible.value = false; }
function submit() {
  const password = passwordField.value, repeat = confirmation.value;
  if (!password || !repeat || props.disabled) return;
  const invalid = !password.value.trim() ? password : password.value !== repeat.value ? repeat : null;
  if (invalid) {
    invalid.setCustomValidity(invalid === password ? t('resetPwd.blankError') : t('resetPwd.mismatchError'));
    invalid.reportValidity();
    return;
  }
  close();
  emit('submit', password.value);
}
function clearValidity(field: HTMLInputElement | undefined) { field?.setCustomValidity(''); }
defineExpose({ open: () => { visible.value = true; } });
</script>

<template>
  <MxDialog id="recoveryDialog" hide-close :open="visible" :panel-attrs="panelAttrs" @update:open="value => { if (!value) close(); }">
    <template #head>
      <h3 id="recoveryTitle" class="modal-title">{{ t('resetPwd.title') }}</h3>
    </template>
    <form id="recoveryForm" class="reset-password-form" @submit.prevent="submit">
      <p id="recoveryHint" class="modal-msg">{{ t('resetPwd.hint') }}</p>
      <label for="newAdminPassword" class="modal-field modal-label">{{ t('resetPwd.newPassword') }}<input id="newAdminPassword" ref="passwordField" class="modal-input" name="password" type="password" autocomplete="new-password" required data-mx-autofocus @input="clearValidity(passwordField)"></label>
      <label for="confirmAdminPassword" class="modal-field modal-label">{{ t('resetPwd.confirmPassword') }}<input id="confirmAdminPassword" ref="confirmation" class="modal-input" name="confirmation" type="password" autocomplete="new-password" required @input="clearValidity(confirmation)"></label>
    </form>
    <template #actions>
      <button type="button" class="btn-outline" @click="close">{{ t('common.cancel') }}</button>
      <button type="submit" form="recoveryForm" class="btn btn-primary">{{ t('resetPwd.submit') }}</button>
    </template>
  </MxDialog>
</template>
