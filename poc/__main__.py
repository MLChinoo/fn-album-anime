import argparse
import random
import time
from concurrent.futures import ProcessPoolExecutor, ThreadPoolExecutor
from multiprocessing import get_context

import numpy as np

from . import config
from .client import FnosError, Photos, album_id, album_name, login, photo_id

WORKERS, THREADS = 3, 2  # 合计 6 线程，给系统留余量


def cmd_login(_):
    login(*config.read_credentials(), ask_code=lambda: input("两步验证码：").strip())
    print("登录成功，会话已保存。")


def cmd_albums(_):
    for a in Photos().albums():
        print(f"{album_id(a):>6}  {a.get('photoCount', a.get('itemCount', '?')):>6}  {album_name(a)}")


def load_features(api: Photos, photos: list[dict], deadline: float) -> tuple[dict, int]:
    """特征按照片缓存；到时间就停，再次运行会接着算。"""
    from .recognize import compute, set_threads
    folder = config.CACHE_DIR / "features"
    folder.mkdir(parents=True, exist_ok=True)
    done, todo = {}, []
    for p in photos:
        f = folder / f"{photo_id(p)}.npy"
        if f.exists():
            done[photo_id(p)] = np.load(f)
        else:
            todo.append(p)
    if not todo:
        return done, 0

    def fetch(p):
        try:
            return photo_id(p), api.thumbnail(p)
        except FnosError as e:
            print("  跳过：", e)
            return None

    skipped = 0
    with ThreadPoolExecutor(4) as net, ProcessPoolExecutor(
            WORKERS, mp_context=get_context("spawn"), initializer=set_threads, initargs=(THREADS,)) as cpu:
        for i in range(0, len(todo), 4 * WORKERS):  # 小批处理，控制内存并及时停下
            if time.time() > deadline:
                break
            jobs = [j for j in net.map(fetch, todo[i:i + 4 * WORKERS])]
            skipped += jobs.count(None)
            for pid, v in cpu.map(compute, [j for j in jobs if j]):
                np.save(folder / f"{pid}.npy", v)
                done[pid] = v
    return done, len(photos) - len(done) - skipped


def cmd_verify(args):
    """把已归类的照片当作未知照片来猜，和真实相册对比。只读。"""
    start = time.time()
    api, rng = Photos(), random.Random(args.seed)
    chosen = [a for a in api.albums() if not args.albums or album_id(a) in args.albums]
    names, members, refs, queries = {}, {}, [], []
    with ThreadPoolExecutor(4) as net:
        listings = list(net.map(lambda a: api.album_photos(album_id(a)), chosen))
    print(f"读取相册列表用时 {time.time() - start:.0f}s", flush=True)
    for a, listing in zip(chosen, listings):
        photos = [p for p in listing if p.get("category", "photo") != "video"]
        members[album_id(a)] = {photo_id(p) for p in photos}
        if len(photos) < args.refs + args.queries:
            print(f"跳过 {album_name(a)}：只有 {len(photos)} 张")
            continue
        names[album_id(a)] = album_name(a)
        pick = rng.sample(sorted(photos, key=photo_id), args.refs + args.queries)
        refs += [(album_id(a), p) for p in pick[:args.refs]]
        queries += [(album_id(a), p) for p in pick[args.refs:]]
    if len(names) < 2:
        raise SystemExit("至少需要两个照片足够的角色相册")

    # 交错排列，时间不够时各相册进度大致相同；同一张照片只算一次
    order = {photo_id(p): p for p in (x[1] for x in sorted(
        refs + queries, key=lambda x: rng.random()))}
    feats, left = load_features(api, list(order.values()), start + args.budget)
    if left:
        print(f"还有 {left} 张没算完，再运行一次同样的命令会继续。")
        return

    query_ids = {photo_id(p) for _, p in queries}
    # 参考图只用单人图，多人图不知道哪个才是该相册的角色；也不能与待测图重复
    usable = [(a, feats[photo_id(p)]) for a, p in refs
              if photo_id(p) in feats and len(feats[photo_id(p)]) == 1 and photo_id(p) not in query_ids]
    matrix = np.concatenate([f for _, f in usable])
    labels = np.array([a for a, _ in usable])
    print(f"{len(names)} 个相册，单人参考图 {len(usable)} 张，待测 {len(query_ids)} 张\n")

    from .recognize import SAME_THRESHOLD, rank
    top1 = top3 = suggested = right = total = 0
    for pid in sorted(query_ids & feats.keys()):
        truth = {a for a in names if pid in members[a]}
        people = rank(feats[pid], matrix, labels)
        best = min(people, key=lambda r: r[0][1])
        hit1, hit3 = best[0][0] in truth, any(a in truth for a, _ in best[:3])
        confident = {r[0][0] for r in people if r[0][1] <= SAME_THRESHOLD}
        total += 1
        top1 += hit1
        top3 += hit3
        suggested += len(confident)
        right += len(confident & truth)
        guess = " / ".join(f"{names[a]} {d:.3f}" for a, d in best[:3])
        print(f"{'✓' if hit1 else '✗'} #{pid} {len(people)}人 实际[{'、'.join(names[a] for a in truth)}] 猜测 {guess}")
    print(f"\n首选正确 {top1}/{total}，前三包含 {top3}/{total}")
    print(f"达到阈值的建议 {suggested} 条，其中 {right} 条与现有相册一致；用时 {time.time() - start:.0f}s")


def cmd_add(args):
    api = Photos()
    album = next((a for a in api.albums() if album_id(a) == args.album), None)
    if album is None:
        raise SystemExit("找不到该相册")
    print(f"把照片 {args.photos} 加入「{album_name(album)}」")
    if not args.yes:
        print("这是预览，没有写入。确认无误后加 --yes。")
        return
    api.add_to_album(args.album, album_name(album), args.photos)
    now = {photo_id(p) for p in api.album_photos(args.album)}
    missing = set(args.photos) - now
    print("写入成功，已回读确认。" if not missing else f"接口返回成功，但相册里没有：{sorted(missing)}")


def main():
    ap = argparse.ArgumentParser(prog="poc")
    sub = ap.add_subparsers(required=True)
    sub.add_parser("login", help="用 .env 登录并保存会话").set_defaults(fn=cmd_login)
    sub.add_parser("albums", help="列出相册").set_defaults(fn=cmd_albums)
    v = sub.add_parser("verify", help="用现有角色相册检验识别效果（只读）")
    v.add_argument("--albums", type=int, nargs="*")
    v.add_argument("--refs", type=int, default=6)
    v.add_argument("--queries", type=int, default=2)
    v.add_argument("--seed", type=int, default=0)
    v.add_argument("--budget", type=float, default=50, help="单次运行的计算秒数")
    v.set_defaults(fn=cmd_verify)
    a = sub.add_parser("add", help="把照片加入相册（默认只预览）")
    a.add_argument("album", type=int)
    a.add_argument("photos", type=int, nargs="+")
    a.add_argument("--yes", action="store_true")
    a.set_defaults(fn=cmd_add)
    args = ap.parse_args()
    try:
        args.fn(args)
    except FnosError as e:
        raise SystemExit(str(e)) from None


if __name__ == "__main__":
    main()
