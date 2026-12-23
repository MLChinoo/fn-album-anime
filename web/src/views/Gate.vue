<script setup lang="ts">
import { NButton, NForm, NFormItem, NInput } from 'naive-ui'
import { computed, ref } from 'vue'
import { api } from '../api'
import NasForm from '../parts/NasForm.vue'
import { refreshState, store, useRun } from '../store'
import Albums from './Albums.vue'

const { run, busy } = useRun()
const password = ref('')
const again = ref('')
const step = computed(() => {
  const s = store.state!
  if (!s.has_password) return 'password'
  if (!s.logged_in) return 'login'
  return s.nas?.state === 'none' ? 'nas' : 'albums'
})
const steps = [['password', '设置访问密码'], ['nas', '连接飞牛'], ['albums', '选择角色相册']]
const problem = computed(() => {
  if (password.value && password.value.length < 8) return '至少 8 个字符'
  return again.value && again.value !== password.value ? '两次输入不一致' : ''
})
const send = (path: string) => run(async () => {
  await api('POST', path, { password: password.value })
  password.value = again.value = ''
  await refreshState()
})
</script>

<template>
  <div :class="step === 'albums' ? 'wide' : 'gate'">
    <ol v-if="step !== 'login'" class="steps small">
      <li v-for="([id, name], i) in steps" :key="id" :aria-current="id === step ? 'step' : undefined"><span class="num">{{ i + 1 }}</span>{{ name }}</li>
    </ol>
    <Albums v-if="step === 'albums'" first />
    <section v-else class="panel box">
      <template v-if="step === 'nas'">
        <h1>连接飞牛</h1>
        <p class="muted">用来读取照片，以及把你确认过的照片加入相册。</p>
        <NasForm />
      </template>
      <template v-else-if="step === 'login'">
        <h1>相册角色归类</h1>
        <NForm @submit.prevent="send('/login')">
          <NFormItem label="访问密码">
            <NInput v-model:value="password" type="password" show-password-on="click" placeholder="" autofocus :input-props="{ autocomplete: 'current-password' }" />
          </NFormItem>
          <NButton type="primary" attr-type="submit" block :loading="busy" :disabled="!password">登录</NButton>
        </NForm>
      </template>
      <template v-else>
        <h1>设置访问密码</h1>
        <p class="muted">以后打开这个网页需要输入它。请不要和飞牛密码相同。</p>
        <NForm @submit.prevent="send('/setup')">
          <NFormItem label="访问密码">
            <NInput v-model:value="password" type="password" show-password-on="click" placeholder="至少 8 个字符" :input-props="{ autocomplete: 'new-password' }" />
          </NFormItem>
          <NFormItem label="再输入一次" :feedback="problem" :validation-status="problem ? 'error' : undefined">
            <NInput v-model:value="again" type="password" show-password-on="click" placeholder="" :input-props="{ autocomplete: 'new-password' }" />
          </NFormItem>
          <NButton type="primary" attr-type="submit" :loading="busy" :disabled="!again || !!problem">继续</NButton>
        </NForm>
      </template>
    </section>
  </div>
</template>

<style scoped>
.gate { max-width: 460px; margin: 0 auto; padding: min(12vh, 100px) 16px 40px; }
.box { padding: 26px 26px 28px; display: grid; gap: 14px; }
.steps { list-style: none; display: flex; flex-wrap: wrap; gap: 6px 20px; padding: 0; margin: 0 0 18px; color: var(--muted); }
.steps li { display: flex; align-items: center; gap: 7px; }
.steps span { width: 20px; line-height: 20px; border-radius: 10px; text-align: center; background: var(--hole); }
.steps [aria-current] { color: var(--text); font-weight: 600; }
.steps [aria-current] span { background: var(--accent); color: var(--panel); }
</style>
