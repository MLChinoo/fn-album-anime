<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref, watch } from 'vue'
import { api, type Preview, type Settings, type Update } from '../api'
import { colors, look, themes } from '../look'
import ActionBar from '../parts/ActionBar.vue'
import Closing from '../parts/Closing.vue'
import Confirm from '../parts/Confirm.vue'
import NasForm from '../parts/NasForm.vue'
import NumberField from '../parts/NumberField.vue'
import Secret from '../parts/Secret.vue'
import { eta, num, pad, refreshState, store, time, usePoll, useRun } from '../store'

const { run, busy } = useRun()
const s = ref<Settings | null>(null)
const saved = ref('')
const load = async () => { s.value = await api<Settings>('GET', '/settings'); saved.value = JSON.stringify(s.value) }
onMounted(() => run(load))
const dirty = computed(() => !!s.value && JSON.stringify(s.value) !== saved.value)
const save = () => run(async () => {
  // 暂停状态在任务页切换，不要被这里的旧值覆盖
  const { paused } = await api<Settings>('GET', '/settings')
  await api('PUT', '/settings', { ...s.value, paused })
  await load()
}, '已保存')
const discard = () => { s.value = JSON.parse(saved.value) }
const percent = computed({ get: () => Math.round((s.value?.min_area ?? 0) * 1000) / 10, set: (v) => { s.value!.min_area = v / 100 } })
const similarity = computed({ get: () => Math.round((s.value?.min_similarity ?? 0) * 100), set: (v) => { s.value!.min_similarity = v / 100 } })
const value = (e: Event) => (e.target as HTMLInputElement).value
/** 时间没有填完整时，保留原来的 */
const setWindow = (i: 0 | 1, e: Event) => { if (value(e) && s.value?.window) s.value.window[i] = value(e) }

// ---- 扫描范围和最低相似度：先告诉用户改了会怎样 ----
const day = (d: Date) => `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, '0')}-${String(d.getDate()).padStart(2, '0')}`
const now = new Date()
const presets: [string, string | null][] = [
  ['全部', null], ['今年', `${now.getFullYear()}-01-01`], ['近一年', day(new Date(now.getFullYear() - 1, now.getMonth(), now.getDate()))],
]
const setRange = (since: string | null) => { s.value!.since = since; s.value!.until = null }
const preview = ref<Preview | null>(null)
const previewError = ref('')
/** 按现在选的最低相似度，有多少组要处理 */
const groups = computed(() => {
  const d = preview.value?.duplicates
  if (!d) return ''
  const more = s.value?.find_duplicates && d.total > d.compared + d.failed
  return `按这个值有 ${num(Object.values(d.groups).reduce((a, b) => a + b, 0))} 组要处理${more ? '，还没比对完，可能更多' : ''}。`
})
let asked = 0
let timer = 0
/** 滑块左边填满的部分 */
const filled = (v: number, min: number, max: number) => ({ '--p': (v - min) / (max - min) })
/** 影响数量的几项；其他项可能正改到一半，用已保存的值 */
const counted = computed(() => s.value && JSON.stringify({ since: s.value.since, until: s.value.until, skip_camera: s.value.skip_camera, min_similarity: s.value.min_similarity }))
watch(counted, () => { clearTimeout(timer); timer = window.setTimeout(ask, 150) }) // 拖动滑块时不必每一格都问
async function ask() {
  if (!counted.value) return
  const id = ++asked
  const body = { ...JSON.parse(saved.value), ...JSON.parse(counted.value) }
  const [r, error] = await api<Preview>('POST', '/settings/preview', body).then((r) => [r, ''] as const, (e: Error) => [null, e.message] as const)
  if (id === asked) [preview.value, previewError.value] = [r, error]
}

// ---- 飞牛 ----
const relogin = ref(false)
const disconnecting = ref(false)
const nas = computed(() => store.state?.nas)
const disconnect = () => run(async () => { try { await api('POST', '/nas/disconnect', {}); await refreshState() } finally { disconnecting.value = false } })

