import { reactive, watch } from 'vue'

/** 外观：深浅和配色。只记在这台设备上，点了马上生效；下次打开时由 public/look.js 提前套用 */
export const themes = { auto: '跟随系统', light: '浅色', dark: '深色' }
/** 每种配色的强调色和纸色。只换颜色：大小、切角、底纹和动画四种都一样 */
export const colors = {
  yellow: { name: '黄', set: {} },
  ice: { name: '冰蓝', set: { efAccent: 'ice', efPaper: 'cool' } },
  amber: { name: '橙', set: { efAccent: 'amber', efPaper: 'warm' } },
  lime: { name: '青绿', set: { efAccent: 'lime' } },
}

const root = document.documentElement.dataset
export const look = reactive({
  theme: (root.theme ?? 'auto') as keyof typeof themes,
  color: (root.efAccent! in colors ? root.efAccent : 'yellow') as keyof typeof colors,
})
// 打开网页时也执行一次：记住的可能是旧版本的配色，要换成现在的
watch(look, () => {
  for (const key of Object.keys(root)) delete root[key]
  Object.assign(root, colors[look.color].set, look.theme === 'auto' ? {} : { theme: look.theme })
  try { localStorage.setItem('look', JSON.stringify(root)) } catch { /* 浏览器不允许保存，这次仍然有效 */ }
}, { immediate: true })
