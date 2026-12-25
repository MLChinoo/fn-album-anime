<script setup lang="ts">
/** 数字输入。输入过程中只采用范围内的值，离开时把超出范围的改成最近的允许值 */
const props = defineProps<{ min: number; max: number; label: string; before?: string; unit?: string; decimal?: boolean }>()
const value = defineModel<number>({ required: true })
const read = (e: Event) => (e.target as HTMLInputElement).valueAsNumber
const fits = (n: number) => n >= props.min && n <= props.max && (props.decimal || Number.isInteger(n))
function settle(e: Event) {
  const n = read(e)
  if (!Number.isNaN(n)) value.value = Math.min(Math.max(props.decimal ? n : Math.round(n), props.min), props.max)
  ;(e.target as HTMLInputElement).value = String(value.value)
}
</script>

<template>
  <span class="number">
    {{ before }}<input type="number" :inputmode="decimal ? 'decimal' : 'numeric'" :min="min" :max="max" :step="decimal ? 'any' : 1" :value="value" :aria-label="label" @input="fits(read($event)) && (value = read($event))" @change="settle" />{{ unit }}
  </span>
</template>

<style scoped>
.number { display: flex; align-items: center; gap: 0.6em; white-space: nowrap; }
.ef-form input[type='number'] { width: 5.5rem; font-stretch: var(--ef-wide); font-weight: 600; text-align: right; font-variant-numeric: tabular-nums; }
</style>
