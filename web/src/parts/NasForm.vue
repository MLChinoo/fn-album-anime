<script setup lang="ts">
import { NButton, NForm, NFormItem, NInput } from 'naive-ui'
import { ref } from 'vue'
import { api } from '../api'
import { refreshState, store, useRun } from '../store'

const emit = defineEmits<{ done: [] }>()
const { run, busy } = useRun()
const known = store.state?.nas
const url = ref(known?.url ?? '')
const user = ref('')
const password = ref('')
const code = ref('')
const step = ref<'address' | 'login' | 'code'>('address')
const cert = ref<string | null>(null)
/** 之前信任过的证书与现在的不同 */
const changed = ref(false)

const probe = () => run(async () => {
  const r = await api<{ url: string; cert_sha256: string | null }>('POST', '/nas/probe', { url: url.value })
  changed.value = !!known?.cert_sha256 && known.url === r.url && known.cert_sha256 !== r.cert_sha256
  url.value = r.url
  cert.value = r.cert_sha256
  step.value = 'login'
})
async function connected() {
  password.value = code.value = ''
  await refreshState()
  emit('done')
}
const login = () => run(async () => {
  const r = await api<{ need_code?: boolean }>('POST', '/nas/login', { url: url.value, cert_sha256: cert.value, user: user.value, password: password.value })
  if (r.need_code) step.value = 'code'
  else await connected()
})
const verify = () => run(async () => {
  await api('POST', '/nas/verify', { code: code.value })
  await connected()
})
const pretty = (s: string) => s.toUpperCase().match(/.{4}/g)!.join(' ')
</script>

<template>
  <NForm v-if="step === 'address'" @submit.prevent="probe">
    <NFormItem label="飞牛地址" :show-feedback="false">
      <NInput v-model:value="url" placeholder="https://192.168.1.2:5667" :input-props="{ autocomplete: 'url', inputmode: 'url' }" />
    </NFormItem>
    <p class="muted small tip">和你在浏览器里打开飞牛时用的地址一样。</p>
    <NButton type="primary" attr-type="submit" :loading="busy" :disabled="!url.trim()">下一步</NButton>
  </NForm>

  <NForm v-else-if="step === 'login'" @submit.prevent="login">
    <div class="cert small">
      <div class="row"><strong class="grow">{{ url }}</strong><NButton text type="primary" size="small" @click="step = 'address'">修改</NButton></div>
      <template v-if="cert">
        <p v-if="changed" class="bad">证书和上次不同。如果你没有更换过飞牛的证书，请先查明原因，不要继续。</p>
        <p class="muted">证书指纹（SHA-256）。登录后只信任这张证书：</p>
        <code>{{ pretty(cert) }}</code>
      </template>
      <p v-else class="bad">这个地址没有加密，密码可能被同一网络里的人看到。建议改用 https 地址。</p>
    </div>
    <NFormItem label="飞牛用户名"><NInput v-model:value="user" placeholder="" :input-props="{ autocomplete: 'username' }" /></NFormItem>
    <NFormItem label="飞牛密码" :show-feedback="false">
      <NInput v-model:value="password" type="password" show-password-on="click" placeholder="" :input-props="{ autocomplete: 'current-password' }" />
    </NFormItem>
    <p class="muted small tip">密码只用于这次登录，不会保存。</p>
    <NButton type="primary" attr-type="submit" :loading="busy" :disabled="!user || !password">{{ cert ? '信任证书并登录' : '登录' }}</NButton>
  </NForm>

  <NForm v-else @submit.prevent="verify">
    <NFormItem label="两步验证码"><NInput v-model:value="code" placeholder="" autofocus :input-props="{ autocomplete: 'one-time-code', inputmode: 'numeric' }" /></NFormItem>
    <div class="row">
      <NButton type="primary" attr-type="submit" :loading="busy" :disabled="!code.trim()">验证</NButton>
      <NButton quaternary @click="step = 'login'">返回</NButton>
    </div>
  </NForm>
</template>

<style scoped>
.tip { margin: 6px 0 16px; }
.cert { border: 1px solid var(--line); border-radius: 8px; padding: 10px 12px; margin-bottom: 16px; display: grid; gap: 4px; }
.cert code { font-size: 12px; line-height: 1.7; overflow-wrap: anywhere; }
.cert strong { overflow-wrap: anywhere; }
</style>
