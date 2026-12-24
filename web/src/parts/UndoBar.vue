<script setup lang="ts">
import { NButton, useMessage } from 'naive-ui'
import { computed, onMounted, onUnmounted, ref } from 'vue'
import { api } from '../api'
import { refreshSummary, typing, undos, useRun } from '../store'

const now = ref(Date.now())
const timer = setInterval(() => {
  now.value = Date.now()
  undos.value = undos.value.filter((u) => u.until > now.value)
}, 500)
const last = computed(() => undos.value.at(-1))
const left = computed(() => (last.value ? Math.ceil((last.value.until - now.value) / 1000) : 0))
const { run, busy } = useRun()
const message = useMessage()

function undo() {
  const u = last.value
  if (!u) return
  void run(async () => {
    const r = typeof u.undo === 'function' ? (await u.undo(), { undone: 1, already_written: 0 })
      : await api<{ undone: number; already_written: number }>('POST', '/review/undo', { batch: u.undo })
    undos.value = undos.value.filter((x) => x !== u)
    if (r.already_written) message.warning(`${r.already_written} 张已经写入或移走，无法撤销`)
    if (r.undone) u.restore()
    await refreshSummary()
  })
}
const key = (e: KeyboardEvent) => { if (e.key.toLowerCase() === 'z' && !typing(e)) undo() }
onMounted(() => addEventListener('keydown', key))
onUnmounted(() => { clearInterval(timer); removeEventListener('keydown', key) })
</script>

<template>
  <!-- 放在最外层，全屏对比时也能用 -->
  <Teleport to="body">
    <div v-if="last" class="undo" role="status">
      <span class="grow">{{ last.text }}</span>
      <NButton size="small" type="primary" :loading="busy" @click="undo">撤销<span class="num">（{{ left }}）</span></NButton>
      <kbd class="keys">Z</kbd>
    </div>
  </Teleport>
</template>

<style scoped>
.undo {
  position: fixed; z-index: 40; left: 20px; bottom: 20px; width: max-content; max-width: min(420px, calc(100vw - 28px));
  display: flex; align-items: center; gap: 12px; padding: 10px 14px; border-radius: 10px;
  background: var(--panel); border: 1px solid var(--line); box-shadow: 0 6px 24px rgb(0 0 0 / .18);
}
/* 全屏对比时放在标题栏中间，避免挡住按钮 */
:global(body:has(> .compare) > .undo) { left: 50%; bottom: auto; top: 6px; padding: 5px 12px; transform: translateX(-50%); box-shadow: none; }
/* 手机上盖住标题栏，避免挡住底部的操作按钮 */
@media (max-width: 720px) { .undo { inset: 0 0 auto; width: auto; max-width: none; height: var(--bar); border-radius: 0; border-width: 0 0 1px; box-shadow: none; }
  :global(body:has(> .compare) > .undo) { left: 0; top: var(--bar); transform: none; } }
</style>