// ---- 更新 ----
const update = ref<Update | null>(null)
const poll = usePoll(async () => { update.value = await api<Update>('GET', '/update') }, 3)
const check = () => run(async () => { update.value = await api<Update>('POST', '/update/check', {}) })
const install = (version: string) => run(async () => { await api('POST', '/update/install', { version }); await poll() })
const upload = (e: Event) => {
  const input = e.target as HTMLInputElement
  const file = input.files?.[0]
  input.value = ''
  if (file) void run(() => api('POST', '/update/upload', file), '更新包已通过校验，正在重启')
}
const goingBack = ref(false)
const rollback = () => run(async () => { try { await api('POST', '/update/rollback', {}) } finally { goingBack.value = false } }, '正在退回旧版本')
const downloaded = computed(() => {
  const [got, all] = update.value?.state.progress ?? [0, 0]
  return { percent: all ? Math.floor((got / all) * 100) : 0, text: `${(got / 1048576).toFixed(1)} MB${all ? ` / ${(all / 1048576).toFixed(1)} MB` : ''}` }
})

// ---- 访问密码 ----
const old = ref('')
const fresh = ref('')
const changePassword = () => run(async () => {
  await api('POST', '/password', { password: old.value, new_password: fresh.value })
  old.value = fresh.value = ''
}, '密码已修改，其他设备需要重新登录')
const logout = () => run(async () => { await api('POST', '/logout', {}); await refreshState() })

// ---- 目录 ----
const parts = [['look', '外观'], ['nas', '飞牛连接'], ['recognise', '识别'], ['scan', '扫描'], ['duplicates', '查重'], ['download', '更新下载'], ['version', '版本'], ['password', '访问密码']]
const here = ref('look')
const place = (id: string) => document.getElementById(`set-${id}`)
const jump = (id: string) => place(id)?.scrollIntoView({ behavior: matchMedia('(prefers-reduced-motion: reduce)').matches ? 'auto' : 'smooth' })
function scrolled() {
  const bottom = innerHeight + scrollY >= document.documentElement.scrollHeight - 2
  here.value = (bottom ? parts.at(-1)! : parts.findLast(([id]) => (place(id)?.getBoundingClientRect().top ?? Infinity) < 120) ?? parts[0])[0]
}
onMounted(() => addEventListener('scroll', scrolled, { passive: true }))
onUnmounted(() => removeEventListener('scroll', scrolled))
</script>

