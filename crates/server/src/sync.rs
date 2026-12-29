//! 扫描：把飞牛的相册和图库同步到本地数据库，记下每张照片的时间、格式和所在相册。只读，不改动飞牛。
//!
//! 每隔几小时完整扫描一遍。其余时间每两分钟问一次飞牛有哪些相册、每天有多少张照片，和上次的记录（[`Seen`]）一比，
//! 只读有变化的部分。没有变化时只有两个请求，也不动数据库。

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::atomic::Ordering::Relaxed;
use std::time::{Duration, Instant};

use anyhow::Result;
use fnos::{Album, Date, Error, Photo, Photos, ThumbnailStatus};
use rusqlite::{Connection, OptionalExtension, params};

use crate::app::App;
use crate::db;
use crate::settings::Settings;
use crate::suggest;

/// 相机格式：基本都是实拍照片
pub const CAMERA_KINDS: &str = "'heic','heif','cr2','cr3','dng','nef','arw','raf','rw2','orf'";

/// 一次最多单独读多少天，新的在前，余下的下次接着读
const MAX_DAYS: usize = 100;
/// 某一天没读全，或者还有照片没生成好缩略图时，每次都再读，最多这么多次（约一小时），然后等下次完整扫描
const RETRIES: u32 = 30;
/// 相册或照片突然少了一大半，过了这么久还是这样才相信
pub const DOUBT: Duration = Duration::from_secs(600);
/// 没有日期的照片归在这里。飞牛把它们算在哪天说不准，不单独核对，等完整扫描
const UNDATED: Date = (0, 0, 0);

/// 上次读到的飞牛的样子。只在内存里，程序重启后先完整扫描一遍
struct Seen {
    nas: Photos,
    albums: HashMap<i64, Album>,
    days: HashMap<Date, Day>,
}

/// 某一天有哪些照片和视频
#[derive(Default)]
struct Day {
    /// 飞牛给出的数量
    count: usize,
    ids: Vec<i64>,
    /// 单独读过，编号完全准确。否则可能多了几个：完整扫描时是按照片自己的日期分的，飞牛可能把它算在前后一天
    exact: bool,
    /// 还要再读几次
    left: u32,
}

/// 数据库里现在的样子
struct Local {
    albums: usize,
    photos: usize,
    /// 已经不在图库里的照片，包括本程序刚移到回收站的
    gone: HashSet<i64>,
}

/// 从飞牛读到的内容
struct Found {
    /// 全部相册
    albums: HashMap<i64, Album>,
    /// 读过的相册 → 里面的照片。没读的保持原样
    members: HashMap<i64, HashSet<i64>>,
    /// 读过的日子，以及其中的照片
    days: HashMap<Date, Day>,
    photos: Vec<Photo>,
    /// 现在图库里的全部编号
    all: HashSet<i64>,
    /// 每一天都读全了，才能断定哪些照片不在图库里了、哪些被移出了相册
    settled: bool,
}

#[derive(Default)]
struct Changes {
    added: usize,
    removed: usize,
    /// 相册里的照片有增减，参考库可能要更新
    members: bool,
}

#[derive(Default)]
pub struct Watcher {
    seen: Option<Seen>,
    /// 从什么时候开始，相册或照片突然少了一大半
    pub few_albums: Option<Instant>,
    pub few_photos: Option<Instant>,
}

impl Watcher {
    /// 有没有这次登录的记录。没有时要先完整扫描
    pub fn knows(&self, nas: &Photos) -> bool {
        self.seen.as_ref().is_some_and(|s| s.nas.same(nas))
    }

