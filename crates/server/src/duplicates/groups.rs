//! 分组：把配对结果整理成需要用户决定的一组组照片。

use std::collections::{HashMap, HashSet};

use anyhow::Result;
use recognize::similar::COMPARE_VERSION;
use rusqlite::{Connection, OptionalExtension};
use serde::Serialize;
use serde_json::{Value, json};

use super::MAX_ATTEMPTS;
use crate::settings::Settings;
use crate::suggest::in_scope;
use crate::sync::CAMERA_KINDS;

#[derive(Debug, Clone, Serialize)]
pub struct Item {
    pub id: i64,
    name: String,
    taken: String,
    kind: String,
    width: i64,
    height: i64,
    size: i64,
    camera: bool,
    /// 动态照片：画面相同的静态图代替不了它
    live: bool,
    albums: Vec<String>,
    /// 与组内第一张比较的结果；第一张自己没有
    #[serde(rename = "match")]
    like: Option<Like>,
}

#[derive(Debug, Clone, Serialize)]
struct Like {
    kind: String,
    score: f64,
    overlap: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct Group {
    /// same / cropped / different
    pub tier: &'static str,
    /// 由好到差，第一张是建议保留的
    pub photos: Vec<Item>,
}

impl Group {
    /// 只有几乎相同、且不含相机原片和动态照片的组可以批量处理
    pub(super) fn batchable(&self) -> bool {
        self.tier == "same" && !self.photos.iter().any(|p| p.camera || p.live || p.width * p.height * p.size == 0)
    }
}

/// 当前范围内、相似度够高的，需要用户决定的全部分组。
///
/// 还不知道分辨率和是否动态照片的（刚从旧版本升级），等同步补全后才列出，否则建议不可靠。
/// 质量最好的照片先挑，只收与它直接配对的，不连环传递，免得把渐变的一串图并成一组。
/// 几乎相同的先单独成组；处理前，其中多余的几张不再重复出现在另外两档里。
pub fn groups(c: &Connection, s: &Settings) -> Result<Vec<Group>> {
    let scope = in_scope(s);
    let free = |p: &str| format!("{} AND NOT EXISTS (SELECT 1 FROM removals r WHERE r.photo_id=p.id AND r.state IN ('queued','working'))", scope).replace("p.", p);
    let pairs: Vec<(i64, i64, Like)> = c.prepare_cached(&format!("SELECT d.a, d.b, d.kind, d.score, d.overlap FROM dup_pairs d
        JOIN photos pa ON pa.id=d.a JOIN photos pb ON pb.id=d.b
        JOIN photo_info ia ON ia.photo_id=d.a JOIN photo_info ib ON ib.photo_id=d.b
        WHERE d.score>=? AND {} AND {} AND NOT EXISTS (SELECT 1 FROM dup_dismissed x WHERE x.a=d.a AND x.b=d.b)", free("pa."), free("pb.")))?
        .query_map([s.min_similarity], |r| Ok((r.get(0)?, r.get(1)?, Like { kind: r.get(2)?, score: r.get(3)?, overlap: r.get(4)? })))?.collect::<Result<_, _>>()?;
    let mut items = HashMap::new();
    for id in pairs.iter().flat_map(|p| [p.0, p.1]) {
        if let std::collections::hash_map::Entry::Vacant(v) = items.entry(id) {
            v.insert(item(c, id)?);
        }
    }
    let mut order: Vec<&Item> = items.values().collect();
    order.sort_by(|a, b| (b.width * b.height, b.size, !b.albums.is_empty()).cmp(&(a.width * a.height, a.size, !a.albums.is_empty()))
        .then_with(|| (&a.taken, a.id).cmp(&(&b.taken, b.id))));

    let place: HashMap<i64, usize> = order.iter().enumerate().map(|(i, p)| (p.id, i)).collect();

    let mut out = vec![];
    let mut extra = HashSet::new(); // 几乎相同的组里多余的照片
    for same in [true, false] {
        let mut near: HashMap<i64, Vec<(i64, &Like)>> = HashMap::new();
        for (a, b, like) in pairs.iter().filter(|p| (p.2.kind == "same") == same && !extra.contains(&p.0) && !extra.contains(&p.1)) {
            near.entry(*a).or_default().push((*b, like));
            near.entry(*b).or_default().push((*a, like));
        }
        let mut taken = HashSet::new();
        for first in &order {
            if taken.contains(&first.id) {
                continue;
            }
            let mut members: Vec<_> = near.get(&first.id).into_iter().flatten().filter(|(id, _)| !taken.contains(id)).collect();
            if members.is_empty() {
                continue;
            }
            members.sort_by_key(|m| place[&m.0]);
            taken.insert(first.id);
            let mut photos = vec![(*first).clone()];
            for (id, like) in &members {
                taken.insert(*id);
                photos.push(Item { like: Some((*like).clone()), ..items[id].clone() });
            }
            let tier = if same { "same" } else if members.iter().any(|m| m.1.kind == "different") { "different" } else { "cropped" };
            if same {
                extra.extend(members.iter().map(|m| m.0));
            }
            out.push(Group { tier, photos });
        }
    }
    // 新照片在前
    out.sort_by(|a, b| { let day = |g: &Group| g.photos.iter().map(|p| p.taken.clone()).max(); day(b).cmp(&day(a)).then(a.photos[0].id.cmp(&b.photos[0].id)) });
    Ok(out)
}

fn item(c: &Connection, id: i64) -> Result<Item> {
    let albums = c.prepare_cached("SELECT a.name FROM members m JOIN albums a ON a.id=m.album_id AND a.gone=0 WHERE m.photo_id=? ORDER BY a.name")?
        .query_map([id], |r| r.get(0))?.collect::<Result<_, _>>()?;
    Ok(c.prepare_cached(&format!("SELECT p.name, p.taken, p.kind, ifnull(i.width,0), ifnull(i.height,0), ifnull(i.size,0), p.kind IN ({CAMERA_KINDS}), ifnull(i.live,0)
        FROM photos p LEFT JOIN photo_info i ON i.photo_id=p.id WHERE p.id=?"))?
        .query_row([id], |r| Ok(Item { id, name: r.get(0)?, taken: r.get(1)?, kind: r.get(2)?, width: r.get(3)?, height: r.get(4)?,
            size: r.get(5)?, camera: r.get(6)?, live: r.get(7)?, albums, like: None }))?)
}

/// 和网页上显示着的分组 `have`（每组是照片编号）核对：哪些已经不需要处理了（gone，每组第一张的编号）；
/// 没显示的接着给出最多 `limit` 组，此外还有多少（left）。显示着的组后来又多了照片，先不算变化，处理完再列出剩下的。
pub fn list(c: &Connection, tier: &str, have: &[Vec<i64>], limit: usize) -> Result<Value> {
    let all: Vec<Group> = groups(c, &Settings::load(c)?)?.into_iter().filter(|g| g.tier == tier).collect();
    let ids: Vec<HashSet<i64>> = all.iter().map(|g| g.photos.iter().map(|p| p.id).collect()).collect();
    let (here, gone): (Vec<_>, Vec<_>) = have.iter().partition(|h| ids.iter().any(|g| h.iter().all(|id| g.contains(id))));
    let shown: HashSet<i64> = here.into_iter().flatten().copied().collect();
    let mut rest = all.into_iter().zip(ids).filter(|(_, g)| g.is_disjoint(&shown)).map(|(g, _)| g);
    let next: Vec<Group> = rest.by_ref().take(limit).collect();
    Ok(json!({"gone": gone.iter().filter_map(|h| h.first()).collect::<Vec<_>>(), "groups": next, "left": rest.count()}))
}

/// 进度：范围内的照片、已算指纹、已比较、读取失败
pub fn progress(c: &Connection, s: &Settings) -> Result<Value> {
    let (total, printed, compared, failed): (i64, i64, i64, i64) = c.query_row(&format!("SELECT count(*), count(x.data), ifnull(sum(x.data IS NOT NULL AND d.photo_id IS NOT NULL),0),
            ifnull(sum(x.data IS NULL AND x.attempts>={MAX_ATTEMPTS}),0) FROM photos p LEFT JOIN cache.prints x ON x.photo_id=p.id AND x.uuid=p.uuid
        LEFT JOIN dup_compared d ON d.photo_id=p.id AND d.rules>={COMPARE_VERSION} WHERE {}", in_scope(s)), [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
    Ok(json!({"total": total, "printed": printed, "compared": compared, "failed": failed}))
}

/// 按这样的设置：进度，以及各档有多少组要处理
pub fn overview(c: &Connection, s: &Settings) -> Result<Value> {
    let mut out = progress(c, s)?;
    let groups = groups(c, s)?;
    let count = |tier: &str| groups.iter().filter(|g| g.tier == tier).count();
    out["groups"] = json!({"same": count("same"), "cropped": count("cropped"), "different": count("different")});
    Ok(out)
}

pub fn summary(c: &Connection) -> Result<Value> {
    let s = Settings::load(c)?;
    let mut out = overview(c, &s)?;
    out["changes"] = c.total_changes().into(); // 网页凭它判断列表是否需要重新核对
    out["enabled"] = s.find_duplicates.into();
    out["inherit_albums"] = s.inherit_albums.into();
    out["keep_one"] = s.keep_one.into();
    out["min_similarity"] = s.min_similarity.into();
    out["incomplete"] = c.prepare("SELECT 1 FROM dup_pairs d JOIN photos p ON p.id IN (d.a, d.b) AND p.gone=0
        WHERE NOT EXISTS (SELECT 1 FROM photo_info i WHERE i.photo_id=p.id)")?.exists([])?.into();
    out["removing"] = c.query_row("SELECT count(*) FROM removals WHERE state IN ('queued','working')", [], |r| r.get::<_, i64>(0))?.into();
    out["remove_error"] = c.query_row("SELECT error FROM removals r JOIN photos p ON p.id=r.photo_id AND p.gone=0 WHERE state='failed' ORDER BY updated_at DESC LIMIT 1",
        [], |r| r.get::<_, Option<String>>(0)).optional()?.flatten().into();
    Ok(out)
}
