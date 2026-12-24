//! 查重：算指纹 → 与已有照片比较 → 分组给用户选择 → 确认后移到飞牛的回收站。
//!
//! 配对结果保存在 `dup_pairs`，分组在读取时现算，所以改扫描范围后不需要重新比较。
//! 删除记录只来自用户的确认；加入相册沿用写入队列，全部成功后才删除。

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use anyhow::{Result, bail};
use fnos::{Error as NasError, Photos};
use futures_util::{StreamExt, stream};
use recognize::similar::{self, Key, Kind, Print, Region};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::app::App;
use crate::db;
use crate::review;
use crate::settings::Settings;
use crate::suggest::in_scope;
use crate::sync::CAMERA_KINDS;

const MAX_ATTEMPTS: u32 = 3;
/// 每次读取多少张来算指纹
const PRINT_BATCH: usize = 16;
/// 攒够这么多张新指纹就先比较，让用户早点看到结果
const COMPARE_AFTER: usize = 400;
const COMPARE_BATCH: usize = 50;

// ---- 查找 ----

/// 全部指纹的筛选部分，约 400 字节一张，只在查重期间留在内存里。
#[derive(Default)]
pub struct Finder {
    index: Option<Vec<Entry>>,
}

struct Entry {
    photo: i64,
    key: Key,
    done: bool,
}

struct Todo {
    id: i64,
    uuid: String,
    url: String,
}