<template>
  <div class="wide settings">
    <nav aria-label="设置目录" class="desk">
      <button v-for="([id, name], i) in parts" :key="id" type="button" :aria-current="here === id || undefined" @click="jump(id)"><span class="num">{{ pad(i + 1) }}</span>{{ name }}</button>
    </nav>
    <div class="ef-form all">
      <section id="set-look">
        <h2 class="ef-bar-title">外观</h2>
        <div class="ef-setting"><span><b>深浅</b><small>只影响这台设备，点了马上生效。</small></span>
          <div class="choices" role="radiogroup" aria-label="深浅"><label v-for="(name, id) in themes" :key="id"><input v-model="look.theme" type="radio" name="theme" :value="id" />{{ name }}</label></div>
        </div>
        <div class="ef-setting"><span><b>配色</b><small>冰蓝的底色稍冷，橙的稍暖，其余都一样。</small></span>
          <div class="choices" role="radiogroup" aria-label="配色"><label v-for="(c, id) in colors" :key="id"><input v-model="look.color" type="radio" name="color" :value="id" /><i class="swatch" :class="id" />{{ c.name }}</label></div>
        </div>
      </section>

      <section id="set-nas">
        <h2 class="ef-bar-title">飞牛连接</h2>
        <p v-if="nas?.state === 'ok'">已连接 <b>{{ nas.url }}</b></p>
        <p v-else class="ef-notice"><span>登录已失效，请重新登录。待写入的照片会保留。</span></p>
        <NasForm v-if="relogin || nas?.state === 'expired'" class="narrow" @done="relogin = false" />
        <div v-else class="ef-actions">
          <button type="button" class="ef-btn" @click="relogin = true">重新登录</button>
          <button type="button" class="ef-btn" @click="disconnecting = true">断开连接…</button>
        </div>
      </section>

      <form v-if="s" id="settings-form" novalidate @submit.prevent="save">
        <section id="set-recognise">
          <h2 class="ef-bar-title">识别</h2>
          <label class="ef-setting"><span><b>高把握阈值</b><small>不超过这个值的可以整组确认。越小越准，数量越少。</small></span><span class="slide"><input v-model.number="s.high" type="range" min="0.05" max="0.2" step="0.005" :style="filled(s.high, 0.05, 0.2)" /><output class="num">{{ s.high.toFixed(3) }}</output></span></label>
          <label class="ef-setting"><span><b>待确认阈值</b><small>不超过这个值的需要逐张确认，超过的算未识别。</small></span><span class="slide"><input v-model.number="s.maybe" type="range" min="0.1" max="0.3" step="0.005" :style="filled(s.maybe, 0.1, 0.3)" /><output class="num">{{ s.maybe.toFixed(3) }}</output></span></label>
          <div class="ef-setting"><span><b>人物最小面积</b><small>画面里太小的人物不参与识别，可减少截图误报。</small></span><NumberField v-model="percent" label="人物最小面积" :min="0" :max="50" decimal unit="%" /></div>
          <div class="ef-setting"><span><b>每个角色的参考图</b></span><NumberField v-model="s.references" label="每个角色的参考图" :min="3" :max="60" unit="张" /></div>
          <div class="ef-setting"><span><b>小相册</b><small>少于这个数的相册，照片只逐张确认。</small></span><NumberField v-model="s.small_album" label="小相册" :min="0" :max="100" unit="张" /></div>
          <label class="ef-setting"><span><b>跳过相机照片</b><small>HEIC 和相机 RAW 基本都是实拍。</small></span><input v-model="s.skip_camera" type="checkbox" role="switch" class="ef-switch" /></label>
        </section>

        <section id="set-scan">
          <h2 class="ef-bar-title">扫描</h2>
          <div class="ef-setting top"><span><b>照片日期范围</b><small>按飞牛里显示的日期，含首尾两天。只限制要归类的照片，参考图不受影响；范围外未审核的照片会隐藏，放宽后恢复。</small></span>
            <div class="dates">
              <div class="pair"><input type="date" aria-label="最早" :value="s.since ?? ''" @change="s.since = value($event) || null" />到<input type="date" aria-label="最新" :value="s.until ?? ''" @change="s.until = value($event) || null" /></div>
              <div class="choices"><button v-for="[name, since] in presets" :key="name" type="button" :aria-pressed="s.since === since && !s.until" @click="setRange(since)">{{ name }}</button></div>
            </div>
          </div>
          <p v-if="previewError" class="ef-notice" data-flag="出错">{{ previewError }}</p>
          <p v-else-if="preview" class="effect">范围内有 {{ num(preview.unsorted) }} 张未归类照片，{{ preview.pending ? `${num(preview.pending)} 张还没识别` : '都已识别' }}<template v-if="eta(preview.pending, preview.seconds_per_photo)">，{{ eta(preview.pending, preview.seconds_per_photo) }}</template>。</p>
          <div class="ef-setting"><span><b>检查新照片</b></span><NumberField v-model="s.scan_hours" label="检查新照片" before="每" :min="1" :max="168" unit="小时" /></div>
          <label class="ef-setting"><span><b>只在指定时段识别</b></span><input type="checkbox" role="switch" class="ef-switch" :checked="!!s.window" @change="s.window = s.window ? null : ['23:00', '07:00']" /></label>
          <div v-if="s.window" class="ef-setting"><span><b>识别时段</b></span><div class="pair"><input type="time" aria-label="开始" :value="s.window[0]" @change="setWindow(0, $event)" />到<input type="time" aria-label="结束" :value="s.window[1]" @change="setWindow(1, $event)" /></div></div>
          <div class="ef-setting"><span><b>识别线程</b><small>N100 建议用 2。</small></span><NumberField v-model="s.threads" label="识别线程" :min="1" :max="8" unit="个" /></div>
        </section>

        <section id="set-duplicates">
          <h2 class="ef-bar-title">查重</h2>
          <label class="ef-setting"><span><b>自动查重</b><small>识别完成后查找重复和相似的照片。范围跟随上面的“照片日期范围”和“跳过相机照片”，包括已归类的照片。</small></span><input v-model="s.find_duplicates" type="checkbox" role="switch" class="ef-switch" /></label>
          <label class="ef-setting"><span><b>最低相似度</b><small>低于 {{ similarity }}% 的不显示。{{ groups }}调低能多找到一些，也更容易混进不同的图片。</small></span><span class="slide"><input v-model.number="similarity" type="range" min="60" max="99" step="1" :style="filled(similarity, 60, 99)" /><output class="num">{{ similarity }}%</output></span></label>
          <label class="ef-setting"><span><b>保留相册归类</b><small>删除前，先让保留的照片加入被删照片所在的相册；加入成功后才删除。</small></span><input v-model="s.inherit_albums" type="checkbox" role="switch" class="ef-switch" /></label>
          <label class="ef-setting"><span><b>每组至少留一张</b><small>关闭后可以把整组照片都移到回收站，每次仍会再确认。</small></span><input v-model="s.keep_one" type="checkbox" role="switch" class="ef-switch" /></label>
        </section>

        <section id="set-download">
          <h2 class="ef-bar-title">更新下载</h2>
          <label class="ef-setting"><span><b>代理</b></span><input v-model="s.proxy" type="text" class="text" placeholder="http://192.168.1.2:7890" autocomplete="off" autocapitalize="off" spellcheck="false" /></label>
          <label class="ef-setting"><span><b>GitHub 镜像</b></span><input v-model="s.mirror" type="text" class="text" placeholder="https://镜像地址/" autocomplete="off" autocapitalize="off" spellcheck="false" /></label>
        </section>
      </form>

      <section v-if="update" id="set-version">
        <h2 class="ef-bar-title">版本</h2>
        <div class="now"><b class="version">{{ update.current }}</b>
          <p v-if="!update.configured" class="muted">这个版本没有设置发布仓库，只能用更新包升级。</p>
          <p v-else-if="!update.state.installing && !update.state.available && update.state.checked_at && !update.state.check_error" class="muted">已是最新版本（{{ time(update.state.checked_at) }} 检查）。</p>
        </div>
        <div v-if="update.state.installing" class="ef-progress"><span>正在下载并校验，完成后会自动重启。</span><span class="ef-field">{{ downloaded.text }}</span><i :style="{ '--p': downloaded.percent / 100 }" /></div>
        <div v-else-if="update.state.available" class="ef-panel fresh">
          <h3>有新版本 {{ update.state.available.version }}</h3>
          <p class="notes">{{ update.state.available.notes }}</p>
          <p v-if="update.state.available.needs_image" class="ef-notice"><span>这个版本需要先更新 Docker 镜像，不能在这里安装。</span></p>
          <button v-else type="button" class="ef-btn go" :aria-busy="busy || undefined" @click="install(update.state.available.version)">更新到 {{ update.state.available.version }}</button>
        </div>
        <p v-if="update.state.check_error" class="ef-notice" data-flag="出错"><span>检查更新失败：{{ update.state.check_error }}</span></p>
        <p v-if="update.state.install_error" class="ef-notice" data-flag="出错"><span>更新失败，仍在使用当前版本：{{ update.state.install_error }}</span></p>
        <p v-if="update.last_failure" class="ef-notice" data-flag="出错"><span>上次更新后无法正常启动，已自动恢复到之前的版本。</span></p>
        <div class="ef-actions">
          <button v-if="update.configured" type="button" class="ef-btn" :disabled="update.state.installing" :aria-busy="busy || undefined" @click="check">检查更新</button>
          <label class="ef-btn file"><input type="file" accept=".gz,.tgz" :disabled="busy" @change="upload" />上传更新包</label>
          <button v-if="update.rollback" type="button" class="ef-btn" @click="goingBack = true">退回 {{ update.rollback }}…</button>
        </div>
      </section>

      <section id="set-password">
        <h2 class="ef-bar-title">访问密码</h2>
        <form class="narrow" @submit.prevent="changePassword">
          <Secret v-model="old" label="当前密码" autocomplete="current-password" />
          <Secret v-model="fresh" label="新密码" autocomplete="new-password" placeholder="至少 8 个字符" />
          <div class="ef-actions"><button type="submit" class="ef-btn" :disabled="!old || fresh.length < 8" :aria-busy="busy || undefined">修改密码</button><button type="button" class="ef-btn" @click="logout">退出登录</button></div>
        </form>
      </section>
      <p class="muted small">界面样式仅限非商业用途。<a href="/licenses.txt" target="_blank" class="link">开源许可</a></p>
    </div>

    <ActionBar v-if="dirty" label="有未保存的改动">
      <button type="button" class="ef-btn" :disabled="busy" @click="discard">放弃</button>
      <button type="submit" form="settings-form" class="ef-btn go" :aria-busy="busy || undefined">保存设置</button>
    </ActionBar>
    <Closing><Confirm v-if="disconnecting" title="断开飞牛连接？" action="断开" :busy="busy" @close="disconnecting = false" @confirm="disconnect"><p>断开后停止识别和写入，已有的识别结果会保留。</p></Confirm></Closing>
    <Closing><Confirm v-if="goingBack" :title="`退回 ${update?.rollback}？`" action="退回" :busy="busy" @close="goingBack = false" @confirm="rollback"><p>会重启并改用旧版本，审核记录会保留。</p></Confirm></Closing>
  </div>
