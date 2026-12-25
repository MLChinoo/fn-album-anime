<script setup lang="ts">
import { store, time } from '../store'
</script>

<template>
  <ul v-if="store.tasks?.last_scan" class="ef-facts ef-field">
    <li>上次扫描 {{ time(store.tasks.last_scan) }}</li>
    <li v-if="store.tasks.next_scan">下次扫描 {{ time(store.tasks.next_scan) }}</li>
  </ul>
</template>

<style scoped>
/* 比套件里的间隔小一点，360 宽的手机上也能放在一行 */
li { margin: 0 calc(0.6rem + 1px) 0 calc(-0.6rem - 1px); padding: 0 0.6rem; }
</style>
