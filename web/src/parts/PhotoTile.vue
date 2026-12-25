<script setup lang="ts">
import Thumb from './Thumb.vue'

/** 可以点选的照片，右上角的按钮用来放大。mark 是盖在图上的说明，表示这张会被移走；removing 表示是要删除 */
defineProps<{ id: number; label: string; pressed: boolean; mark?: string; removing?: boolean; zoomLabel: string; zoomTabindex?: number }>()
const emit = defineEmits<{ toggle: []; zoom: [] }>()
</script>

<template>
  <div class="tile" :class="{ out: mark }">
    <button type="button" class="pick" :aria-pressed="pressed" :aria-label="label" @click="emit('toggle')">
      <span class="pic"><Thumb :id="id" alt="" /></span>
      <span v-if="mark" class="mark ef-in-wipe" :class="{ removing }">{{ mark }}</span>
      <slot />
    </button>
    <button type="button" class="look" :aria-label="zoomLabel" :tabindex="zoomTabindex" @click="emit('zoom')">
      <svg viewBox="0 0 20 20" aria-hidden="true"><path d="M3 3h9v9H3zM12 12l5 5" /></svg>
    </button>
  </div>
</template>

<style scoped>
.tile { position: relative; min-width: 0; }
.pick { --nick: calc(1rem * var(--ef-cut-k)); position: relative; display: block; width: 100%; background: var(--ef-chip); clip-path: polygon(0 0, 100% 0, 100% calc(100% - var(--nick)), calc(100% - var(--nick)) 100%, 0 100%); }
.pic { display: block; aspect-ratio: var(--tile, 3 / 4); }
/* 底边是当前位置的标记；键盘焦点框画在外面，因为切角会把它裁掉 */
.pick::after { content: ''; position: absolute; inset: auto 0 0 0; height: 5px; background: var(--ef-signal); transform: scaleX(0); transform-origin: left; transition: transform 0.22s var(--ef-mech); }
.pick:focus-visible::after { transform: none; }
.tile .pick:focus-visible { outline: none; }
.tile:has(.pick:focus-visible) { outline: 2px solid var(--ef-trace); outline-offset: 4px; }
.out .pic { filter: grayscale(1) opacity(0.42); }
.out .pick::before { content: ''; position: absolute; inset: 0; z-index: 1; background: var(--ef-hatch); }
.mark { position: absolute; inset: auto 0 0 0; z-index: 2; padding: 0.3rem 0.6rem; background: var(--ef-signal); color: var(--ef-on-signal); font-size: 0.8rem; font-weight: 700; line-height: 1.4; }
.mark.removing { background: var(--kill); color: #fff; }
.look { position: absolute; top: 0; right: 0; z-index: 2; display: grid; place-items: center; width: 2.1rem; height: 2.1rem; background: linear-gradient(45deg, transparent var(--ef-cut), #161616 calc(var(--ef-cut) + 0.5px)); color: #ededed; }
.look svg { width: 1rem; fill: none; stroke: currentColor; stroke-width: 2; }
@media (hover: hover) {
  .tile:hover .pick::after { transform: none; }
  .look { opacity: 0; transition: opacity 0.12s; }
  .look:hover { background: linear-gradient(45deg, transparent var(--ef-cut), var(--ef-signal) calc(var(--ef-cut) + 0.5px)); color: var(--ef-on-signal); }
  .tile:is(:hover, :focus-within) .look { opacity: 1; }
}
@media (hover: none) { .look { width: 2.5rem; height: 2.5rem; } }
@media (max-width: 719px) { .mark { padding: 0.2rem 0.45rem; font-size: 0.74rem; } }
</style>
