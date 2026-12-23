"""逐张对比 Rust（dump 示例的输出）与 Python 版：检测框、同一裁剪的特征、动漫分类分数。
用法：.venv/bin/python scripts/parity.py <rust.jsonl> <图片目录> [最多几张]"""
import io, json, sys
from pathlib import Path

import numpy as np
from PIL import Image

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))
from imgutils.detect import detect_person
from imgutils.validate.real import anime_real_score

from poc import recognize as R

rows = [json.loads(l) for l in open(sys.argv[1])][:int(sys.argv[3]) if len(sys.argv) > 3 else None]
R.set_threads(4)
cos, anime, box_diff, count_diff = [], [], [], 0
for r in rows:
    im = Image.open(Path(sys.argv[2]) / f"{r['id']}.jpg").convert("RGB")
    anime.append(abs(anime_real_score(im)["anime"] - r["anime"]))
    py = [b for b, _, _ in detect_person(im, level="s")] or [(0, 0, *im.size)]
    rs = [tuple(p["bbox"][k] for k in ("x0", "y0", "x1", "y1")) for p in r["people"]]
    if len(py) != len(rs):
        count_diff += 1
        print("人数不同", r["id"], len(py), len(rs), [round(p["score"], 3) for p in r["people"]])
    for b, p in zip(rs, r["people"]):
        box_diff.append(min(max(abs(x - y) for x, y in zip(b, q)) for q in py) / max(im.size))
        x = np.asarray(im.crop(b).resize((384, 384), Image.BILINEAR), np.float32).transpose(2, 0, 1) / 255
        f = R._session("model_feat").run(["output"], {"input": ((x - R._MEAN) / R._STD)[None]})[0][0]
        cos.append(float(f @ np.array(p["feature"]) / np.linalg.norm(f)))
print(f"{len(rows)} 张 {len(cos)} 人；人数不同 {count_diff} 张")
print(f"同一裁剪的特征余弦：最低 {min(cos):.6f}，平均 {np.mean(cos):.6f}，低于 0.999 的 {sum(c < .999 for c in cos)} 个")
print(f"检测框偏差（占长边）：最大 {max(box_diff):.4f}，平均 {np.mean(box_diff):.5f}")
print(f"动漫分数差：最大 {max(anime):.4f}")
