#!/bin/sh
# 在容器里运行 cargo，不需要在本机安装 Rust。用法：scripts/cargo.sh test -p fnos
root=$(cd "$(dirname "$0")/.." && pwd)
mkdir -p "$root/.cargo-home" "$root/target"
[ -t 0 ] && [ -t 1 ] && tty=-it # 需要输入验证码时才有终端
cores=$(nproc); [ "$cores" -gt 6 ] && cores=6 # 给其他程序留余量
exec nice docker run --rm $tty --network host --cpus "${CPUS:-$cores}" -u "$(id -u):$(id -g)" \
  -e CARGO_HOME=/work/.cargo-home -e HOME=/tmp -e ORT_DYLIB_PATH -e MODEL_DIR \
  -v "$root:/work" -w /work rust:1-bookworm cargo "$@"
