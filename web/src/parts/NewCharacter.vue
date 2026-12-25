<script setup lang="ts">
import { computed, ref } from 'vue'
import { albums, newNames } from '../store'
import Modal from './Modal.vue'
import Portrait from './Portrait.vue'

/** 输入角色名：有同名相册就加入，没有就新建 */
const props = defineProps<{ count: number; busy: boolean; also: string; alsoFirst: boolean }>()
const emit = defineEmits<{ close: []; submit: [name: string, also: boolean] }>()
const name = ref('')
const both = ref(props.alsoFirst)

const clean = computed(() => name.value.trim())
/** 已有的相册，加上刚输入、还在等待创建的 */
const known = computed(() => [...new Set([...newNames.value, ...albums.value.map((a) => a.name)])])
const exists = computed(() => known.value.includes(clean.value))
const similar = computed(() => {
  const q = clean.value.toLowerCase()
  if (!q) return newNames.value.slice(0, 6)
  const rank = (n: string) => (n.toLowerCase().startsWith(q) ? 0 : 1)
  return known.value.filter((n) => n !== clean.value && n.toLowerCase().includes(q)).sort((a, b) => rank(a) - rank(b)).slice(0, 6)
})
const submit = () => { if (clean.value && !props.busy) emit('submit', clean.value, !!props.also && both.value) }
// 用输入法选字时的回车不算
const enter = (e: KeyboardEvent) => { if (!e.isComposing) { e.preventDefault(); submit() } }
</script>

<template>
  <Modal v-slot="{ cancel }" class="ef-dialog ask" label="新建角色" :busy="busy" @close="emit('close')">
    <div class="ef-panel ef-form">
      <p class="ef-eyebrow slash">New character</p>
      <h2>新建角色</h2>
      <label class="field"><span>角色名</span><input v-model="name" type="text" placeholder="也就是飞牛里的相册名" maxlength="40" autocomplete="off" autofocus @keydown.enter="enter" /></label>
      <div v-if="similar.length" class="similar">
        <span class="muted small">{{ clean ? '已有相近的，点一下就用它' : '刚新建的' }}</span>
        <button v-for="n in similar" :key="n" type="button" @click="name = n"><Portrait :album="albums.find((a) => a.name === n)" /><b>{{ n }}</b></button>
      </div>
      <label v-if="also" class="both"><input v-model="both" type="checkbox" class="ef-switch" role="switch" /><span>同时加入{{ also }}</span></label>
      <p v-if="!exists" class="tip">新相册会在 30 秒后创建，在那之前可以撤销。之后识别时会自动查找这个角色的其他照片。</p>
      <div class="ef-actions">
        <button type="button" class="ef-btn" :disabled="busy" @click="cancel">取消</button>
        <button type="button" class="ef-btn go" :disabled="!clean" :aria-busy="busy || undefined" @click="submit">
          <span>{{ !clean ? '先输入名字' : exists ? `已有「${clean}」，直接加入` : `新建「${clean}」并加入` }}{{ count > 1 ? `（${count} 张）` : '' }}</span>
        </button>
      </div>
    </div>
  </Modal>
</template>

<style scoped>
.ef-dialog h2 { margin-bottom: 0.9rem; font-size: 1.4rem; }
.similar { display: grid; grid-template-columns: repeat(2, minmax(0, 1fr)); gap: 0.4rem; margin-top: 0.8rem; }
.similar > span { grid-column: 1 / -1; }
.similar button { display: flex; align-items: center; gap: 0.6rem; min-width: 0; padding-right: 0.8rem; background: linear-gradient(-45deg, transparent var(--ef-cut), var(--fill, var(--ef-chip)) calc(var(--ef-cut) + 0.5px)); }
.similar button:hover { --fill: var(--ef-signal); color: var(--ef-on-signal); }
.similar .portrait { flex: none; width: 2.75rem; height: 2.75rem; }
.similar b { min-width: 0; font-size: 0.9rem; line-height: 1.3; overflow-wrap: anywhere; }
.both { display: flex; align-items: center; gap: 0.8rem; margin-top: 1rem; }
.both span { min-width: 0; overflow-wrap: anywhere; }
.ef-dialog .tip { margin: 1rem 0 0; font-size: 0.85rem; }
.ef-actions { flex-wrap: nowrap; }
.go { min-width: 0; }
</style>
