#!/bin/sh
# 把已签名的 out/ 和本地镜像整理成发布页文件，放进 assets/。
set -eu
cd "$(dirname "$0")/.."
rm -rf assets && mkdir assets
# 镜像里的程序必须与更新包完全相同
image=$(docker run --rm --entrypoint sha256sum fn-album-anime:latest /app/bundle/server | cut -d' ' -f1)
[ "$image" = "$(sha256sum out/bundle/server | cut -d' ' -f1)" ] || { echo "镜像与更新包里的程序不同" >&2; exit 1; }
tar -C out/bundle --owner 0 --group 0 -czf assets/bundle.tar.gz manifest.json manifest.sig server libonnxruntime.so
cp out/bundle/manifest.json out/bundle/manifest.sig docker/docker-compose.yml assets/
# 模型以哈希命名，应用只在缺少时下载
for f in out/models/*; do cp "$f" "assets/$(sha256sum "$f" | cut -d' ' -f1)"; done
docker save fn-album-anime:latest | gzip -1 > assets/fn-album-anime-image.tar.gz
(cd assets && sha256sum * > SHA256SUMS)
ls -lh assets
