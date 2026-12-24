<script setup lang="ts">
import { NButton, NDatePicker, NForm, NFormItem, NInput, NInputNumber, NPopconfirm, NProgress, NSlider, NSwitch, NTimePicker } from 'naive-ui'
import { computed, onMounted, ref, watch } from 'vue'
import { api, type Preview, type Settings, type Update } from '../api'
import NasForm from '../parts/NasForm.vue'
import { eta, num, refreshState, store, time, usePoll, useRun } from '../store'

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
const percent = computed({ get: () => Math.round((s.value?.min_area ?? 0) * 1000) / 10, set: (v) => { s.value!.min_area = (v ?? 0) / 100 } })
const similarity = computed({ get: () => Math.round((s.value?.min_similarity ?? 0) * 100), set: (v) => { s.value!.min_similarity = v / 100 } })
const setWindow = (i: 0 | 1, v: string | null) => { if (v && s.value?.window) s.value.window[i] = v }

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
const nas = computed(() => store.state?.nas)
const disconnect = () => run(async () => { await api('POST', '/nas/disconnect', {}); await refreshState() })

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
const rollback = () => run(() => api('POST', '/update/rollback', {}), '正在退回旧版本')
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
</script>

<template>
  <div class="wide stack">
    <section class="panel box">
      <h2>飞牛连接</h2>
      <p v-if="nas?.state === 'ok'">已连接 {{ nas.url }}</p>
      <p v-else class="bad">登录已失效，请重新登录。待写入的照片会保留。</p>
      <NasForm v-if="relogin || nas?.state === 'expired'" class="narrow" @done="relogin = false" />
      <div v-else class="row">
        <NButton @click="relogin = true">重新登录</NButton>
        <NPopconfirm @positive-click="disconnect"><template #trigger><NButton quaternary>断开连接</NButton></template>断开后停止识别和写入，已有的识别结果会保留。</NPopconfirm>
      </div>
    </section>

    <NForm v-if="s" class="panel box" label-placement="left" label-width="150" label-align="left" @submit.prevent="save">
      <h2>识别</h2>
      <NFormItem label="高把握阈值"><div class="field"><NSlider v-model:value="s.high" :min="0.05" :max="0.2" :step="0.005" /><span class="muted small">不超过 {{ s.high.toFixed(3) }} 的可以整组确认。越小越准，数量越少。</span></div></NFormItem>
      <NFormItem label="待确认阈值"><div class="field"><NSlider v-model:value="s.maybe" :min="0.1" :max="0.3" :step="0.005" /><span class="muted small">不超过 {{ s.maybe.toFixed(3) }} 的需要逐张确认，超过的算未识别。</span></div></NFormItem>
      <NFormItem label="人物最小面积"><div class="field"><NInputNumber v-model:value="percent" :min="0" :max="50" :step="1" class="n"><template #suffix>%</template></NInputNumber><span class="muted small">画面里太小的人物不参与识别，可减少截图误报。</span></div></NFormItem>
      <NFormItem label="每个角色的参考图"><div class="field"><NInputNumber v-model:value="s.references" :min="3" :max="60" class="n"><template #suffix>张</template></NInputNumber></div></NFormItem>
      <NFormItem label="小相册"><div class="field"><NInputNumber v-model:value="s.small_album" :min="0" :max="100" class="n"><template #suffix>张</template></NInputNumber><span class="muted small">少于这个数的相册，照片只逐张确认。</span></div></NFormItem>
      <NFormItem label="跳过相机照片"><div class="field"><NSwitch v-model:value="s.skip_camera" /><span class="muted small">HEIC 和相机 RAW 基本都是实拍。</span></div></NFormItem>
      <h2>扫描</h2>
      <NFormItem label="照片日期范围">
        <div class="field">
          <div class="row dates">
            <NDatePicker v-model:formatted-value="s.since" type="date" value-format="yyyy-MM-dd" clearable placeholder="最早" class="d" />
            到
            <NDatePicker v-model:formatted-value="s.until" type="date" value-format="yyyy-MM-dd" clearable placeholder="最新" class="d" />
          </div>
          <div class="row presets">
            <NButton v-for="[name, since] in presets" :key="name" size="small" quaternary :type="s.since === since && !s.until ? 'primary' : 'default'" @click="setRange(since)">{{ name }}</NButton>
          </div>
          <span v-if="previewError" class="bad small">{{ previewError }}</span>
          <span v-else-if="preview" class="small num">范围内有 {{ num(preview.unsorted) }} 张未归类照片，{{ preview.pending ? `${num(preview.pending)} 张还没识别` : '都已识别' }}<template v-if="eta(preview.pending, preview.seconds_per_photo)">，{{ eta(preview.pending, preview.seconds_per_photo) }}</template>。</span>
          <span class="muted small">按飞牛里显示的日期，含首尾两天。只限制要归类的照片，参考图不受影响；范围外未审核的照片会隐藏，放宽后恢复。</span>
        </div>
      </NFormItem>
      <NFormItem label="检查新照片"><div class="field"><NInputNumber v-model:value="s.scan_hours" :min="1" :max="168" class="n"><template #prefix>每</template><template #suffix>小时</template></NInputNumber></div></NFormItem>
      <NFormItem label="只在指定时段识别">
        <div class="field"><div class="row">
          <NSwitch :value="!!s.window" @update:value="s.window = $event ? ['23:00', '07:00'] : null" />
          <template v-if="s.window">
            <NTimePicker :formatted-value="s.window[0]" format="HH:mm" value-format="HH:mm" class="t" @update:formatted-value="setWindow(0, $event)" />
            到
            <NTimePicker :formatted-value="s.window[1]" format="HH:mm" value-format="HH:mm" class="t" @update:formatted-value="setWindow(1, $event)" />
          </template>
        </div></div>
      </NFormItem>
      <NFormItem label="识别线程"><div class="field"><NInputNumber v-model:value="s.threads" :min="1" :max="8" class="n" /><span class="muted small">N100 建议用 2。</span></div></NFormItem>
      <h2>查重</h2>
      <NFormItem label="自动查重"><div class="field"><NSwitch v-model:value="s.find_duplicates" /><span class="muted small">识别完成后查找重复和相似的照片。范围跟随上面的“照片日期范围”和“跳过相机照片”，包括已归类的照片。</span></div></NFormItem>
      <NFormItem label="最低相似度"><div class="field"><NSlider v-model:value="similarity" :min="60" :max="99" :format-tooltip="(v) => `${v}%`" /><span class="muted small num">低于 {{ similarity }}% 的不显示。{{ groups }}调低能多找到一些，也更容易混进不同的图片。</span></div></NFormItem>
      <NFormItem label="保留相册归类"><div class="field"><NSwitch v-model:value="s.inherit_albums" /><span class="muted small">删除前，先让保留的照片加入被删照片所在的相册；加入成功后才删除。</span></div></NFormItem>
      <NFormItem label="每组至少留一张"><div class="field"><NSwitch v-model:value="s.keep_one" /><span class="muted small">关闭后可以把整组照片都移到回收站，每次仍会再确认。</span></div></NFormItem>
      <h2>更新下载</h2>
      <NFormItem label="代理"><NInput v-model:value="s.proxy" placeholder="http://192.168.1.2:7890" clearable /></NFormItem>
      <NFormItem label="GitHub 镜像"><NInput v-model:value="s.mirror" placeholder="https://镜像地址/" clearable /></NFormItem>
      <div class="row"><NButton type="primary" attr-type="submit" :disabled="!dirty" :loading="busy">保存设置</NButton><span v-if="dirty" class="muted small">有未保存的改动</span></div>
    </NForm>

    <section v-if="update" class="panel box">
      <div class="row"><h2 class="grow">版本 {{ update.current }}</h2><NButton v-if="update.configured" :disabled="update.state.installing" :loading="busy" @click="check">检查更新</NButton></div>
      <p v-if="!update.configured" class="muted">这个版本没有设置发布仓库，只能用更新包升级。</p>
      <template v-if="update.state.installing"><NProgress type="line" :percentage="downloaded.percent" :show-indicator="false" processing /><p class="muted num">正在下载并校验，{{ downloaded.text }}。完成后会自动重启。</p></template>
      <template v-else-if="update.state.available">
        <h3>有新版本 {{ update.state.available.version }}</h3>
        <p class="notes">{{ update.state.available.notes }}</p>
        <p v-if="update.state.available.needs_image" class="bad">这个版本需要先更新 Docker 镜像，不能在这里安装。</p>
        <div v-else><NButton type="primary" @click="install(update.state.available.version)">更新到 {{ update.state.available.version }}</NButton></div>
      </template>
      <p v-else-if="update.configured && update.state.checked_at && !update.state.check_error" class="muted">已是最新版本（{{ time(update.state.checked_at) }} 检查）。</p>
      <p v-if="update.state.check_error" class="bad">检查更新失败：{{ update.state.check_error }}</p>
      <p v-if="update.state.install_error" class="bad">更新失败，仍在使用当前版本：{{ update.state.install_error }}</p>
      <p v-if="update.last_failure" class="bad">上次更新后无法正常启动，已自动恢复到之前的版本。</p>
      <div class="row">
        <label class="file"><input type="file" accept=".gz,.tgz" :disabled="busy" @change="upload" /><span>上传更新包</span></label>
        <NPopconfirm v-if="update.rollback" @positive-click="rollback"><template #trigger><NButton quaternary>退回 {{ update.rollback }}</NButton></template>会重启并改用旧版本，审核记录会保留。</NPopconfirm>
      </div>
    </section>

    <section class="panel box">
      <h2>访问密码</h2>
      <NForm class="narrow" @submit.prevent="changePassword">
        <NFormItem label="当前密码"><NInput v-model:value="old" type="password" placeholder="" :input-props="{ autocomplete: 'current-password' }" /></NFormItem>
        <NFormItem label="新密码"><NInput v-model:value="fresh" type="password" placeholder="至少 8 个字符" :input-props="{ autocomplete: 'new-password' }" /></NFormItem>
        <div class="row"><NButton attr-type="submit" :disabled="!old || fresh.length < 8" :loading="busy">修改密码</NButton><NButton quaternary @click="logout">退出登录</NButton></div>
      </NForm>
    </section>
  </div>
</template>

<style scoped>
.wide { max-width: 820px; }
.box { padding: 18px 22px 20px; display: grid; gap: 12px; }
.box h2:not(:first-child) { margin-top: 10px; }
.box :deep(.n-form-item-feedback-wrapper) { min-height: 8px; }
.narrow { max-width: 420px; }
.narrow :deep(.n-form-item-feedback-wrapper) { min-height: 14px; }
.field { width: 100%; display: grid; gap: 4px; justify-items: start; }
.n { width: 150px; }
.t { width: 110px; }
.dates { flex-wrap: nowrap; max-width: 100%; }
.d { flex: 0 1 150px; min-width: 0; }
.presets { gap: 4px; margin-left: -10px; }
.notes { white-space: pre-wrap; overflow-wrap: anywhere; }
.file { cursor: pointer; border: 1px solid var(--line); border-radius: 7px; padding: 5px 14px; }
.file:hover, .file:focus-within { border-color: var(--accent); color: var(--accent); }
.file input { position: absolute; width: 1px; height: 1px; opacity: 0; }
@media (max-width: 720px) { .box { padding: 16px; } .box :deep(.n-form-item--left-labelled) { display: block; } .box :deep(.n-form-item-label) { padding-bottom: 2px; } }
</style>
