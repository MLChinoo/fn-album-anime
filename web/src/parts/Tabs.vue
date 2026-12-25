<script setup lang="ts" generic="T extends string">
import { num } from '../store'

/** 一排分类，后面是当前分类的说明 */
defineProps<{ label: string; tabs: { id: T; name: string; hint: string }[]; count: (id: T) => number }>()
const tab = defineModel<T>({ required: true })
</script>

<template>
  <div class="tabs">
    <div class="list" role="tablist" :aria-label="label">
      <button v-for="t in tabs" :key="t.id" type="button" class="ef-chip" :class="{ 'is-active': tab === t.id }" role="tab" :aria-selected="tab === t.id" @click="tab = t.id">{{ t.name }}<span class="n">{{ num(count(t.id)) }}</span></button>
    </div>
    <p class="hint">{{ tabs.find((t) => t.id === tab)!.hint }}</p>
  </div>
</template>

<style scoped>
.tabs { display: flex; align-items: center; gap: 0.5rem 1.25rem; padding: 1rem var(--ef-pad) 0; }
.list { display: flex; gap: 0.5rem; }
.ef-chip { padding-block: 0.35rem; font-size: 0.9rem; font-weight: 700; }
.n { font-weight: 500; }
.hint { min-width: 0; color: var(--ef-ink-2); font-size: 0.85rem; }
@media (max-width: 719px) {
  .tabs { padding-top: 0.8rem; }
  .list { flex: 1; gap: 0.35rem; }
  /* 放不下时，张数换到名字下面 */
  .ef-chip { flex: 1 1 auto; flex-wrap: wrap; justify-content: center; align-content: center; min-width: min-content; min-height: 2.5rem; padding: 0.2rem calc(0.25rem + var(--ef-cut)) 0.2rem 0.45rem; font-size: 0.8rem; line-height: 1.3; }
  .hint { display: none; }
}
@media (max-width: 379px) { .list { gap: 0.25rem; } .ef-chip { padding-inline: 0.35rem calc(0.1rem + var(--ef-cut)); } }
</style>
