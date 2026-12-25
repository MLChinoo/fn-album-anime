<script setup lang="ts">
import { computed, onUnmounted, ref } from 'vue'
import { api, type Tasks } from '../api'
import ActionBar from '../parts/ActionBar.vue'
import Blank from '../parts/Blank.vue'
import Portrait from '../parts/Portrait.vue'
import { albums, num, refreshAlbums, refreshState, useRun } from '../store'

/** first：初次设置，还没有选择过相册 */
const props = defineProps<{ first?: boolean }>()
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
      await refreshAlbums()
      reset()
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
function reset() { chosen.value = new Set(albums.value.filter((a) => a.enabled).map((a) => a.id)) }
const photos = computed(() => albums.value.reduce((n, a) => n + a.photo_count, 0))
</script>

<template>
  <section class="wide">
    <div class="ef-head">
      <h1>{{ first ? '选择角色相册' : '相册' }}<small>Albums</small></h1>
      <p>勾选以角色命名的相册，程序用里面的照片学习角色长相。勾得越全认得越准，因为没勾选的角色可能被认成相似的角色。风景、合集这类相册不要勾选。</p>
    </div>
    <Blank v-if="!ready" wait title="正在读取飞牛图库" en="Loading">
      <p>约需一分钟。</p>
      <p v-if="problem" class="ef-notice" data-flag="出错">{{ problem }}</p>
    </Blank>
    <template v-else>
      <div class="ef-figs">
        <div><b>{{ num(albums.length) }}</b><span>个相册</span></div>
        <div><b>{{ num(chosen.size) }}</b><span>参与识别</span></div>
        <div><b>{{ num(photos) }}</b><span>张照片</span></div>
      </div>
      <div class="tools">
        <div class="ef-search"><input v-model="search" type="search" aria-label="搜索相册" placeholder="搜索相册" autocomplete="off" /></div>
        <div v-if="!first" class="choices" role="radiogroup" aria-label="显示哪些相册">
          <label v-for="[id, name] in [['all', '全部'], ['on', '参与识别'], ['off', '未参与']]" :key="id"><input v-model="show" type="radio" name="show" :value="id" />{{ name }}</label>
        </div>
        <button type="button" class="ef-btn" :disabled="!shown.length" @click="setAll">{{ allOn ? '全部取消' : '全选' }}</button>
      </div>
      <ul>
        <li v-for="a in shown" :key="a.id">
          <label :class="{ off: !chosen.has(a.id) }">
            <Portrait :album="a" />
            <span class="text">
              <b>{{ a.name }}</b>
              <span class="ef-field">{{ num(a.photo_count) }} 张{{ a.enabled ? `，参考图 ${a.references} 张` : '' }}</span>
              <span v-if="a.small && chosen.has(a.id)" class="ef-field">照片少，只逐张确认</span>
            </span>
            <input type="checkbox" class="box" :checked="chosen.has(a.id)" :aria-label="a.name" @change="toggle(a.id)" />
          </label>
        </li>
      </ul>
      <p v-if="!shown.length" class="muted">没有符合条件的相册。</p>
    </template>
    <ActionBar v-if="ready && (first || changed.length)" :label="first ? `已选 ${chosen.size} 个相册` : `改动了 ${changed.length} 个相册，还没有保存`">
      <button v-if="!first" type="button" class="ef-btn" :disabled="busy" @click="reset">放弃</button>
      <button type="button" class="ef-btn go" :disabled="!changed.length" :aria-busy="busy || undefined" @click="save">{{ first ? '开始识别' : '保存' }}</button>
    </ActionBar>
  </section>
</template>

<style scoped>
.ef-head p { max-width: 52rem; }
.ef-figs { max-width: 40rem; }
.tools { display: flex; flex-wrap: wrap; align-items: center; gap: 0.7rem 1rem; margin: 1.5rem 0 1rem; }
.ef-search { flex: 0 1 18rem; }
ul { display: grid; grid-template-columns: repeat(auto-fill, minmax(min(17rem, 100%), 1fr)); gap: 0 1.5rem; border-top: 1px solid var(--ef-ink); }
li { border-bottom: 1px solid var(--ef-rule); }
label { cursor: pointer; }
li label { position: relative; display: flex; align-items: center; gap: 0.9rem; min-height: 100%; padding: 0.55rem 0.4rem 0.55rem 0; transition: background-color 0.15s; }
li label:hover { background: var(--ef-panel); }
.portrait { flex: none; width: 3.6rem; height: 3.6rem; }
.text { flex: 1; display: grid; min-width: 0; }
.text b { font-size: 1rem; line-height: 1.35; overflow-wrap: anywhere; }
.text .ef-field { font-size: 0.78rem; }
/* 没有勾选的相册变淡，一眼看得出 */
.off .portrait { filter: grayscale(1) opacity(0.45); }
.off b { color: var(--ef-ink-2); font-weight: 500; }
.box { appearance: none; flex: none; position: relative; width: 1.5rem; height: 1.5rem; margin: 0; border: 1px solid var(--ef-ink-2); background: var(--ef-panel); cursor: pointer; }
.box:checked { border-color: var(--ef-ink); background: var(--ef-ink); }
.box:checked::after { content: ''; position: absolute; top: 0.18rem; left: 0.45rem; width: 0.42rem; height: 0.8rem; border: solid var(--ef-panel); border-width: 0 2.5px 2.5px 0; transform: rotate(45deg); }
.box:focus-visible { outline: 2px solid var(--ef-trace); outline-offset: 2px; }
@media (max-width: 719px) { .ef-search { flex: 1 0 100%; } .tools { margin-block: 1rem 0.8rem; } .ef-figs b { font-size: 1.7rem; } .choices { flex: 1; } }
</style>
