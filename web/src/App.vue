<script setup lang="ts">
import { darkTheme, dateZhCN, NConfigProvider, NMessageProvider, useOsTheme, zhCN, type GlobalThemeOverrides } from 'naive-ui'
import { computed } from 'vue'
import Shell from './Shell.vue'

const dark = computed(() => useOs.value === 'dark')
const useOs = useOsTheme()
const overrides = computed<GlobalThemeOverrides>(() => {
  const [main, hover, press] = dark.value ? ['#86a7f7', '#a3bcf9', '#6f93ea'] : ['#2f5fd0', '#4673dc', '#254fb3']
  return { common: { primaryColor: main, primaryColorHover: hover, primaryColorPressed: press, primaryColorSuppl: hover, borderRadius: '7px' } }
})
</script>

<template>
  <NConfigProvider :theme="dark ? darkTheme : null" :theme-overrides="overrides" :locale="zhCN" :date-locale="dateZhCN">
    <NMessageProvider placement="top"><Shell /></NMessageProvider>
  </NConfigProvider>
</template>
