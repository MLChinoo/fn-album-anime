import { readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { gzipSync } from 'node:zlib'

// 随网页分发的组件的许可证全文，从设置页打开
const used = {
  'endfield-ui（界面样式）': 'src/kit/LICENSE.md',
  'Noto Sans SC（中文字体）': 'node_modules/@fontsource-variable/noto-sans-sc/LICENSE',
  'Saira（西文字体）': 'node_modules/@fontsource-variable/saira/LICENSE',
  'Vue（网页框架）': 'node_modules/vue/LICENSE',
}
const line = '='.repeat(72)
writeFileSync('dist/licenses.txt', Object.entries(used).map(([name, file]) => `${line}\n${name}\n${line}\n\n${readFileSync(file, 'utf8').trim()}\n`).join('\n\n'))

// 预先压缩，运行时直接发送，不占 NAS 的 CPU。只保留压缩后的版本；字体本身就是压缩格式，不用处理。
for (const f of readdirSync('dist', { recursive: true, withFileTypes: true })) {
  if (!f.isFile() || f.name.endsWith('.woff2')) continue
  const path = `${f.parentPath}/${f.name}`
  writeFileSync(`${path}.gz`, gzipSync(readFileSync(path), { level: 9 }))
  rmSync(path)
}
