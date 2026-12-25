<script setup lang="ts">
/** 包住带 v-if 的弹窗：收起时先播完动画，再从网页里移除 */
async function leave(el: Element, done: () => void) {
  const dialog = el as HTMLDialogElement
  if (dialog.open) {
    dialog.classList.add('is-closing')
    // 只等会结束的动画，而且最多半秒：无论如何都要能关掉
    const playing = dialog.getAnimations({ subtree: true }).filter((a) => a.effect?.getComputedTiming().endTime !== Infinity)
    await Promise.race([Promise.allSettled(playing.map((a) => a.finished)), new Promise((r) => setTimeout(r, 500))])
    dialog.close()
  }
  done()
}
</script>

<template>
  <Transition :css="false" @leave="leave"><slot /></Transition>
</template>
