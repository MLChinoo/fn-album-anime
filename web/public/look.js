// 在画出网页之前套用 src/look.ts 记住的外观，免得先闪一下别的颜色
try { Object.assign(document.documentElement.dataset, JSON.parse(localStorage.getItem('look'))) } catch { /* 没有记录，或浏览器不允许读取 */ }
