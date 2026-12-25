<script setup lang="ts">
import { onMounted, ref } from 'vue'
import type { Album, Group, GroupPhoto } from '../api'
import { scramble } from '../kit/fx.js'
import { num, pad, taken } from '../store'
import Hero from './Hero.vue'
import PhotoTile from './PhotoTile.vue'
import Portrait from './Portrait.vue'

/** 一个角色的待审核照片。大图是相册里已有的，用来对照。cut 表示照片太多，只显示了一批；added 是打开以后新来、接在最后的张数 */
defineProps<{ group: Group; album?: Album; photos: GroupPhoto[]; cut: boolean; added: number; moved: Set<number>; loading: boolean; place: number; of: number }>()
const emit = defineEmits<{ toggle: [id: number]; zoom: [id: number]; choose: [] }>()
const no = ref<HTMLElement>()
onMounted(() => scramble(no.value!, 420))
</script>

<template>
  <section class="stage">
    <Hero :title="group.name" en="Character">
      <div class="ef-figs">
        <div><b>{{ num(group.count) }}</b><span>张照片</span></div>
        <div class="desk"><b>{{ num(photos.length - moved.size) }}</b><span>加入相册</span></div>
        <div class="desk" :class="{ 'is-alert': moved.size }"><b>{{ num(moved.size) }}</b><span>移到待确认</span></div>
      </div>
      <button type="button" class="ef-btn small phone" @click="emit('choose')">换角色<span class="num">{{ pad(place) }} / {{ pad(of) }}</span></button>
      <template #number>
        <p class="place" :aria-label="`第 ${place} 个，共 ${of} 个`"><span ref="no" class="ef-hollow-no">{{ pad(place) }}</span><span class="ef-field">/ {{ pad(of) }}</span></p>
      </template>
      <template #picture><Portrait :album="album" big /></template>
      <template v-if="album" #plate>相册里已有 {{ num(album.photo_count) }} 张</template>
    </Hero>

    <h2 class="ef-bar-title">照片<small>{{ cut && group.count > photos.length ? `先显示其中 ${photos.length} 张。` : added ? `新增的 ${added} 张在最后。` : '' }}拿不准或认错的，点一下移到待确认。</small></h2>
    <ul class="wall">
      <template v-if="loading"><li v-for="i in Math.min(group.count, 60)" :key="-i" class="empty" /></template>
      <li v-for="(p, i) in photos" :key="p.id">
        <PhotoTile :id="p.id" :label="`${p.name}，${moved.has(p.id) ? '将移到待确认' : '将加入'}`" :pressed="!moved.has(p.id)" :mark="moved.has(p.id) ? '移到待确认' : ''"
          :zoom-label="`放大 ${p.name}`" :zoom-tabindex="-1" @toggle="emit('toggle', p.id)" @zoom="emit('zoom', p.id)">
          <span v-if="p.others && !moved.has(p.id)" class="also" :title="`同一张图还有：${p.others}`">还有 {{ p.others }}</span>
        </PhotoTile>
        <p class="cap ef-field"><b>{{ pad(i + 1) }}</b><span class="desk">{{ taken(p.taken).slice(0, 10) }}</span><span class="phone">{{ taken(p.taken).slice(5, 10) }}</span></p>
      </li>
    </ul>
  </section>
</template>

<style scoped>
.stage { min-width: 0; container: stage / inline-size; }
.ef-figs span { white-space: nowrap; }
.place { display: flex; flex-direction: column; align-items: flex-end; gap: 0.9rem; }
.place .ef-hollow-no { font-size: clamp(8rem, 9vw, 13rem); }
.place .ef-field { color: var(--ef-ink); font-size: 1rem; font-weight: 600; }
.portrait { background: var(--ef-hatch); }
.ef-bar-title { margin: 1.6rem 0 1rem; }
.also { position: absolute; bottom: 0; left: 0; z-index: 1; max-width: calc(100% - 1.4rem); padding: 0.1rem 0.5rem; overflow: hidden; background: #161616; color: #ededed; font-size: 0.75rem; text-overflow: ellipsis; white-space: nowrap; }
.empty { aspect-ratio: 3 / 4; background: var(--ef-chip); }
@container who (max-width: 440px) { .ef-figs b { font-size: 2rem; } }
@media (max-width: 719px) {
  .ef-figs { display: block; padding: 0; border: 0; }
  .ef-figs > div:not(.desk) { display: flex; align-items: baseline; gap: 0.4rem; }
  .ef-figs b { font-size: 1.8rem; }
  .ef-btn { margin-top: 0.7rem; }
  .ef-btn .num { margin-left: 0.7em; }
  .ef-bar-title { gap: 0.7rem; margin: 1rem 0 0.7rem; }
  .ef-bar-title small { font-size: 0.78rem; }
}
</style>
