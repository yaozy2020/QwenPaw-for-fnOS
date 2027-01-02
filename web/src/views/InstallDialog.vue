<script setup lang="ts">
import { nextTick, onBeforeUnmount, ref, watch } from "vue";
import { MxDialog } from "fnos-console-ui";
import LogLines from "./LogLines.vue";
import InstallSteps from "./InstallSteps.vue";
import { usePanel } from "../panelContext";
import { t } from "../i18n";

const panel = usePanel();
const view = panel.progress.view;
const minimizeBtn = ref<HTMLButtonElement>();
const closeBtn = ref<HTMLButtonElement>();
const terminal = ref<HTMLDivElement>();
const panelAttrs = { 'aria-labelledby': 'upTitle', 'aria-describedby': 'upSubTitle' };

function scrollLog() {
  const el = terminal.value;
  if (view.open && el) el.scrollTop = el.scrollHeight;
}

function dismiss() {
  if (view.minimize) panel.progress.minimize();
  else panel.progress.close();
}
function onDialogClose(open: boolean) { if (!open) dismiss(); }

watch(() => view.open, open => {
  document.documentElement.classList.toggle("upgrade-modal-open", open);
}, { flush: "sync" });

// 焦点、Esc、背景点击、滚动锁定与关闭后的焦点归还都由 MxDialog 负责。
watch(() => view.open, async open => {
  if (!open) return;
  await nextTick();
  if (view.open) scrollLog();
}, { flush: "post" });

watch(() => view.minimize, async minimize => {
  if (minimize || !view.open || document.activeElement !== minimizeBtn.value) return;
  await nextTick();
  if (view.open && !view.minimize) closeBtn.value?.focus();
}, { flush: "sync" });
watch(() => view.lines, scrollLog, { flush: "post" });
onBeforeUnmount(() => {
  document.documentElement.classList.remove("upgrade-modal-open");
});
</script>

<template>
  <MxDialog id="upgradeModal" size="lg" keep-mounted hide-close :open="view.open" :panel-attrs="panelAttrs" @update:open="onDialogClose">
    <template #head>
      <div class="modal-header">
        <div class="modal-icon-badge primary" aria-hidden="true">
          <span class="spinner" id="upSpinner" v-show="view.spinner"></span>
          <svg id="upDoneIcon" viewBox="0 0 24 24" width="20" height="20" fill="none" stroke="currentColor" stroke-width="2.5" v-show="!view.spinner" :style="{color: view.success ? 'var(--success)' : 'var(--danger-text)'}" stroke-linecap="round">
            <polyline v-if="view.success" points="20 6 9 17 4 12"/>
            <path v-else-if="view.display === 'failed'" d="M6 6l12 12M6 18L18 6"/>
            <path v-else d="M12 5v9m0 4v.5"/>
          </svg>
        </div>
        <div class="modal-heading">
          <div class="modal-title" id="upTitle" role="status" aria-atomic="true">{{ view.title }}</div>
          <div class="modal-subtitle" id="upSubTitle">{{ view.subtitle }}</div>
        </div>
      </div>
    </template>
    <template v-if="view.display !== 'unconfirmed'">
      <ol class="install-steps" id="upSteps" :aria-label="t('progress.stepsAria')">
        <InstallSteps v-bind="view.steps" />
      </ol>
      <div class="upgrade-log-context" id="upLogContext">{{ t('progress.recentOutput') }}</div>
      <div ref="terminal" class="upgrade-terminal-body" id="upTerminal"><LogLines :lines="view.lines" :empty="view.empty" success /></div>
    </template>
    <template #actions>
      <!-- 常驻出口:任务执行中也能关掉弹窗(转后台继续跑),
           避免后端失联时页面被永久锁死 -->
      <button ref="minimizeBtn" class="btn-outline btn-block" id="btnUpMinimize" v-show="view.minimize"
              :data-mx-autofocus="view.minimize ? '' : undefined"
              @click="panel.progress.minimize()">{{ t('progress.minimize') }}</button>
      <button ref="closeBtn" class="btn-primary btn-block" id="btnUpClose" v-show="view.close"
              :data-mx-autofocus="view.minimize ? undefined : ''"
              @click="panel.progress.close()">{{ t('progress.close') }}</button>
    </template>
  </MxDialog>
</template>
