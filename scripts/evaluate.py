"""用 Rust 提取的特征评估准确率、参考图数量、人物最小面积和阈值。
用法：.venv/bin/python scripts/evaluate.py cache/rust/all.*.jsonl"""
import json, sys
from pathlib import Path

import numpy as np

cache = Path(__file__).resolve().parent.parent / "cache"
members = {int(a): set(m) for a, m in json.load(open(cache / "albums.json"))["members"].items()}
sample = json.load(open(cache / "sample.json"))
photos = {int(r["id"]): r for f in sys.argv[1:] for r in map(json.loads, open(f))}
vec = lambda p: np.array(p["feature"], np.float32)
queries = [q for q in sample["queries"] if q in photos]
truth = {q: {a for a, m in members.items() if q in m} for q in queries}


def evaluate(limit, min_area=0.02, thresholds=(.10, .12, .14, .178)):
    refs, labels = [], []
    for a, ids in sample["refs"].items():
        # 从同一顺序里取前 limit 张单人图，保证数量不同的几组互相包含
        ok = [r for r in (photos.get(i) for i in ids) if r]
        ok = [[p for p in r["people"] if p["area"] >= .02 or p["score"] == 0] for r in ok]
        ok = [p[0] for p in ok if len(p) == 1][:limit]
        refs += map(vec, ok)
        labels += [int(a)] * len(ok)
    m, labels = np.stack(refs), np.array(labels)
    albums = np.unique(labels)
    top1 = top3 = 0
    rows = []
    for q in queries:
        people = [p for p in photos[q]["people"] if p["area"] >= min_area or p["score"] == 0]
        ranked = []
        for p in people:
            d = (1 - m @ vec(p)) / 2
            s = sorted((float(np.sort(d[labels == a])[:3].mean()), int(a)) for a in albums)
            ranked.append(s)
            rows.append((q, s[0][0], s[0][1] in truth[q]))
        if ranked:
            best = min(ranked, key=lambda s: s[0][0])
            top1 += best[0][1] in truth[q]
            top3 += any(a in truth[q] for _, a in best[:3])
    n = len(queries)
    line = f"参考≤{limit:<2} 共{len(m):4} 面积≥{min_area:.0%} | 首选 {top1}/{n} ({top1/n:.1%}) 前三 {top3/n:.1%}"
    for t in thresholds:
        hit = [r for r in rows if r[1] <= t]
        covered = {r[0] for r in hit if r[2]}
        line += f" | ≤{t}: 准{np.mean([r[2] for r in hit]):.1%} 覆盖{len(covered)/n:.0%}"
    print(line)


print(f"{len(photos)} 张已算，待测 {len(queries)} 张；被判为实拍的样本 {sum(r['anime'] < .5 for r in photos.values())} 张")
for limit in (5, 10, 20, 30):
    evaluate(limit)
for area in (.0, .05, .08, .12):
    evaluate(20, area)
