<script setup lang="ts">
import { computed, ref } from 'vue'
import { api } from '../api'
import NasForm from '../parts/NasForm.vue'
import Secret from '../parts/Secret.vue'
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
  <div class="gate" :class="{ last: step === 'albums' }">
    <div class="title">
      <p class="ef-eyebrow slash">Photos by character</p>
      <h1><span>相册</span><span>角色归类</span></h1>
      <ol v-if="step !== 'login'">
        <li v-for="([id, name], i) in steps" :key="id" :aria-current="id === step ? 'step' : undefined"><b>{{ i + 1 }}</b>{{ name }}</li>
      </ol>
    </div>
    <Albums v-if="step === 'albums'" first />
    <section v-else class="ef-panel form">
      <template v-if="step === 'nas'">
        <h2>连接飞牛</h2>
        <p class="muted">用来读取照片，以及把你确认过的照片加入相册。</p>
        <NasForm />
      </template>
      <form v-else-if="step === 'login'" class="ef-form" @submit.prevent="send('/login')">
        <h2>登录</h2>
        <Secret v-model="password" label="访问密码" autocomplete="current-password" autofocus />
        <button type="submit" class="ef-btn go" :disabled="!password" :aria-busy="busy || undefined">登录</button>
      </form>
      <form v-else class="ef-form" @submit.prevent="send('/setup')">
        <h2>设置访问密码</h2>
        <p class="muted">以后打开这个网页需要输入它。请不要和飞牛密码相同。</p>
        <Secret v-model="password" label="访问密码" autocomplete="new-password" placeholder="至少 8 个字符" />
        <Secret v-model="again" label="再输入一次" autocomplete="new-password" />
        <p v-if="problem" class="ef-notice" role="status">{{ problem }}</p>
        <button type="submit" class="ef-btn go" :disabled="!again || !!problem" :aria-busy="busy || undefined">继续</button>
      </form>
    </section>
  </div>
</template>

<style scoped>
.gate { flex: 1; display: grid; grid-template-columns: minmax(0, 1fr) minmax(0, 26rem); align-items: center; gap: clamp(2rem, 6vw, 6rem); width: 100%; max-width: 74rem; margin: 0 auto; padding: 2rem var(--ef-pad); }
h1 { display: grid; margin-top: 0.6rem; font-size: clamp(3rem, 8.6vw, 7rem); font-weight: 900; line-height: 1.08; letter-spacing: -0.02em; }
/* 空心字：先描边再填底色，盖住笔画相交处的线 */
h1 span:first-child { color: var(--ef-paper); -webkit-text-stroke: 4px var(--ef-ink); paint-order: stroke fill; }
ol { display: grid; gap: 0.4rem; max-width: 20rem; margin-top: 2rem; }
li { display: flex; align-items: center; gap: 0.9rem; padding: 0.35rem 1.2rem 0.35rem 0.7rem; color: var(--ef-ink-2); font-weight: 600; }
li b { width: 1.4rem; font-size: 1.5rem; font-stretch: var(--ef-wide); font-weight: 800; line-height: 1; text-align: center; }
li[aria-current] { background: linear-gradient(-45deg, transparent var(--ef-cut), var(--ef-signal) calc(var(--ef-cut) + 0.5px)); color: var(--ef-on-signal); }
.form { padding: 1.6rem 1.5rem 1.5rem; }
.form, form { display: grid; grid-template-columns: minmax(0, 1fr); gap: 1rem; }
h2 { font-size: 1.5rem; font-weight: 800; }
h2 + p { margin-top: -0.6rem; }
form > .ef-btn { padding-block: 0.8rem; }
/* 选相册需要整页的宽度 */
.last { flex: none; display: block; max-width: none; padding: 0; }
.last .title { display: flex; align-items: center; justify-content: space-between; gap: 1rem 2rem; padding: 1rem var(--ef-pad) 0; }
.last .title > :not(ol) { display: none; }
.last ol { display: flex; flex-wrap: wrap; max-width: none; margin: 0; }
@media (max-width: 860px) {
  .gate { grid-template-columns: minmax(0, 32rem); align-content: start; justify-content: center; gap: 1.5rem; }
  h1 { display: block; font-size: clamp(2.2rem, 11vw, 4rem); }
  h1 span:first-child { -webkit-text-stroke-width: 3px; }
  ol { display: flex; flex-wrap: wrap; gap: 0.3rem; max-width: none; margin-top: 1rem; }
  li { gap: 0.5rem; padding: 0.2rem 0.9rem 0.2rem 0.5rem; font-size: 0.85rem; }
  li b { width: auto; font-size: 1.1rem; }
}
</style>