    /// `whole`：全部读一遍；否则只读和上次不同的部分。返回是否有变化。
    ///
    /// 任何一步失败都整体放弃，避免把没读到的当成已删除。
    pub async fn scan(&mut self, app: &App, nas: &Photos, whole: bool) -> Result<bool> {
        let _busy = app.nas_busy.lock().await;
        if whole {
            app.phase("scanning");
        }
        let local = app.db.call(|c| Ok(Local {
            albums: ids(c, "SELECT id FROM albums WHERE gone=0")?.len(),
            photos: c.query_row("SELECT count(*) FROM photos WHERE gone=0", [], |r| r.get::<_, u32>(0))? as usize,
            gone: ids(c, "SELECT id FROM photos WHERE gone=1")?.into_iter().collect(),
        })).await?;
        let found = self.fetch(app, nas, whole, &local).await;
        let Some(found) = app.nas.check(found)? else {
            app.scanned(false);
            return Ok(false);
        };
        let (found, changes, changed) = app.db.tx(move |c| {
            let before = c.total_changes();
            let changes = apply(c, &found)?;
            let changed = c.total_changes() > before;
            if whole || changed {
                suggest::derive_all(c, &Settings::load(c)?)?;
            }
            if whole {
                db::set(c, "last_sync", &db::now())?;
            }
            Ok((found, changes, changed))
        }).await?;

        // 已经存进数据库，才更新记录
        if whole {
            self.seen = None;
        }
        let seen = self.seen.get_or_insert_with(|| Seen { nas: nas.clone(), albums: HashMap::new(), days: HashMap::new() });
        seen.albums = found.albums;
        seen.days.extend(found.days);
        seen.days.retain(|_, d| d.count > 0 || d.left > 0 || !d.ids.is_empty());

        if whole || changes.members {
            app.refs_dirty.store(true, Relaxed);
        }
        app.scanned(changed);
        let what: Vec<_> = [("新增", changes.added), ("移除", changes.removed)].into_iter().filter(|(_, n)| *n > 0).map(|(what, n)| format!("{what} {n} 张")).collect();
        if !what.is_empty() {
            app.event("info", format!("{}：{}", if whole { "完整扫描完成" } else { "扫描到变化" }, what.join("，"))).await;
        }
        Ok(changed)
    }

    /// 读取和上次不同的部分；`whole` 时全部读一遍。没有任何变化时返回 None
    async fn fetch(&mut self, app: &App, nas: &Photos, whole: bool, local: &Local) -> fnos::Result<Option<Found>> {
        let before = self.seen.as_ref().filter(|_| !whole);
        let albums = nas.albums().await?;
        believe(&mut self.few_albums, "相册", local.albums, albums.len())?;
        // 先读相册，后读图库：从相册里消失的照片，才分得清是删了还是移出了相册
        let mut members = HashMap::new();
        for a in albums.iter().filter(|a| before.and_then(|b| b.albums.get(&a.album_id)) != Some(a)) {
            app.phase("scanning");
            members.insert(a.album_id, nas.album_photos(a.album_id).await?);
        }

        // 完整扫描时先按照片自己的日期分到每一天，再和飞牛给出的数量核对
        let (mut photos, mut days) = (vec![], HashMap::<Date, Day>::new());
        if before.is_none() {
            photos = nas.gallery().await?;
            for p in &photos {
                let d = days.entry(date(&p.date_time).unwrap_or(UNDATED)).or_default();
                d.count += 1;
                d.ids.push(p.id);
                if waiting(p) {
                    d.left = RETRIES;
                }
            }
        }
        let timeline = nas.timeline().await?;
        believe(&mut self.few_photos, "照片", local.photos, timeline.values().sum())?;

        let known = before.map_or(&days, |b| &b.days);
        let mut todo: Vec<(bool, Date, usize, u32)> = timeline.keys().chain(known.keys()).copied().collect::<BTreeSet<_>>().into_iter().rev().filter_map(|day| {
            let count = timeline.get(&day).copied().unwrap_or(0);
            // 数量没变，但本程序刚删过其中的照片：可能正好又来了一张新的
            let replaced = |d: &Day| before.is_some() && d.ids.iter().any(|id| local.gone.contains(id));
            match known.get(&day) {
                _ if day == UNDATED => None,
                Some(d) if d.count == count && !replaced(d) => (before.is_some() && d.left > 0).then(|| (d.exact, day, count, d.left - 1)),
                _ => Some((false, day, count, RETRIES)),
            }
        }).collect();
        if let Some(b) = before && members.is_empty() && todo.is_empty() && albums.len() == b.albums.len() {
            return Ok(None);
        }

        // 只是在等缩略图的日子排在后面，这次轮不到也不要紧
        todo.sort_by_key(|(calm, ..)| *calm);
        let rushed = todo.iter().filter(|(calm, ..)| !calm).count() > MAX_DAYS;
        todo.truncate(MAX_DAYS);
        let (mut read, mut settled) = (HashMap::<Date, Day>::new(), !rushed);
        while let Some((_, day, count, left)) = todo.pop() {
            app.phase("scanning");
            let (mut list, refused) = match nas.day(day).await {
                Err(e) if !e.is_outage() => (vec![], true), // 飞牛给不出这一天，不影响别的日子
                list => (list?, false),
            };
            if left == 0 {
                // 飞牛生成失败的，可能只是文件当时还没传完。等了这么久仍然失败，就照样试着识别一次
                list.iter_mut().filter(|p| p.thumbnail == ThumbnailStatus::Failed).for_each(|p| p.thumbnail = ThumbnailStatus::Ready);
            }
            let full = !refused && (list.len() >= count || left == 0);
            settled &= full || left == 0;
            let mut d = Day { count, exact: full, left: if full && !list.iter().any(waiting) { 0 } else { left }, ids: list.iter().map(|p| p.id).collect() };
            // 没读全，或者这次要读的太多、顾不上看前后两天：原有的先当作都还在
            if let Some(old) = known.get(&day).filter(|old| !full || rushed && !old.exact) {
                d.exact = false;
                d.ids.extend(old.ids.iter().filter(|id| !local.gone.contains(id)));
                d.ids.sort_unstable();
                d.ids.dedup();
            }
            read.insert(day, d);
            photos.extend(list);
            if todo.is_empty() && !rushed {
                // 照片自己的日期和飞牛算的可能差一天，一进一出时数量看不出来。名单对不上的，要接着读：
                // 归在某一天、却在别处读到了，那一天要核对；归在这一天、却没有读到，前后两天也没有，才能断定它不在了
                let listed: HashSet<i64> = read.values().flat_map(|d| &d.ids).copied().collect();
                let mut more = BTreeSet::new();
                for (day, d) in known.iter().filter(|(day, d)| !d.exact && **day != UNDATED) {
                    if !read.contains_key(day) {
                        more.extend(d.ids.iter().any(|id| listed.contains(id)).then_some(*day));
                    } else if d.ids.iter().any(|id| !listed.contains(id) && !local.gone.contains(id)) {
                        more.extend(timeline.range(..day).next_back().map(|(day, _)| *day));
                        more.extend(timeline.range(day..).map(|(day, _)| *day).nth(usize::from(timeline.contains_key(day))));
                    }
                }
                todo.extend(more.into_iter().filter(|day| !read.contains_key(day) && known.get(day).is_none_or(|d| !d.exact))
                    .map(|day| (false, day, timeline.get(&day).copied().unwrap_or(0), RETRIES)));
            }
        }
        days.extend(read);

        let same = before.iter().flat_map(|b| &b.days).filter(|(day, _)| !days.contains_key(day)).map(|(_, d)| d);
        let all = days.values().chain(same).flat_map(|d| &d.ids).copied().collect();
        Ok(Some(Found { albums: albums.into_iter().map(|a| (a.album_id, a)).collect(), members, days, photos, all, settled }))
    }
}

