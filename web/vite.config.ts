import vue from '@vitejs/plugin-vue'
import { defineConfig } from 'vite'

export default defineConfig({
  plugins: [vue()],
  // 小文件也单独存放：安全策略不允许写在网页里的字体和图片
  build: { assetsInlineLimit: 0, reportCompressedSize: false },
  // 开发时把接口转发给本机运行的后端；去掉 Origin，否则会被后端的来源检查拒绝
  server: {
    host: '127.0.0.1',
    proxy: {
      '/api': {
        target: process.env.API ?? 'http://127.0.0.1:8787',
        configure: (proxy) => proxy.on('proxyReq', (r) => { r.removeHeader('origin'); r.removeHeader('sec-fetch-site') }),
      },
    },
  },
})
