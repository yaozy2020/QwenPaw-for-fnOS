<script setup lang="ts">
import { onBeforeUnmount, ref, useTemplateRef } from 'vue';
import { closeDialog, showDialog } from './dialogHelpers';
import { t, type MessageKey } from '../i18n';
declare const __APP_VERSION__: string;
const appVersion = __APP_VERSION__;
const dialog = useTemplateRef<HTMLDialogElement>('dialog');
const faqItems: readonly { q: MessageKey; a: MessageKey }[] = [
  { q: 'about.faq1.q', a: 'about.faq1.a' },
  { q: 'about.kernelPatch.q', a: 'about.kernelPatch.a' },
  { q: 'about.faq2.q', a: 'about.faq2.a' },
  { q: 'about.faq3.q', a: 'about.faq3.a' },
  { q: 'about.faq4.q', a: 'about.faq4.a' },
  { q: 'about.faq5.q', a: 'about.faq5.a' },
  { q: 'about.faq6.q', a: 'about.faq6.a' },
  { q: 'about.faq7.q', a: 'about.faq7.a' },
];
const feedbackGroup = '464279226';
const groupNumber = useTemplateRef<HTMLElement>('groupNumber');
const copyStatus = ref<'about.groupCopied' | 'about.copyFailed' | null>(null);
let copyAttempt = 0;
let resetTimer: number | undefined;

function resetCopy() {
  copyAttempt++;
  window.clearTimeout(resetTimer);
  copyStatus.value = null;
}
onBeforeUnmount(resetCopy);

function copySelection() {
  // 内网 HTTP 可能没有 Clipboard API，直接选中对话框内的群号，失败时保留选区。
  const selection = window.getSelection();
  if (!selection || !groupNumber.value) return false;
  try {
    selection.selectAllChildren(groupNumber.value);
    if (!document.execCommand('copy')) return false;
    selection.removeAllRanges();
    return true;
  } catch {
    return false;
  }
}

async function copyGroup() {
  resetCopy();
  const attempt = copyAttempt;
  let copied = false;
  if (navigator.clipboard?.writeText) {
    try {
      await navigator.clipboard.writeText(feedbackGroup);
      copied = true;
    } catch { /* 浏览器拒绝写入时仍可尝试复制选区。 */ }
  }
  if (attempt !== copyAttempt || !dialog.value?.open) return;
  if (copied || copySelection()) {
    copyStatus.value = 'about.groupCopied';
    resetTimer = window.setTimeout(resetCopy, 3000);
  } else {
    copyStatus.value = 'about.copyFailed';
  }
}

function open() { showDialog(dialog.value); }
function close() { closeDialog(dialog.value); }
defineExpose({ open });
</script>

<template>
  <dialog ref="dialog" id="aboutDialog" class="about-dialog" aria-labelledby="aboutTitle" @close="resetCopy">
    <div class="about-header">
      <div class="about-title-row">
        <div class="about-title-group">
          <h2 id="aboutTitle">{{ t('about.title') }}</h2>
          <span id="aboutVersion" class="about-version">{{ t('about.versionBadge', { version: appVersion }) }}</span>
        </div>
        <button type="button" class="btn-outline icon-button about-close-btn" id="aboutCloseIconBtn" :title="t('common.close')" :aria-label="t('common.close')" @click="close">
          <svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="2" aria-hidden="true">
            <path d="M18 6 6 18M6 6l12 12"/>
          </svg>
        </button>
      </div>
    </div>
    <div class="about-links" :aria-label="t('about.linksAria')">
      <a href="https://github.com/agentscope-ai/QwenPaw" target="_blank" rel="noopener noreferrer">
        <strong>{{ t('about.upstreamTitle') }}</strong><span>github.com/agentscope-ai/QwenPaw</span>
      </a>
      <a href="https://github.com/yaozy2020/QwenPaw-for-fnOS" target="_blank" rel="noopener noreferrer">
        <strong>{{ t('about.wrapperTitle') }}</strong><span>github.com/yaozy2020/QwenPaw-for-fnOS</span>
      </a>
    </div>
    <section class="faq" aria-labelledby="faqTitle">
      <h3 id="faqTitle">{{ t('about.faqTitle') }}</h3>
      <div class="feedback-group">
        {{ t('about.feedbackGroup') }}
        <span>
          <strong ref="groupNumber">{{ feedbackGroup }}</strong>
          <button type="button" class="copy-group" :class="{ copied: copyStatus === 'about.groupCopied' }"
            :title="t('about.copyGroup')" :aria-label="t('about.copyGroup')" @click="copyGroup">
            <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
              <path v-if="copyStatus === 'about.groupCopied'" d="m4 12 5 5L20 6" />
              <g v-else>
                <rect x="8" y="8" width="13" height="13" rx="2" />
                <path d="M5 16a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2" />
              </g>
            </svg>
          </button>
        </span>
      </div>
      <p role="status" class="feedback-copy-status" :class="{ failed: copyStatus === 'about.copyFailed' }">{{ copyStatus ? t(copyStatus) : '' }}</p>
      <details v-for="item in faqItems" :key="item.q">
        <summary>{{ t(item.q) }}</summary>
        <p>{{ t(item.a) }}</p>
      </details>
    </section>
    <form method="dialog" class="about-actions" @submit="close">
      <button type="submit" class="btn-primary" autofocus>{{ t('common.close') }}</button>
    </form>
  </dialog>
</template>
