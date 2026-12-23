"""用 CCIP 官方示例的方式检验：特征与 imgutils 一致，距离语义正确。"""
import io

import numpy as np
from imgutils.metrics import ccip_batch_differences, ccip_batch_extract_features
from PIL import Image

from poc import recognize as R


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


def test_rank_orders_by_nearest(monkeypatch):
    monkeypatch.setattr(R, "distances", lambda q, r: np.array([[.5, .4, .1, .2]]))
    got = R.rank(np.zeros((1, 2)), np.zeros((4, 2)), np.array([10, 10, 20, 20]))
    assert [a for a, _ in got[0]] == [20, 10] and np.isclose(got[0][0][1], .15)