fn print_work(c: &Connection, s: &Settings) -> Result<Vec<Todo>> {
    Ok(c.prepare_cached(&format!("SELECT p.id, p.uuid, p.m_url FROM photos p LEFT JOIN cache.prints x ON x.photo_id=p.id AND x.uuid=p.uuid
        WHERE {} AND x.data IS NULL AND ifnull(x.attempts,0)<{MAX_ATTEMPTS} ORDER BY ifnull(x.attempts,0), p.taken DESC, p.id DESC LIMIT {PRINT_BATCH}", in_scope(s)))?
        .query_map([], |r| Ok(Todo { id: r.get(0)?, uuid: r.get(1)?, url: r.get(2)? }))?.collect::<Result<_, _>>()?)
}

/// 已有指纹、还没比较的照片
fn compare_work(c: &Connection, s: &Settings) -> Result<Vec<i64>> {
    Ok(c.prepare_cached(&format!("SELECT p.id FROM photos p JOIN cache.prints x ON x.photo_id=p.id AND x.uuid=p.uuid AND x.data IS NOT NULL
        LEFT JOIN dup_done d ON d.photo_id=p.id WHERE {} AND d.photo_id IS NULL ORDER BY p.taken DESC, p.id DESC", in_scope(s)))?
        .query_map([], |r| r.get(0))?.collect::<Result<_, _>>()?)
}

impl Finder {
    /// 返回是否真的释放了内容
    pub fn release(&mut self) -> bool {
        self.index.take().is_some()
    }

    /// 做一部分工作。返回 false 表示已经全部完成。
    pub async fn step(&mut self, app: &App, nas: &Photos, s: &Settings) -> Result<bool> {
        let settings = s.clone();
        let (prints, compares) = app.db.call(move |c| Ok((print_work(c, &settings)?, compare_work(c, &settings)?))).await?;
        if !compares.is_empty() && (prints.is_empty() || compares.len() >= COMPARE_AFTER) {
            app.phase("comparing");
            self.compare(app, nas, compares.into_iter().take(COMPARE_BATCH).collect()).await?;
            return Ok(true);
        }
        if prints.is_empty() {
            return Ok(false);
        }
        app.phase("fingerprints");
        self.print(app, nas, prints).await?;
        Ok(true)
    }

    async fn print(&mut self, app: &App, nas: &Photos, todo: Vec<Todo>) -> Result<()> {
        // 同时处理两张：一张在下载时，另一张在计算
        let done: Vec<(Todo, Result<Vec<u8>, String>)> = stream::iter(todo).map(async |t| {
            let bytes = match nas.image(&t.url).await {
                Ok((bytes, _)) => bytes,
                Err(e) if is_outage(&e) => return Err(e),
                Err(e) => return Ok((t, Err(e.to_string()))),
            };
            let print = tokio::task::spawn_blocking(move || Print::new(&recognize::decode(&bytes)?)).await;
            let print = print.map_err(|_| "处理图片时出错".to_string()).and_then(|r| r.map_err(|e| format!("{e:#}")));
            Ok((t, print.map(|p| p.to_bytes())))
        }).buffer_unordered(2).collect::<Vec<_>>().await.into_iter().collect::<fnos::Result<_>>().map_err(|e| outage(app, e))?;
        if done.len() >= 10 && done.iter().all(|(_, r)| r.is_err()) {
            bail!("连续 {} 张图片都读取失败，稍后再试。最后一次：{}", done.len(), done[0].1.as_ref().unwrap_err());
        }
        let skipped = app.db.tx(move |c| {
            let mut skipped = vec![];
            for (t, r) in done {
                let (data, error) = match r { Ok(d) => (Some(d), None), Err(e) => (None, Some(e)) };
                let attempts: u32 = c.query_row("INSERT INTO cache.prints VALUES (?1,?2,?3,1) ON CONFLICT DO UPDATE
                    SET data=?3, attempts=iif(uuid=?2, attempts+1, 1), uuid=?2 RETURNING attempts", params![t.id, t.uuid, data], |r| r.get(0))?;
                if let (Some(e), true) = (error, attempts >= MAX_ATTEMPTS) {
                    skipped.push(format!("查重跳过了照片 {}：{e}", t.id));
                }
            }
            Ok(skipped)
        }).await?;
        for text in skipped {
            app.event("warn", text).await;
        }
        self.index = None;
        Ok(())
    }

    async fn compare(&mut self, app: &App, nas: &Photos, batch: Vec<i64>) -> Result<()> {
        let index = match self.index.take() {
            Some(i) => i,
            None => app.db.call(|c| Ok(c.prepare(&format!("SELECT x.photo_id, substr(x.data,1,{}), d.photo_id IS NOT NULL FROM cache.prints x
                    JOIN photos p ON p.id=x.photo_id AND p.uuid=x.uuid LEFT JOIN dup_done d ON d.photo_id=p.id WHERE x.data IS NOT NULL", Key::BYTES))?
                .query_map([], |r| Ok((r.get(0)?, r.get::<_, Vec<u8>>(1)?, r.get(2)?)))?
                .collect::<Result<Vec<(i64, Vec<u8>, bool)>, _>>()?.into_iter()
                .filter_map(|(photo, key, done)| Some(Entry { photo, key: Key::from_bytes(&key)?, done })).collect())).await?,
        };
        // 1. 指纹筛选：每张新照片只和比较过的、以及本批里排在前面的比
        let (mut index, batch, candidates) = tokio::task::spawn_blocking(move || {
            let mut index: Vec<Entry> = index;
            let at: HashMap<i64, usize> = index.iter().enumerate().map(|(i, e)| (e.photo, i)).collect();
            let mut found = vec![];
            for id in &batch {
                let Some(&i) = at.get(id) else { continue };
                found.extend(index.iter().filter(|e| e.done && e.key.may_match(&index[i].key)).map(|e| (*id, e.photo)));
                index[i].done = true;
            }
            (index, batch, found)
        }).await?;

        // 2. 用小图对齐，排除绝大多数候选
        let aligned: Vec<(i64, i64, Region)> = app.db.call(move |c| {
            let mut prints = HashMap::new();
            for id in candidates.iter().flat_map(|(a, b)| [*a, *b]) {
                if let std::collections::hash_map::Entry::Vacant(v) = prints.entry(id) {
                    let data: Vec<u8> = c.prepare_cached("SELECT data FROM cache.prints WHERE photo_id=?")?.query_row([id], |r| r.get(0))?;
                    v.insert(Print::from_bytes(&data));
                }
            }
            Ok((candidates, prints))
        }).await.map(|(candidates, prints)| tokio::task::spawn_blocking(move || {
            let mut out = vec![];
            for (a, b) in candidates {
                let (Some(Some(x)), Some(Some(y))) = (prints.get(&a), prints.get(&b)) else { continue };
                if let Some((first, r)) = similar::align(x, y)? {
                    out.push(if first { (a, b, r) } else { (b, a, r) });
                }
            }
            Ok::<_, anyhow::Error>(out)
        }))?.await??;

        // 3. 重新读取较清晰的图，逐块核对
        let mut pairs = vec![];
        for (outer, inner, region) in aligned {
            let (Some(a), Some(b)) = (load(app, nas, outer).await?, load(app, nas, inner).await?) else { continue };
            let found = tokio::task::spawn_blocking(move || similar::compare(&recognize::decode(&a)?, &recognize::decode(&b)?, region)).await?;
            if let Ok(Some(l)) = found {
                let kind = match l.kind { Kind::Same => "same", Kind::Cropped => "cropped", Kind::Different => "different" };
                pairs.push((outer.min(inner), outer.max(inner), kind, l.score, l.overlap));
            }
        }
        app.db.tx(move |c| {
            for (a, b, kind, score, overlap) in pairs {
                // 比较期间照片可能已经消失
                c.prepare_cached("INSERT OR REPLACE INTO dup_pairs SELECT x.id, y.id, ?3, ?4, ?5 FROM photos x, photos y WHERE x.id=?1 AND y.id=?2")?
                    .execute(params![a, b, kind, score, overlap])?;
            }
            for id in batch {
                c.prepare_cached("INSERT OR IGNORE INTO dup_done SELECT id FROM photos WHERE id=?")?.execute([id])?;
            }
            Ok(())
        }).await?;
        index.shrink_to_fit();
        self.index = Some(index);
        Ok(())
    }
}

/// 读取一张照片用于核对；照片自身有问题时返回 None
async fn load(app: &App, nas: &Photos, id: i64) -> Result<Option<Vec<u8>>> {
    let url: Option<String> = app.db.call(move |c| Ok(c.query_row("SELECT m_url FROM photos WHERE id=? AND gone=0", [id], |r| r.get(0)).optional()?)).await?;
    let Some(url) = url else { return Ok(None) };
    match nas.image(&url).await {
        Ok((bytes, _)) => Ok(Some(bytes)),
        Err(e) if is_outage(&e) => Err(outage(app, e)),
        Err(_) => Ok(None),
    }
}

/// 与照片本身无关的错误，应稍后重试
fn is_outage(e: &NasError) -> bool {
    matches!(e, NasError::Unauthorized | NasError::Network(_) | NasError::Certificate)
}

fn outage(app: &App, e: NasError) -> anyhow::Error {
    if matches!(e, NasError::Unauthorized) {
        app.nas.set_expired();
    }
    e.into()
}

// ---- 分组 ----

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
    fn batchable(&self) -> bool {
        self.tier == "same" && !self.photos.iter().any(|p| p.camera || p.live || p.width * p.height * p.size == 0)
    }
}

/// 当前范围内需要用户决定的全部分组。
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
        WHERE {} AND {} AND NOT EXISTS (SELECT 1 FROM dup_dismissed x WHERE x.a=d.a AND x.b=d.b)", free("pa."), free("pb.")))?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, Like { kind: r.get(2)?, score: r.get(3)?, overlap: r.get(4)? })))?.collect::<Result<_, _>>()?;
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

pub fn list(c: &Connection, tier: &str, offset: usize, limit: usize) -> Result<Vec<Group>> {
    Ok(groups(c, &Settings::load(c)?)?.into_iter().filter(|g| g.tier == tier).skip(offset).take(limit).collect())
}

/// 进度：范围内的照片、已算指纹、已比较、读取失败
pub fn progress(c: &Connection, s: &Settings) -> Result<Value> {
    let (total, printed, compared, failed): (i64, i64, i64, i64) = c.query_row(&format!("SELECT count(*), count(x.data), ifnull(sum(x.data IS NOT NULL AND d.photo_id IS NOT NULL),0),
            ifnull(sum(x.data IS NULL AND x.attempts>={MAX_ATTEMPTS}),0) FROM photos p LEFT JOIN cache.prints x ON x.photo_id=p.id AND x.uuid=p.uuid
        LEFT JOIN dup_done d ON d.photo_id=p.id WHERE {}", in_scope(s)), [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
    Ok(json!({"total": total, "printed": printed, "compared": compared, "failed": failed}))
}

pub fn summary(c: &Connection) -> Result<Value> {
    let s = Settings::load(c)?;
    let mut out = progress(c, &s)?;
    let groups = groups(c, &s)?;
    let count = |tier: &str| groups.iter().filter(|g| g.tier == tier).count();
    out["enabled"] = s.find_duplicates.into();
    out["inherit_albums"] = s.inherit_albums.into();
    out["keep_one"] = s.keep_one.into();
    out["groups"] = json!({"same": count("same"), "cropped": count("cropped"), "different": count("different")});
    out["incomplete"] = c.prepare("SELECT 1 FROM dup_pairs d JOIN photos p ON p.id IN (d.a, d.b) AND p.gone=0
        WHERE NOT EXISTS (SELECT 1 FROM photo_info i WHERE i.photo_id=p.id)")?.exists([])?.into();
    out["removing"] = c.query_row("SELECT count(*) FROM removals WHERE state IN ('queued','working')", [], |r| r.get::<_, i64>(0))?.into();
    out["remove_error"] = c.query_row("SELECT error FROM removals r JOIN photos p ON p.id=r.photo_id AND p.gone=0 WHERE state='failed' ORDER BY updated_at DESC LIMIT 1",
        [], |r| r.get::<_, Option<String>>(0)).optional()?.flatten().into();
    Ok(out)
}

// ---- 用户的决定 ----

#[derive(Deserialize)]
pub struct Choice {
    /// 组内全部照片（用户当时看到的）
    pub photos: Vec<i64>,
    /// 其中要移到回收站的
    pub remove: Vec<i64>,
}

/// 记录用户的选择。返回（批次号，待删数量）；不符合条件时返回给用户看的原因。
pub fn resolve(c: &Connection, choices: &[Choice]) -> Result<Result<(i64, usize), &'static str>> {
    let s = Settings::load(c)?;
    let current = groups(c, &s)?;
    let mut plan = vec![];
    for choice in choices {
        let Some(group) = current.iter().find(|g| choice.photos.iter().all(|id| g.photos.iter().any(|p| p.id == *id)) && choice.photos.contains(&g.photos[0].id)) else {
            return Ok(Err("这组照片已经变化，请刷新后再试"));
        };
        // 按质量排好序的保留名单；页面打开后新加入这一组的照片不受影响
        let keep: Vec<i64> = group.photos.iter().map(|p| p.id).filter(|id| choice.photos.contains(id) && !choice.remove.contains(id)).collect();
        if choice.photos.len() < 2 || !choice.remove.iter().all(|id| choice.photos.contains(id)) {
            return Ok(Err("选择无效"));
        }
        if keep.is_empty() && s.keep_one {
            return Ok(Err("每组至少要保留一张。可以在设置里关闭这个限制"));
        }
        if choices.len() > 1 && (!group.batchable() || keep.is_empty()) {
            return Ok(Err("只有几乎相同的照片可以批量处理"));
        }
        for id in &choice.remove {
            if c.prepare_cached("SELECT 1 FROM writes WHERE photo_id=? AND state<>'done'")?.exists([id])? {
                return Ok(Err("有照片正在等待加入相册，请稍后再试"));
            }
        }
        plan.push((choice, keep));
    }
    let (batch, now) = (review::next_batch(c)?, db::now());
    let mut count = 0;
    for (choice, keep) in plan {
        for &id in &choice.remove {
            c.prepare_cached("INSERT OR REPLACE INTO removals (photo_id, keep, inherit, batch, created_at, updated_at) VALUES (?1,?2,?3,?4,?5,?5)")?
                .execute(params![id, serde_json::to_string(&keep)?, s.inherit_albums, batch, now])?;
            if s.inherit_albums {
                inherit(c, id, &keep, batch, now)?;
            }
            count += 1;
        }
        dismiss_pairs(c, &keep, batch)?; // 都保留的，视为已经看过
    }
    Ok(Ok((batch, count)))
}

/// 整组标记为不是重复
pub fn dismiss(c: &Connection, photos: &[i64]) -> Result<i64> {
    let batch = review::next_batch(c)?;
    dismiss_pairs(c, photos, batch)?;
    Ok(batch)
}

fn dismiss_pairs(c: &Connection, photos: &[i64], batch: i64) -> Result<()> {
    let list = serde_json::to_string(photos)?;
    c.execute("INSERT OR IGNORE INTO dup_dismissed SELECT a, b, ?2 FROM dup_pairs
        WHERE a IN (SELECT value FROM json_each(?1)) AND b IN (SELECT value FROM json_each(?1))", params![list, batch])?;
    Ok(())
}

/// 待删照片所在、而保留的照片都不在的相册
fn missing_albums(c: &Connection, photo: i64, keep: &[i64]) -> Result<Vec<i64>> {
    Ok(c.prepare_cached("SELECT m.album_id FROM members m JOIN albums a ON a.id=m.album_id AND a.gone=0 WHERE m.photo_id=?1
        AND NOT EXISTS (SELECT 1 FROM members k WHERE k.album_id=m.album_id AND k.photo_id IN (SELECT value FROM json_each(?2)))")?
        .query_map(params![photo, serde_json::to_string(keep)?], |r| r.get(0))?.collect::<Result<_, _>>()?)
}

/// 让保留的照片加入这些相册；与用户在审核页确认的效果相同。返回还缺几个。
fn inherit(c: &Connection, photo: i64, keep: &[i64], batch: i64, since: i64) -> Result<usize> {
    let Some(&best) = keep.first() else { return Ok(0) };
    let missing = missing_albums(c, photo, keep)?;
    for &album in &missing {
        // 已在队列里（包括失败、等用户重试的）就继续等
        if !c.prepare_cached("SELECT 1 FROM writes WHERE photo_id=? AND album_id=? AND state<>'done'")?.exists([best, album])? {
            review::decide(c, best, album, true, batch)?;
            c.prepare_cached("UPDATE writes SET created_at=? WHERE photo_id=? AND album_id=? AND state='queued'")?.execute([since, best, album])?;
        }
    }
    if !missing.is_empty() {
        crate::suggest::derive(c, best, &Settings::load(c)?)?;
    }
    Ok(missing.len())
}

// ---- 删除 ----

const REMOVE_BATCH: usize = 50;
/// 相册信息超过这个时间就先同步，免得漏掉用户刚在飞牛里做的归类
const FRESH: i64 = 600;

enum Plan {
    Nothing,
    /// 需要先同步
    Stale,
    Ready {
        photos: Vec<i64>,
        /// 其中有以前试过、但没确认结果的
        tried: bool,
        canceled: Vec<String>,
    },
}

fn plan(c: &Connection, delay: i64) -> Result<Plan> {
    let now = db::now();
    let due: Vec<(i64, String, bool, i64, i64, u32, String, bool)> = c.prepare_cached(&format!("SELECT r.photo_id, r.keep, r.inherit, r.batch, r.created_at, r.attempts, p.name, r.state='working' OR r.error IS NOT NULL
        FROM removals r JOIN photos p ON p.id=r.photo_id WHERE r.state IN ('queued','working') AND r.created_at<=? ORDER BY r.attempts, r.created_at, r.photo_id LIMIT {}", REMOVE_BATCH * 20))?
        .query_map([now - delay], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?)))?.collect::<Result<_, _>>()?;
    if due.is_empty() {
        return Ok(Plan::Nothing);
    }
    if now - db::get(c, "last_sync")?.unwrap_or(0i64) > FRESH {
        return Ok(Plan::Stale);
    }
    let end = |photo: i64, state: &str, why: Option<&str>| c.execute("UPDATE removals SET state=?, error=?, updated_at=? WHERE photo_id=?", params![state, why, now, photo]);
    let (mut photos, mut tried, mut canceled) = (vec![], false, vec![]);
    for (photo, keep, inherit_albums, batch, since, attempts, name, unsure) in due {
        if photos.len() == REMOVE_BATCH {
            break;
        }
        let keep: Vec<i64> = serde_json::from_str(&keep)?;
        let mut alive = vec![];
        for id in &keep {
            if c.prepare_cached("SELECT 1 FROM photos WHERE id=? AND gone=0")?.exists([id])? {
                alive.push(*id);
            }
        }
        if !c.prepare_cached("SELECT 1 FROM photos WHERE id=? AND gone=0")?.exists([photo])? {
            end(photo, "done", None)?; // 用户已经自己删了，或上次其实成功了
        } else if alive.is_empty() && !keep.is_empty() {
            end(photo, "canceled", Some("要保留的照片已不在图库里"))?;
            canceled.push(name);
        } else if (inherit_albums && inherit(c, photo, &alive, batch, since)? > 0)
            || c.prepare_cached("SELECT 1 FROM writes WHERE photo_id=? AND state IN ('queued','writing')")?.exists([photo])? {
            continue; // 等相册写入完成
        } else if attempts == 0 || photos.is_empty() {
            end(photo, "working", None)?;
            photos.push(photo);
            tried |= unsure;
            // 失败过的单独重试，避免一张有问题的照片连累整批
            if attempts > 0 {
                break;
            }
        }
    }
    Ok(Plan::Ready { photos, tried, canceled })
}

/// 执行一批用户确认过的删除，`delay` 秒内的仍可撤销，不处理。返回下次检查前要等的时间，None 表示没有事做。
pub async fn remove_step(app: &App, delay: i64) -> Result<Option<Duration>> {
    let Some(nas) = app.nas.photos() else { return Ok(None) };
    let _busy = app.nas_busy.lock().await;
    let (photos, tried, canceled) = match app.db.tx(move |c| plan(c, delay)).await? {
        Plan::Nothing => return Ok(None),
        Plan::Stale => {
            app.sync_now.store(true, std::sync::atomic::Ordering::Relaxed);
            app.wake.notify_one();
            return Ok(None);
        }
        Plan::Ready { photos, tried, canceled } => (photos, tried, canceled),
    };
    for name in canceled {
        app.event("warn", format!("没有删除 {name}：要保留的照片已不在图库里")).await;
    }
    if photos.is_empty() {
        return Ok(None);
    }
    let result = async {
        let mut left = photos.clone();
        if tried {
            // 上次可能已经成功但没来得及记录，先看哪些还在
            let all = nas.gallery_ids().await?;
            left.retain(|p| all.contains(p));
        }
        if left.is_empty() {
            return Ok(HashSet::new());
        }
        nas.recycle(&left).await?;
        nas.gallery_ids().await
    }.await;
    if let Err(NasError::Unauthorized) = &result {
        app.nas.set_expired();
    }
    let (removed, error) = app.db.tx(move |c| finish(c, &photos, result)).await?;
    if removed > 0 {
        app.event("info", format!("已把 {removed} 张重复照片移到飞牛相册的回收站")).await;
    }
    let Some((error, gave_up)) = error else { return Ok(Some(Duration::ZERO)) };
    if gave_up {
        app.event("error", format!("重复照片没有移到回收站，已放弃：{error}。照片仍在图库里，可以在查重页重新选择")).await;
    } else {
        app.event("warn", format!("移到回收站未成功，稍后重试：{error}")).await;
    }
    Ok(Some(Duration::from_secs(30)))
}

fn finish(c: &Connection, photos: &[i64], result: fnos::Result<HashSet<i64>>) -> Result<(usize, Option<(String, bool)>)> {
    let now = db::now();
    let (left, error, blame) = match result {
        Ok(left) => (left, "飞牛报告成功，但照片仍在图库里".to_string(), true),
        // 连不上 NAS 不是照片的问题，不计次数
        Err(e) => (photos.iter().copied().collect(), e.to_string(), !is_outage(&e)),
    };
    let (mut removed, mut failed, mut gave_up) = (0, false, false);
    for &photo in photos {
        if !left.contains(&photo) {
            review::set_gone(c, photo, true)?;
            c.execute("UPDATE removals SET state='done', error=NULL, updated_at=? WHERE photo_id=?", [now, photo])?;
            removed += 1;
            continue;
        }
        failed = true;
        let state: String = c.query_row("UPDATE removals SET attempts=attempts+?1, state=iif(attempts+?1>=?2,'failed','queued'), error=?3, updated_at=?4
            WHERE photo_id=?5 RETURNING state", params![blame, MAX_ATTEMPTS, error, now, photo], |r| r.get(0))?;
        gave_up |= state == "failed";
    }
    Ok((removed, failed.then_some((error, gave_up))))
}

/// 撤销：取消还没开始的删除，恢复被隐藏的分组。返回（取消的数量，来不及的数量）。
pub fn undo(c: &Connection, batch: i64) -> Result<(usize, usize)> {
    let canceled = c.execute("DELETE FROM removals WHERE batch=? AND state='queued' AND attempts=0", [batch])?;
    let late: i64 = c.query_row("SELECT count(*) FROM removals WHERE batch=? AND state IN ('working','done')", [batch], |r| r.get(0))?;
    let shown = c.execute("DELETE FROM dup_dismissed WHERE batch=?", [batch])?;
    Ok((canceled.max(usize::from(shown > 0)), late as usize))
}