</template>

<style scoped>
.settings { display: grid; grid-template-columns: 11rem minmax(0, 52rem); gap: 3rem; align-items: start; }
nav { position: sticky; top: 5.5rem; display: grid; max-height: calc(100dvh - 11rem); overflow-y: auto; scrollbar-width: thin; }
nav button { display: flex; align-items: center; gap: 0.8rem; min-height: 2.4rem; padding: 0 1.2rem 0 0.7rem; border-bottom: 1px solid var(--ef-rule); font-weight: 600; }
nav .num { color: var(--ef-ink-2); font-size: 0.75rem; }
nav button:hover { background: var(--ef-chip); }
nav [aria-current] { background: linear-gradient(-45deg, transparent var(--ef-cut), var(--ef-signal) calc(var(--ef-cut) + 0.5px)); border-color: transparent; color: var(--ef-on-signal); }
nav [aria-current]:hover { background-color: transparent; }
nav [aria-current] .num { color: inherit; }
.all, #settings-form { display: grid; grid-template-columns: minmax(0, 1fr); gap: 2.5rem; }
section { scroll-margin-top: 0.75rem; }
.ef-bar-title { margin-bottom: 0.4rem; }
.ef-setting { gap: 0.6rem 2rem; }
.ef-setting small { font-size: 0.82rem; }
.ef-setting.top { align-items: start; }
label.ef-setting { cursor: pointer; }
#set-nas, #set-version { display: grid; grid-template-columns: minmax(0, 1fr); gap: 1rem; }
#set-nas .ef-bar-title, #set-version .ef-bar-title { margin-bottom: 0; }
.narrow { display: grid; gap: 1rem; max-width: 26rem; margin-top: 0.6rem; }
.choices button { min-height: 2.25rem; padding: 0 0.8rem; border: 1px solid var(--ef-ink-2); font-size: 0.9rem; font-weight: 600; }
.choices button:hover { border-color: var(--ef-ink); }
.choices button[aria-pressed='true'] { border-color: var(--ef-ink); background: var(--ef-ink); color: var(--ef-panel); }
.swatch { width: 0.9rem; height: 0.9rem; outline: 1px solid var(--ef-ink-2); background: #fffa00; }
.ice { background: #7de6ff; } .amber { background: #ffb31f; } .lime { background: #b8ff3d; }
.slide { display: flex; align-items: center; gap: 1rem; width: 19rem; }
.slide output { min-width: 3.2rem; font-size: 1.15rem; font-weight: 700; text-align: right; }
.pair { display: flex; align-items: center; gap: 0.6rem; white-space: nowrap; }
.ef-form .pair input { width: 9.5rem; font-variant-numeric: tabular-nums; }
.ef-form .pair input[type='time'] { width: 7rem; }
.dates { display: grid; gap: 0.6rem; }
.effect { padding: 0.7rem 0; border-bottom: 1px solid var(--ef-rule); font-weight: 600; }
.ef-form .text { width: 19rem; }
.now { display: flex; flex-wrap: wrap; align-items: baseline; gap: 0.3rem 1.2rem; }
.version { font-size: 2.8rem; font-stretch: var(--ef-wide); font-weight: 800; line-height: 1.1; letter-spacing: -0.02em; }
.fresh { display: grid; justify-items: start; gap: 0.8rem; }
.fresh h3 { font-size: 1.15rem; font-weight: 800; }
.notes { white-space: pre-wrap; overflow-wrap: anywhere; }
.ef-notice span { min-width: 0; overflow-wrap: anywhere; }
.file input { position: absolute; width: 1px; height: 1px; opacity: 0; }
.file:has(:focus-visible) { outline: 2px solid var(--ef-ink); outline-offset: -4px; }
@media (max-width: 960px) { .settings { grid-template-columns: 8.5rem minmax(0, 1fr); gap: 2rem; } }
@media (max-width: 719px) {
  .settings { display: block; }
  .all, #settings-form { gap: 1.9rem; }
  .ef-setting:has(> :is(.slide, .dates, .text, .pair, .choices)) { flex-wrap: wrap; }
  .ef-setting:has(> :is(.slide, .dates, .text, .pair, .choices)) > :first-child { flex-basis: 100%; }
  .slide, .ef-form .text, .dates { width: 100%; }
  .ef-form .pair input[type='date'] { flex: 1; width: 0; }
}
</style>
