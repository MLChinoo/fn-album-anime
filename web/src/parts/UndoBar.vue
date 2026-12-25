<script setup lang="ts">
import { computed, onUnmounted, ref, watch } from 'vue'
import { api } from '../api'
import { notify, refreshSummary, undos, useKeys, useRun } from '../store'

const now = ref(Date.now())
const timer = setInterval(() => {
  now.value = Date.now()
  undos.value = undos.value.filter((u) => u.until > now.value)
}, 500)
onUnmounted(() => clearInterval(timer))
const last = computed(() => undos.value.at(-1))
watch(last, () => { now.value = Date.now() })
const left = computed(() => (last.value ? Math.ceil((last.value.until - now.value) / 1000) : 0))
const { run, busy } = useRun()

function undo() {
  const u = last.value
  if (!u) return
  void run(async () => {
    const r = typeof u.undo === 'function' ? (await u.undo(), { undone: 1, already_written: 0 })
      : await api<{ undone: number; already_written: number }>('POST', '/review/undo', { batch: u.undo })
    undos.value = undos.value.filter((x) => x !== u)
    if (r.already_written) notify(`${r.already_written} 张已经写入或移走，无法撤销`, 'warn')
    if (r.undone) u.restore()
    await refreshSummary()
  })
}
useKeys((e) => { if (e.key.toLowerCase() === 'z') undo() })
</script>

<template>
  <Transition name="wipe">
    <div v-if="last" :key="last.until" class="ef-toast undo" role="status">
      <span>{{ last.text }}</span>
      <button type="button" class="ef-btn small" :aria-busy="busy || undefined" @click="undo">撤销<span class="num">{{ left }} 秒</span><kbd class="keys">Z</kbd></button>
    </div>
  </Transition>
</template>

<style scoped>
.undo { display: flex; align-items: center; justify-content: space-between; gap: 1.25rem; min-width: min(22rem, 100%); overflow-wrap: anywhere; }
.undo .ef-btn { --fill: #ededed; flex: none; color: #161616; }
.undo .num { font-weight: 500; }
.wipe-enter-active { animation: ef-wipe-in 280ms var(--ef-mech) both; }
.wipe-leave-active { display: none; }
</style>
