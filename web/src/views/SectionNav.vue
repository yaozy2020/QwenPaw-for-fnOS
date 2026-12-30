<script setup lang="ts">
import { computed } from 'vue';
import { MxSectionNav, type SectionNavItem } from 'fnos-console-ui';
import PawIcon from './PawIcon.vue';
import { sectionLabel, sectionNavLabel, sectionOrder, type Section } from '../navigation';
import { usePanel } from '../panelContext';
import { t } from '../i18n';
const { navigation } = usePanel();

// 四枚共用图标与 sectionOrder 一一对应，显式收窄映射。
const iconBySection: Record<Section, NonNullable<SectionNavItem['icon']>> = {
  overview: 'overview',
  configuration: 'configuration',
  authorization: 'authorization',
  logs: 'logs',
};

const items = computed<readonly SectionNavItem[]>(() =>
  sectionOrder.map((id) => ({
    id,
    href: `#${id}`,
    label: sectionLabel(id),
    shortLabel: sectionNavLabel(id),
    icon: iconBySection[id],
  })),
);

function onSelect(id: string, event: MouseEvent) {
  const section = sectionOrder.find((entry) => entry === id) as Section | undefined;
  if (!section) return;
  navigation.navigate(section, event);
}
</script>

<template>
  <MxSectionNav
    :items="items"
    :active="navigation.section"
    :nav-label="t('nav.ariaLabel')"
    @select="onSelect"
  >
    <template #brand>
      <span class="rail-brand-icon" aria-hidden="true">
        <PawIcon :size="28" />
      </span>
      <span class="rail-brand-name">QwenPaw</span>
    </template>
  </MxSectionNav>
</template>
