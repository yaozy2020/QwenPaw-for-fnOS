<script setup lang="ts">
import { computed, useTemplateRef } from 'vue';
import { MxAboutDialog } from 'fnos-console-ui/console';
import { usePanel } from '../panelContext';
import { statusSummary } from '../statusSummary';
import { t, type MessageKey } from '../i18n';

declare const __APP_VERSION__: string;
const appVersion = __APP_VERSION__;
const dialog = useTemplateRef<InstanceType<typeof MxAboutDialog>>('dialog');
const panel = usePanel();
const runtime = computed(() => statusSummary(panel.status.view.data));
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
const questions = computed(() => faqItems.map(({ q, a }) => ({ key: q, question: t(q), answer: t(a) })));
const links = computed(() => [
  { title: t('about.upstreamTitle'), href: 'https://github.com/agentscope-ai/QwenPaw' },
  { title: t('about.wrapperTitle'), href: 'https://github.com/yaozy2020/QwenPaw-for-fnOS' },
]);
const feedbackGroup = '464279226';
defineExpose({ open: () => dialog.value?.open() });
</script>

<template>
  <MxAboutDialog ref="dialog" :ids="{ dialog: 'aboutDialog', title: 'aboutTitle', faq: 'faqTitle', version: 'aboutVersion', close: 'aboutCloseIconBtn' }"
    :title="t('about.title')" :version="t('about.versionBadge', { version: appVersion })" :close-label="t('common.close')"
    :links-label="t('about.linksAria')"
    :links="links"
    :faq-title="t('about.faqTitle')" :questions="questions"
    :feedback="{ label: t('about.feedbackGroup'), value: feedbackGroup, copy: t('about.copyGroup'), copied: t('about.groupCopied'), failed: t('about.copyFailed') }">
    <template #runtime>
      <div class="about-runtime">
        <div class="info-row">
          <span class="info-label">{{ t('deploy.currentKernelVersion') }}</span>
          <strong class="info-val">{{ panel.status.view.version }}</strong>
        </div>
        <div class="info-row">
          <span class="info-label">{{ t('about.runtimeState') }}</span>
          <span class="info-val is-text">{{ runtime.title }}</span>
        </div>
      </div>
    </template>
  </MxAboutDialog>
</template>
