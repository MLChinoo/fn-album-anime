// 预先压缩，运行时直接发送，不占 NAS 的 CPU。文本文件只保留压缩后的版本。
import { readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { gzipSync } from 'node:zlib'

for (const f of readdirSync('dist', { recursive: true, withFileTypes: true })) {
  if (!f.isFile() || !/\.(html|js|css|svg)$/.test(f.name)) continue
  const path = `${f.parentPath}/${f.name}`
  writeFileSync(`${path}.gz`, gzipSync(readFileSync(path), { level: 9 }))
  rmSync(path)
}