/// 相册或照片突然少了一大半，多半是飞牛还没准备好（例如刚开机）。当真的话，待审核的照片会全部消失、确认过的会退回审核，所以要多等一阵
fn believe(since: &mut Option<Instant>, what: &str, known: usize, now: usize) -> fnos::Result<()> {
    if now * 2 >= known {
        *since = None;
    } else if since.get_or_insert_with(Instant::now).elapsed() < DOUBT {
        return Err(Error::Protocol(format!("{what}数量突然从 {known} 变成 {now}，可能还没准备好。过 10 分钟仍然这样，才会当作已经删除")));
    }
    Ok(())
}

/// `YYYY:MM:DD HH:mm:ss` 里的日期
fn date(taken: &str) -> Option<Date> {
    let mut v = taken.get(..10)?.split(':');
    Some((v.next()?.parse().ok()?, v.next()?.parse().ok()?, v.next()?.parse().ok()?))
}

/// 还没有缩略图，过一会儿可能就有了
fn waiting(p: &Photo) -> bool {
    p.category != "video" && p.thumbnail != ThumbnailStatus::Unsupported && p.medium_url().is_none()
}

fn ids(c: &Connection, sql: &str) -> Result<Vec<i64>> {
    Ok(c.prepare_cached(sql)?.query_map([], |r| r.get(0))?.collect::<Result<_, _>>()?)
}

/// 记下飞牛里的相册封面。地址里有照片的编号和 uuid，由此找到图库里的那一张
pub fn put_cover(c: &Connection, a: &Album) -> Result<()> {
    let id = a.poster_url.split('/').find_map(|part| part.parse::<i64>().ok());
    let photo: Option<i64> = c.prepare_cached("SELECT id FROM photos WHERE id=? AND uuid<>'' AND instr(?, uuid)")?
        .query_row(params![id, a.poster_url], |r| r.get(0)).optional()?;
    c.prepare_cached("INSERT INTO album_covers VALUES (?1,?2,?3) ON CONFLICT (album_id) DO UPDATE SET url=?2, photo_id=?3 WHERE url<>?2 OR photo_id IS NOT ?3")?
        .execute(params![a.album_id, a.poster_url, photo])?;
    Ok(())
}

