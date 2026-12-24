<script setup lang="ts">
import { NButton, NCheckbox, NInput, NModal } from 'naive-ui'
import { computed, ref, watch } from 'vue'
import type { Album } from '../api'
import { newNames } from '../store'

/** 输入角色名：有同名相册就加入，没有就新建 */
const props = defineProps<{ show: boolean; count: number; albums: Album[]; busy: boolean; also: string; alsoFirst: boolean }>()
const emit = defineEmits<{ close: []; submit: [name: string, also: boolean] }>()
const name = ref('')
const both = ref(false)
watch(() => props.show, (s) => { if (s) [name.value, both.value] = ['', props.alsoFirst] })

const clean = computed(() => name.value.trim())
/** 已有的相册，加上刚输入、还在等待创建的 */
const known = computed(() => [...new Set([...newNames.value, ...props.albums.map((a) => a.name)])])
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
  <NModal :show="show" preset="card" title="新建角色" style="width: min(440px, calc(100vw - 28px))" :mask-closable="!busy"
    @close="emit('close')" @mask-click="emit('close')" @esc="emit('close')">
    <div class="stack">
      <NInput v-model:value="name" placeholder="角色名，也就是飞牛里的相册名" :maxlength="40" :input-props="{ 'aria-label': '角色名' }" autofocus @keydown.enter="enter" />
      <div v-if="similar.length" class="row like">
        <span class="muted small">{{ clean ? '已有相近的：' : '刚新建的：' }}</span>
        <NButton v-for="n in similar" :key="n" size="small" @click="name = n">{{ n }}</NButton>
      </div>
      <NCheckbox v-if="also" v-model:checked="both">同时加入{{ also }}</NCheckbox>
      <NButton type="primary" size="large" block :disabled="!clean" :loading="busy" @click="submit">
        <span class="cut">{{ !clean ? '先输入名字' : exists ? `已有「${clean}」，直接加入` : `新建「${clean}」并加入` }}{{ count > 1 ? `（${count} 张）` : '' }}</span>
      </NButton>
      <p v-if="!exists" class="muted small">新相册会在 30 秒后创建，在那之前可以撤销。之后识别时会自动查找这个角色的其他照片。</p>
    </div>
  </NModal>
</template>

<style scoped>
.like { gap: 6px; }
.cut { overflow: hidden; text-overflow: ellipsis; }
</style>
