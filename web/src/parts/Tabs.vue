<script setup lang="ts" generic="T extends string">
import { num } from '../store'

/** 一排分类，后面是当前分类的说明 */
defineProps<{ label: string; tabs: { id: T; name: string; hint: string }[]; count: (id: T) => number }>()
const tab = defineModel<T>({ required: true })
</script>

<template>
  <div class="tabs" role="tablist" :aria-label="label">
    <button v-for="t in tabs" :key="t.id" class="plain" role="tab" :aria-selected="tab === t.id" @click="tab = t.id">
      {{ t.name }} <span class="num muted">{{ num(count(t.id)) }}</span>
    </button>
    <span class="muted small hint">{{ tabs.find((t) => t.id === tab)!.hint }}</span>
    <slot />
  </div>
</template>

<style scoped>
.tabs { display: flex; align-items: center; gap: 6px; padding: 12px 20px; }
.tabs button { padding: 5px 13px; border-radius: 7px; white-space: nowrap; }
.tabs button:hover { background: var(--hole); }
.tabs [aria-selected="true"] { background: var(--accent-soft); color: var(--accent); font-weight: 600; }
.tabs [aria-selected="true"] span { color: inherit; font-weight: 400; }
.hint { margin-left: 10px; }
@media (max-width: 720px) { .tabs { padding: 10px 14px; gap: 2px; } .tabs button { padding: 5px 8px; } .hint { display: none; } }
</style>