/// 存进数据库。只改不同的地方：没有变化时，开着的网页也不用重新读取
fn apply(c: &Connection, f: &Found) -> Result<Changes> {
    let mut out = Changes::default();
    let mut put = c.prepare("INSERT INTO albums (id, name, photo_count) VALUES (?1,?2,?3)
        ON CONFLICT (id) DO UPDATE SET name=?2, photo_count=?3, gone=0 WHERE gone=1 OR name<>?2 OR photo_count<>?3")?;
    for a in f.albums.values() {
        put.execute(params![a.album_id, a.album_name, a.photo_count])?;
    }
    for id in ids(c, "SELECT id FROM albums WHERE gone=0")?.into_iter().filter(|id| !f.albums.contains_key(id)) {
        c.execute("UPDATE albums SET gone=1 WHERE id=?", [id])?;
    }

    let mut here = c.prepare("SELECT 1 FROM photos WHERE id=? AND gone=0")?;
    // 同一 id 换了 uuid，说明飞牛重建过图库，旧的识别结果作废
    let mut stale = c.prepare("DELETE FROM photos WHERE id=? AND uuid<>?")?;
    let mut put = c.prepare("INSERT INTO photos (id, uuid, name, kind, taken, m_url, s_url) VALUES (?1,?2,?3,?4,?5,?6,?7)
        ON CONFLICT (id) DO UPDATE SET name=?3, kind=?4, taken=?5, m_url=iif(?6='', m_url, ?6), s_url=iif(?7='', s_url, ?7), gone=0
        WHERE gone=1 OR name<>?3 OR kind<>?4 OR taken<>?5 OR ?6 NOT IN ('', m_url) OR ?7 NOT IN ('', s_url)")?;
    let mut info = c.prepare("INSERT INTO photo_info VALUES (?1,?2,?3,?4,?5) ON CONFLICT (photo_id) DO UPDATE SET width=?2, height=?3, size=?4, live=?5
        WHERE width<>?2 OR height<>?3 OR size<>?4 OR live<>?5")?;
    for p in f.photos.iter().filter(|p| p.category != "video") {
        // 刚上传的可能还没有缩略图：先记下来，有了再识别
        let m = p.medium_url().unwrap_or_default();
        out.added += usize::from(!here.exists([p.id])?);
        if stale.execute(params![p.id, p.uuid])? > 0 {
            c.execute("DELETE FROM decisions WHERE photo_id=?", [p.id])?;
            c.execute("DELETE FROM writes WHERE photo_id=?", [p.id])?;
        }
        put.execute(params![p.id, p.uuid, p.file_name, p.file_type.to_lowercase(), p.date_time, m, p.small_url().unwrap_or(m)])?;
        info.execute([p.id, p.width, p.height, p.file_size, i64::from(p.is_live != 0)])?;
    }
    if f.settled {
        for id in ids(c, "SELECT id FROM photos WHERE gone=0")?.into_iter().filter(|id| !f.all.contains(id)) {
            out.removed += c.execute("UPDATE photos SET gone=1 WHERE id=?", [id])?;
        }
    }

    // 照片可能比封面晚出现，所以每次都核对全部封面
    for a in f.albums.values() {
        put_cover(c, a)?;
    }

    let mut moved = c.execute("DELETE FROM members WHERE album_id NOT IN (SELECT id FROM albums WHERE gone=0)", [])?;
    let mut had = c.prepare("SELECT photo_id FROM members WHERE album_id=?")?;
    let mut join = c.prepare("INSERT INTO members VALUES (?,?)")?;
    let mut leave = c.prepare("DELETE FROM members WHERE album_id=? AND photo_id=?")?;
    for (album, now) in &f.members {
        let had: HashSet<i64> = had.query_map([album], |r| r.get(0))?.collect::<Result<_, _>>()?;
        for photo in now.difference(&had) {
            moved += join.execute([album, photo])?;
        }
        for photo in had.difference(now) {
            moved += leave.execute([album, photo])?;
        }
    }
    out.members = moved > 0;

    if f.settled {
        // 加入过相册，后来又被移出、或相册被删了：重新审核，不再建议原来的角色
        let loose = "NOT EXISTS (SELECT 1 FROM members m WHERE m.photo_id=p.id)
            AND NOT EXISTS (SELECT 1 FROM writes w WHERE w.photo_id=p.id AND w.state<>'done')";
        c.execute(&format!("UPDATE decisions SET accepted=0 WHERE accepted=1 AND photo_id IN (SELECT p.id FROM photos p WHERE p.gone=0 AND {loose})"), [])?;
        c.execute(&format!("UPDATE photos AS p SET verdict=NULL, verdict_batch=NULL WHERE p.verdict='done' AND p.gone=0 AND {loose}"), [])?;
    }
    Ok(out)
}
