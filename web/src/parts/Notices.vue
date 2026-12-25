<script setup lang="ts">
import { hosts, notices } from '../store'
import UndoBar from './UndoBar.vue'

/** 操作结果、错误和撤销。开着弹窗时移到最上面的弹窗里，否则点不到 */
</script>

<template>
  <Teleport defer :to="hosts.at(-1) ?? '#notices'">
    <div class="toasts">
      <TransitionGroup name="wipe">
        <template v-for="n in notices" :key="n.id">
          <p v-if="n.kind === 'done'" class="ef-toast" role="status">{{ n.text }}</p>
          <div v-else class="ef-notice" :data-flag="n.kind === 'error' ? '出错' : '注意'" role="alert">
            <p>{{ n.text }}</p>
            <button type="button" class="x" aria-label="关闭提示" @click="notices = notices.filter((x) => x.id !== n.id)">×</button>
          </div>
        </template>
      </TransitionGroup>
      <UndoBar />
    </div>
  </Teleport>
</template>

<style scoped>
.toasts { display: grid; gap: 0.5rem; justify-items: end; width: max-content; max-width: min(30rem, calc(100vw - 2 * var(--ef-pad))); }
.toasts :deep(.ef-toast) { position: static; max-width: none; margin: 0; }
.ef-notice { overflow-wrap: anywhere; }
/* 不受弹窗里正文样式的影响 */
.toasts p { margin: 0; }
.toasts .ef-notice p { color: var(--ef-ink); }
.toasts p.ef-toast { color: #ededed; }
.x { align-self: center; min-width: 2rem; min-height: 2rem; margin: -0.5rem -0.5rem -0.5rem 0; font-size: 1.2rem; line-height: 1; text-align: center; }
.wipe-enter-active { animation: ef-wipe-in 280ms var(--ef-mech) both; }
.wipe-leave-active { animation: ef-wipe-out 160ms var(--ef-mech) both; }
/* 没有底部操作条的弹窗里，贴着窗口右下角 */
dialog > .toasts { position: fixed; right: var(--ef-pad); bottom: calc(1.25rem + env(safe-area-inset-bottom, 0px)); z-index: 5; animation: none; }
</style>
