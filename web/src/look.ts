import { reactive, watch } from 'vue'

/** 外观：深浅和配色。只记在这台设备上，点了马上生效；下次打开时由 public/look.js 提前套用 */
export const themes = { auto: '跟随系统', light: '浅色', dark: '深色' }
/** 每种配色带着自己的纸色、切角和底纹 */
export const colors = {
  yellow: { name: '黄', set: {} },
  ice: { name: '冰蓝', set: { efAccent: 'ice', efPaper: 'cool', efCut: 'tight', efGround: 'grid', efMotion: 'calm' } },
  amber: { name: '橙', set: { efAccent: 'amber', efPaper: 'warm', efCut: 'wide', efGround: 'hatch' } },
  lime: { name: '青绿', set: { efAccent: 'lime', efGround: 'plain', efDensity: 'compact', efMotion: 'calm' } },
}

const root = document.documentElement.dataset
export const look = reactive({
  theme: (root.theme ?? 'auto') as keyof typeof themes,
  color: (root.efAccent ?? 'yellow') as keyof typeof colors,
})
watch(look, () => {
  for (const key of Object.keys(root)) delete root[key]
  Object.assign(root, colors[look.color].set, look.theme === 'auto' ? {} : { theme: look.theme })
  try { localStorage.setItem('look', JSON.stringify(root)) } catch { /* 浏览器不允许保存，这次仍然有效 */ }
})
