<script setup lang="ts">
/** 空页，或正在载入（wait）：说明这里现在是什么情况 */
defineProps<{ title: string; en: string; wait?: boolean }>()
</script>

<template>
  <section class="blank" :class="wait ? 'wait' : 'ef-in-power'">
    <span v-if="!wait" class="void" aria-hidden="true" />
    <div>
      <p class="ef-eyebrow slash">{{ en }}</p>
      <h2>{{ title }}</h2>
      <div v-if="wait" class="ef-progress is-unknown" aria-hidden="true"><i /></div>
      <slot />
    </div>
  </section>
</template>

<style scoped>
.blank { display: flex; align-items: center; justify-content: center; gap: clamp(1.5rem, 5vw, 4rem); min-height: min(32rem, 60dvh); padding: 2rem var(--ef-pad); }
.blank > div { max-width: 34rem; }
.void { flex: none; width: min(34vw, 18rem); aspect-ratio: 1.3; background: var(--ef-hatch); border-left: 1rem solid var(--ef-ink); }
h2 { margin: 0.4rem 0; font-size: clamp(1.6rem, 3.4vw, 2.4rem); font-weight: 900; }
.ef-progress { width: min(20rem, 60vw); margin-top: 1rem; }
.blank :slotted(p) { margin-top: 0.3rem; color: var(--ef-ink-2); }
.blank :slotted(.ef-btn) { margin-top: 1.2rem; }
/* 很快就载入的不闪一下 */
.wait { animation: ef-fade 200ms 250ms linear backwards; }
.ef-in-power { --i: -1.2; animation-duration: 300ms; }
@media (max-width: 719px) {
  .blank { flex-direction: column; align-items: flex-start; justify-content: flex-start; min-height: 0; padding-top: 2.5rem; }
}
</style>
