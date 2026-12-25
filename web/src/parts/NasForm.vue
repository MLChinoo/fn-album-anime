<script setup lang="ts">
import { ref } from 'vue'
import { api } from '../api'
import { refreshState, store, useRun, vFocus } from '../store'
import Secret from './Secret.vue'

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
  <form v-if="step === 'address'" class="ef-form" @submit.prevent="probe">
    <label class="field">
      <span>飞牛地址</span><input v-model="url" type="text" placeholder="https://192.168.1.2:5667" autocomplete="url" inputmode="url" autocapitalize="off" spellcheck="false" />
      <small>和你在浏览器里打开飞牛时用的地址一样。</small>
    </label>
    <div class="ef-actions"><button type="submit" class="ef-btn go" :disabled="!url.trim()" :aria-busy="busy || undefined">下一步</button></div>
  </form>

  <form v-else-if="step === 'login'" class="ef-form" @submit.prevent="login">
    <div class="cert">
      <div class="address"><b>{{ url }}</b><button type="button" class="ef-btn small" @click="step = 'address'">修改</button></div>
      <template v-if="cert">
        <p v-if="changed" class="ef-notice"><span>证书和上次不同。如果你没有更换过飞牛的证书，请先查明原因，不要继续。</span></p>
        <p class="muted">证书指纹（SHA-256）。登录后只信任这张证书：</p>
        <code>{{ pretty(cert) }}</code>
      </template>
      <p v-else class="ef-notice"><span>这个地址没有加密，密码可能被同一网络里的人看到。建议改用 https 地址。</span></p>
    </div>
    <label class="field"><span>飞牛用户名</span><input v-model="user" type="text" autocomplete="username" autocapitalize="off" spellcheck="false" /></label>
    <Secret v-model="password" label="飞牛密码" autocomplete="current-password"><small>密码只用于这次登录，不会保存。</small></Secret>
    <div class="ef-actions"><button type="submit" class="ef-btn go" :disabled="!user || !password" :aria-busy="busy || undefined">{{ cert ? '信任证书并登录' : '登录' }}</button></div>
  </form>

  <form v-else class="ef-form" @submit.prevent="verify">
    <label class="field"><span>两步验证码</span><input v-model="code" v-focus type="text" autocomplete="one-time-code" inputmode="numeric" /></label>
    <div class="ef-actions">
      <button type="button" class="ef-btn" @click="step = 'login'">返回</button>
      <button type="submit" class="ef-btn go" :disabled="!code.trim()" :aria-busy="busy || undefined">验证</button>
    </div>
  </form>
</template>

<style scoped>
form { display: grid; grid-template-columns: minmax(0, 1fr); gap: 1rem; }
.cert { display: grid; grid-template-columns: minmax(0, 1fr); gap: 0.4rem; padding-block: 0.8rem; border-block: 1px solid var(--ef-rule); font-size: 0.85rem; }
.address { display: flex; align-items: center; justify-content: space-between; gap: 1rem; font-size: 1rem; }
.address b { min-width: 0; overflow-wrap: anywhere; }
code { font-size: 0.78rem; line-height: 1.7; overflow-wrap: anywhere; }
.ef-notice span { min-width: 0; }
</style>
