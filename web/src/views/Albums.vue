<script setup lang="ts">
import { NButton, NCheckbox, NInput, NRadioButton, NRadioGroup, NSpin } from 'naive-ui'
import { computed, onUnmounted, ref } from 'vue'
import { api, type Album, type Tasks } from '../api'
import Thumb from '../parts/Thumb.vue'
import { num, refreshState, useRun } from '../store'

/** first：初次设置，还没有选择过相册 */
const props = defineProps<{ first?: boolean }>()
const albums = ref<Album[]>([])
const chosen = ref(new Set<number>())
const ready = ref(false)
const problem = ref('')
const search = ref('')
const show = ref<'all' | 'on' | 'off'>('all')
const { run, busy } = useRun()

let timer = 0
async function load() {
  try {
    // 刚连接时要等第一次同步，相册列表才完整
    const t = await api<Tasks>('GET', '/tasks')
    problem.value = t.error ?? ''
    if (t.last_sync) {
      albums.value = await api<Album[]>('GET', '/albums')
      chosen.value = new Set(albums.value.filter((a) => a.enabled).map((a) => a.id))
      ready.value = true
      return
    }
  } catch (e) {
    problem.value = e instanceof Error ? e.message : String(e)
  }
  timer = window.setTimeout(load, 2000)
}
void load()
onUnmounted(() => clearTimeout(timer))

const shown = computed(() => albums.value.filter((a) => a.name.toLowerCase().includes(search.value.trim().toLowerCase())
  && (show.value === 'all' || a.enabled === (show.value === 'on'))))
const toggle = (id: number) => { if (!chosen.value.delete(id)) chosen.value.add(id) }
const allOn = computed(() => shown.value.length > 0 && shown.value.every((a) => chosen.value.has(a.id)))
const setAll = () => { const on = !allOn.value; for (const a of shown.value) on ? chosen.value.add(a.id) : chosen.value.delete(a.id) }
const changed = computed(() => albums.value.filter((a) => a.enabled !== chosen.value.has(a.id)))
const save = () => run(async () => {
  for (const enabled of [true, false]) {
    const ids = changed.value.filter((a) => a.enabled !== enabled).map((a) => a.id)
    if (ids.length) await api('POST', '/albums', { ids, enabled })
  }
  await refreshState()
  if (!props.first) await load()
}, props.first ? undefined : '已保存，正在按新的相册重新比对')
const reset = () => { chosen.value = new Set(albums.value.filter((a) => a.enabled).map((a) => a.id)) }
</script>

<template>
  <div :class="{ wide: !first }">
    <div class="stack">
      <div>
        <h1>{{ first ? '选择角色相册' : '相册' }}</h1>
        <p class="muted">勾选以角色命名的相册，程序用里面的照片学习角色长相。勾得越全认得越准，因为没勾选的角色可能被认成相似的角色。风景、合集这类相册不要勾选。</p>
      </div>
      <div v-if="!ready" class="empty">
        <NSpin /><p>正在读取飞牛图库，约需一分钟</p>
        <p v-if="problem" class="bad">{{ problem }}</p>
      </div>
      <template v-else>
        <div class="row">
          <NInput v-model:value="search" class="search" placeholder="搜索相册" clearable />
          <NRadioGroup v-if="!first" v-model:value="show">
            <NRadioButton value="all">全部</NRadioButton><NRadioButton value="on">参与识别</NRadioButton><NRadioButton value="off">未参与</NRadioButton>
          </NRadioGroup>
          <NButton :disabled="!shown.length" @click="setAll">{{ allOn ? '全部取消' : '全选' }}</NButton>
        </div>
        <ul>
          <li v-for="a in shown" :key="a.id" class="panel" :class="{ on: chosen.has(a.id) }" @click="toggle(a.id)">
            <span class="cover"><Thumb v-if="a.cover" :id="a.cover" alt="" /></span>
            <span class="grow">
              <span class="name">{{ a.name }}</span>
              <span class="muted small num block">{{ num(a.photo_count) }} 张{{ a.enabled ? `，参考图 ${a.references} 张` : '' }}</span>
              <span v-if="a.small && chosen.has(a.id)" class="muted small block">照片少，只逐张确认</span>
            </span>
            <NCheckbox :checked="chosen.has(a.id)" :aria-label="a.name" @click.stop @update:checked="toggle(a.id)" />
          </li>
        </ul>
        <p v-if="!shown.length" class="empty muted">没有符合条件的相册</p>
      </template>
    </div>
    <div v-if="ready && (first || changed.length)" class="save panel">
      <span class="grow">{{ first ? `已选 ${chosen.size} 个相册` : `改动了 ${changed.length} 个相册` }}</span>
      <NButton v-if="!first" quaternary @click="reset">放弃</NButton>
      <NButton type="primary" :loading="busy" :disabled="!changed.length" @click="save">{{ first ? '开始识别' : '保存' }}</NButton>
    </div>
  </div>
</template>

<style scoped>
.search { width: 220px; }
ul { list-style: none; margin: 0; padding: 0; display: grid; gap: 10px; grid-template-columns: repeat(auto-fill, minmax(250px, 1fr)); }
li { display: flex; align-items: center; gap: 12px; padding: 8px 14px 8px 8px; cursor: pointer; }
li.on { border-color: var(--accent); }
.cover { width: 52px; height: 64px; flex: none; border-radius: 6px; overflow: hidden; background: var(--hole); font-size: 10px; }
.name { font-weight: 600; overflow-wrap: anywhere; }
.block { display: block; line-height: 1.450; }
.save { position: sticky; bottom: 16px; z-index: 10; margin-top: 18px; display: flex; align-items: center; gap: 12px; padding: 12px 16px; box-shadow: 0 6px 24px rgb(0 0 0 / .14); }
@media (max-width: 720px) { .search { width: 100%; } .save { bottom: calc(var(--bar) + 10px + env(safe-area-inset-bottom)); } }
</style>
