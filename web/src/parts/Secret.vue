<script setup lang="ts">
import { ref } from 'vue'
import { vFocus } from '../store'

/** 密码输入框，可以点开看输入的内容 */
defineProps<{ label: string; autocomplete: string; placeholder?: string; autofocus?: boolean }>()
const value = defineModel<string>({ required: true })
const open = ref(false)
</script>

<template>
  <label class="field">
    <span>{{ label }}</span>
    <span class="secret">
      <input v-model="value" v-focus="autofocus" :type="open ? 'text' : 'password'" :autocomplete="autocomplete" :placeholder="placeholder" autocapitalize="off" spellcheck="false" />
      <button type="button" :aria-pressed="open" :aria-label="`显示${label}`" @click="open = !open">{{ open ? '隐藏' : '显示' }}</button>
    </span>
    <slot />
  </label>
</template>

<style scoped>
.secret { position: relative; display: block; }
.ef-form .secret input { padding-right: 3.8rem; }
button { position: absolute; inset: 0 0 0 auto; padding: 0 0.8rem; color: var(--ef-ink-2); font-size: 0.8rem; font-weight: 600; }
button:hover { color: var(--ef-ink); }
.ef-form .field > .secret { font-size: inherit; font-weight: inherit; }
</style>
