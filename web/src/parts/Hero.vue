<script setup lang="ts">
import { onMounted, ref } from 'vue'
import { wireParallax } from '../kit/fx.js'

/** 页面开头的大标题：左边是名字和数字，右边是画框。名字越长字越小，尽量排成一行 */
defineProps<{ title: string; en: string }>()
/** 名字占几个字宽：西文字母按 0.6 个算 */
const span = (name: string) => [...name].reduce((n, ch) => n + (ch < '⺀' ? 0.6 : 1), 0)
const el = ref<HTMLElement>()
onMounted(() => wireParallax(el.value!))
</script>

<template>
  <header ref="el" class="hero">
    <div class="who">
      <p class="ef-eyebrow slash">{{ en }}</p>
      <h1 :style="{ '--len': span(title) }">{{ title }}</h1>
      <slot />
    </div>
    <slot name="number" />
    <figure class="ef-frame"><div class="window"><slot name="picture" /></div><figcaption v-if="$slots.plate" class="ef-plate desk"><slot name="plate" /></figcaption></figure>
  </header>
</template>

<style scoped>
.hero { --mx: 0; --my: 0; display: grid; grid-template-columns: minmax(0, 1fr) auto min(37%, 32rem); gap: 2.25rem; align-items: end; }
.who { container: who / inline-size; align-self: stretch; display: flex; flex-direction: column; justify-content: flex-end; }
h1 { margin: 0.35rem 0 1.1rem; font-size: max(1.7rem, min(clamp(4.4rem, 5vw, 7.5rem), 97cqw / var(--len))); font-weight: 900; line-height: 1.1; letter-spacing: -0.01em; overflow-wrap: anywhere; }
.who :slotted(.ef-figs) { max-width: 36rem; }
.ef-frame { grid-column: -2; min-height: 0; aspect-ratio: 1.6; }
.ef-frame::before { transform: translate(calc(var(--mx) * 12px), calc(var(--my) * 10px)); }
.window :slotted(*) { position: absolute; inset: 0; transform: translate(calc(var(--mx) * -14px), calc(var(--my) * -8px)) scale(1.05); transition: transform 0.4s var(--ef-ease); }
.ef-plate { left: -1.4rem; bottom: -0.6rem; font-size: 0.9rem; }
@container stage (max-width: 940px) {
  .hero { grid-template-columns: minmax(0, 1fr) 42%; }
  .hero :slotted(.place) { display: none; }
  .ef-frame { aspect-ratio: 1.6; }
}
@container stage (max-width: 640px) {
  .hero { grid-template-columns: minmax(0, 1fr) 40%; gap: 1.25rem; }
  .ef-frame { aspect-ratio: 1.2; }
  .ef-plate { display: none; }
}
@container who (max-width: 440px) { .who :slotted(.ef-figs) { gap: 0.4rem; } }
@media (max-width: 719px) {
  .hero { grid-template-columns: minmax(0, 1fr) min(46%, 12rem); gap: 1rem; }
  .ef-frame { aspect-ratio: 1; margin: 0 0.6rem 0.6rem 0; }
  .ef-frame::before { inset: 0.9rem -0.6rem -0.6rem 0.9rem; }
  .window { --frame-cut: calc(1.8rem * var(--ef-cut-k)); }
  .who { align-items: flex-start; }
  .ef-eyebrow { white-space: nowrap; letter-spacing: 0.08em; }
  h1 { width: 100%; margin: 0.25rem 0 0.4rem; font-size: max(1.4rem, min(3rem, 97cqw / var(--len))); }
}
</style>
