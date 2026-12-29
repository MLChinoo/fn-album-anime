<script setup lang="ts">
import { store, time } from '../store'

/** next：也显示下次完整扫描的时间 */
defineProps<{ next?: boolean }>()
/** 今天的只写钟点 */
const when = (s: number) => time(s).replace(`${time(Date.now() / 1000).split(' ')[0]} `, '')
</script>

<template>
  <ul v-if="store.tasks?.last_scan" class="ef-facts ef-field">
    <li>上次扫描 {{ when(store.tasks.looked_at ?? store.tasks.last_scan) }}</li>
    <li v-if="next && store.tasks.next_scan">下次完整扫描 {{ when(store.tasks.next_scan) }}</li>
  </ul>
</template>

<style scoped>
/* 比套件里的间隔小一点，360 宽的手机上也能放在一行 */
li { margin: 0 calc(0.6rem + 1px) 0 calc(-0.6rem - 1px); padding: 0 0.6rem; }
</style>
