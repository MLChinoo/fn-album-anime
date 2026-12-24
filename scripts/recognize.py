"""识别流程的 Python 版：裁出人物 → CCIP 特征 → 距离。只用来核对 Rust 版的结果。"""
import io
import os
from functools import lru_cache

import numpy as np
import onnxruntime as ort
from huggingface_hub import hf_hub_download
from PIL import Image

MODEL = "ccip-caformer-24-randaug-pruned"
_MEAN = np.array([0.48145466, 0.4578275, 0.40821073], np.float32)[:, None, None]
_STD = np.array([0.26862954, 0.26130258, 0.27577711], np.float32)[:, None, None]


_threads = min(4, os.cpu_count() or 1)


def set_threads(n: int) -> None:
    """须在加载模型前调用；imgutils 的检测模型默认占满全部核心，一并限制。"""
    global _threads
    _threads = n
    import imgutils.utils.onnxruntime as iu
    iu.os = _CpuCount(n)


class _CpuCount:
    def __init__(self, n):
        self._n = n

    def cpu_count(self):
        return self._n

    def __getattr__(self, name):
        return getattr(os, name)


@lru_cache
def _session(name: str) -> ort.InferenceSession:
    opts = ort.SessionOptions()
    opts.intra_op_num_threads = _threads
    return ort.InferenceSession(hf_hub_download("deepghs/ccip_onnx", f"{MODEL}/{name}.onnx"),
                                opts, providers=["CPUExecutionProvider"])


def crop_people(image: Image.Image) -> list[Image.Image]:
    """每个人物一张裁图；一个都检测不到（如大头照）就用整图。"""
    from imgutils.detect import detect_person
    w, h = image.size
    boxes = [b for b, _, _ in detect_person(image, level="s")
             if (b[2] - b[0]) * (b[3] - b[1]) >= 0.02 * w * h]
    return [image.crop(b) for b in boxes] or [image]


def feature(crop: Image.Image) -> np.ndarray:
    x = np.asarray(crop.resize((384, 384), Image.BILINEAR), np.float32).transpose(2, 0, 1) / 255
    return _session("model_feat").run(["output"], {"input": ((x - _MEAN) / _STD)[None]})[0][0]


def features(data: bytes) -> np.ndarray:
    """返回 (人物数, 768)。"""
    image = Image.open(io.BytesIO(data))
    if image.mode in ("RGBA", "LA", "P"):
        rgba = image.convert("RGBA")
        image = Image.alpha_composite(Image.new("RGBA", rgba.size, "white"), rgba)
    return np.stack([feature(crop) for crop in crop_people(image.convert("RGB"))])


def distances(query: np.ndarray, refs: np.ndarray) -> np.ndarray:
    """(Q, R) 距离，越小越像。"""
    both = np.concatenate([query, refs]).astype(np.float32)
    full = _session("model_metrics").run(["output"], {"input": both})[0]
    return full[:len(query), len(query):]
