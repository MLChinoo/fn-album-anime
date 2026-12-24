"""检验对照基准本身：特征和距离与 imgutils 的官方实现一致。
用法：.venv/bin/python -m pytest scripts"""
import io

import numpy as np
from imgutils.metrics import ccip_batch_differences, ccip_batch_extract_features
from PIL import Image

import recognize as R


def image(seed):
    a = np.random.default_rng(seed).integers(0, 255, (12, 9, 3), dtype="uint8")
    return Image.fromarray(a).resize((360, 480), Image.BICUBIC)


def test_matches_reference_implementation(monkeypatch):
    monkeypatch.setattr(R, "crop_people", lambda im: [im])
    a, b = image(1), image(2)
    mine = []
    for im in (a, b):
        buf = io.BytesIO(); im.save(buf, "PNG"); mine.append(R.features(buf.getvalue()))
    ref = ccip_batch_extract_features([a, b])
    assert np.allclose(np.concatenate(mine), ref, atol=1e-2)
    d = R.distances(mine[0], np.concatenate(mine))
    assert np.allclose(d[0], ccip_batch_differences([ref[0], ref[1]])[0], atol=1e-2)
    assert d[0, 0] < 1e-3 < d[0, 1]
