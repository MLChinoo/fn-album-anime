#!/bin/sh
# 下载模型和 ONNX Runtime 到 models/，并核对 SHA-256；已有且正确的文件会跳过。
set -eu
cd "$(dirname "$0")/.."
mkdir -p models
tmp=$(mktemp -d); trap 'rm -rf "$tmp"' EXIT
hf=https://huggingface.co/deepghs
ok() { echo "$1  $2" | sha256sum -c --status 2>/dev/null; }
get() { # 目标文件 哈希 地址
  curl -fsSL --retry 3 -o "$tmp/file" "$3"
  ok "$2" "$tmp/file" || { echo "$1 的哈希不符" >&2; exit 1; }
}
model() {
  ok "$2" "models/$1" && return
  get "$@"
  mv -f "$tmp/file" "models/$1" && chmod 644 "models/$1"
}
model ccip_feat.onnx 4ea118d16496274f4f6e08d3afc768cc592389e8f7f32f8732ce2215c228ac5f \
  $hf/ccip_onnx/resolve/eb2acdd29af1703388d3d0c04221add322bc9110/ccip-caformer-24-randaug-pruned/model_feat.onnx
model person_s.onnx 02972c0401cd77e1a5f05eee480d9e6455e14fafd8df50f4b80ecaf47263f1de \
  $hf/anime_person_detection/resolve/e39c744c22432ad01f91dd254fe2b02c8d878b8c/person_detect_v1.1_s/model.onnx
model anime_real.onnx c02d68cc7f56dbcbcd4f41a10df190385c1f963f22c4eefb8d162869800ed3b0 \
  $hf/anime_real_cls/resolve/097a6c1e9e62866a435810c883a45a7cb2c7077d/mobilenetv3_v1.4_dist/model.onnx
lib=6c1585d1bbf45b0712ea4a21b705c5fcb4ba04ff2e30f1fbf81a49faf658638f
if ! ok $lib models/libonnxruntime.so; then
  get onnxruntime.whl 99e1074c4b2197accd5073052a465361be17b89c093b8ffb6e6bd8f986c52df8 \
    https://files.pythonhosted.org/packages/a3/81/55845186c20cba59f614991f4065dea148e48eeb9749893768c85ce64327/onnxruntime-1.32.0-cp312-cp312-manylinux_2_28_x86_64.whl
  unzip -p "$tmp/file" onnxruntime/capi/libonnxruntime.so.1.32.0 > "$tmp/lib"
  ok $lib "$tmp/lib" || { echo "libonnxruntime.so 的哈希不符" >&2; exit 1; }
  mv -f "$tmp/lib" models/libonnxruntime.so && chmod 755 models/libonnxruntime.so
fi
echo "models/ 已就绪"
