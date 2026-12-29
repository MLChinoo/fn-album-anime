//! 两次完整扫描之间：每两分钟问一次飞牛，只读有变化的部分，也不能漏掉照片。

use std::collections::HashMap;
use std::time::{Duration, Instant};

use super::fake::Change;
use super::*;
use crate::{duplicates, engine, review, sync};

/// 没有变化时的全部请求
const QUIET: [&str; 2] = ["相册列表", "每天的张数"];

impl World {
    /// 用户往飞牛里传了一张照片
    fn upload(&self, id: i64, day: &'static str, text: &str) {
        let mut n = self.nas.lock().unwrap();
        n.photos.insert(id, text.into());
        n.days.insert(id, day);
    }

    /// 用户在飞牛里删了一张照片
    fn delete(&self, id: i64) {
        self.nas.lock().unwrap().delete(id);
    }

    async fn here(&self, id: i64) -> bool {
        self.app.db.call(move |c| Ok(c.prepare("SELECT 1 FROM photos WHERE id=? AND gone=0")?.exists([id])?)).await.unwrap()
    }

    /// 数据库和飞牛有哪些不同
    async fn differences(&self) -> String {
        let ours = self.app.db.call(|c| {
            let list = |sql: &str| Ok::<BTreeSet<String>, anyhow::Error>(c.prepare(sql)?.query_map([], |r| r.get(0))?.collect::<Result<_, _>>()?);
            list("SELECT '照片'||id||' '||substr(taken,1,10) FROM photos WHERE gone=0 UNION ALL SELECT '相册'||id FROM albums WHERE gone=0 UNION ALL SELECT '相册'||album_id||'里的'||photo_id FROM members")
        }).await.unwrap();
        let n = self.nas.lock().unwrap();
        let theirs: BTreeSet<String> = n.photos.keys().filter(|id| !n.videos.contains(id)).map(|id| format!("照片{id} {}", n.day(*id)))
            .chain(n.albums.iter().flat_map(|(album, photos)| photos.iter().map(move |p| format!("相册{album}里的{p}")).chain([format!("相册{album}")]))).collect();
        let show = |what: &str, a: &BTreeSet<String>, b: &BTreeSet<String>| a.difference(b).map(|x| format!("{what} {x}；")).collect::<String>();
        show("多了", &ours, &theirs) + &show("少了", &theirs, &ours)
    }

    async fn last_event(&self) -> String {
        self.text("SELECT message AS x FROM (SELECT message FROM events ORDER BY id DESC LIMIT 1)").await
    }

    /// 数据库至今改了多少处，和网页判断要不要刷新的依据一样
    async fn edits(&self) -> u64 {
        self.app.db.call(|c| Ok(c.total_changes())).await.unwrap()
    }
}

const DAYS: [&str; 14] = ["2026:05:01", "2026:05:02", "2026:05:03", "2026:05:04", "2026:05:05", "2026:05:06", "2026:05:07",
    "2026:05:08", "2026:05:09", "2026:05:10", "2026:05:12", "2026:05:13", "2026:05:14", "2026:05:20"];

/// 可重复的随机数
struct Dice(u64);

impl Dice {
    fn roll(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 20) as usize % n
    }

    /// 照片上的日期，以及飞牛把它算在哪天。五分之一差一天
    fn day(&mut self) -> (&'static str, &'static str) {
        let day = self.roll(DAYS.len());
        let shift = [0, 0, 0, 0, 0, 0, 0, 0, -1, 1][self.roll(10)];
        (DAYS[day], DAYS[day.saturating_add_signed(shift).min(DAYS.len() - 1)])
    }
}

/// 上次完全一致以来，哪天有照片进（1）或出（-1）。同一天既进又出是看不出来的，要避开
#[derive(Default)]
struct Days(HashMap<&'static str, i32>);

impl Days {
    const ANY: i32 = 0; // 本程序刚删过照片的日子会重新读，不限进出
    const NONE: i32 = 2;

    fn allow(&mut self, day: &'static str, sign: i32) -> bool {
        let s = *self.0.entry(day).or_insert(sign);
        s == sign || s == Self::ANY
    }

    /// 那一天可能已经重新读过了，直到下次完全一致之前都不再改
    fn close(&mut self) {
        self.0.values_mut().filter(|s| **s == Self::ANY).for_each(|s| *s = Self::NONE);
    }
}

async fn random_changes(seed: u64) {
    let mut dice = Dice(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let mut w = World::new(&[]).await;
    w.settings(|s| s.paused = true).await; // 只看扫描
    let mut log = vec![];
    for id in 1000..1060 {
        let (day, listed) = dice.day();
        w.upload(id, day, "real");
        w.nas.lock().unwrap().listed.insert(id, listed);
        log.push(format!("原有 {id} {day}→{listed}"));
    }
    w.sync().await;
    assert_eq!(w.differences().await, "", "{seed}：{log:#?}");

    let mut next = 2000;
    let mut days = Days::default();
    let mut settled: BTreeSet<i64> = w.nas.lock().unwrap().photos.keys().copied().collect();
    for round in 0..40 {
        let midway = dice.roll(4) == 0;
        for _ in 0..dice.roll(6) {
            let (photo, from, album) = {
                let n = w.nas.lock().unwrap();
                let photos: Vec<i64> = n.photos.keys().copied().filter(|id| *id >= 1000).collect();
                let photo = photos[dice.roll(photos.len())];
                (photo, n.listed(photo), *n.albums.keys().nth(dice.roll(n.albums.len())).unwrap())
            };
            let (day, listed) = dice.day();
            next += 1;
            let new = next;
            let (what, change): (String, Change) = match dice.roll(13) {
                0..4 if days.allow(listed, 1) => {
                    let video = dice.roll(6) == 0;
                    (format!("上传 {new} {day}→{listed} {video}"), Box::new(move |n| {
                        n.photos.insert(new, "real".into());
                        (n.days.insert(new, day), n.listed.insert(new, listed));
                        n.videos.extend(video.then_some(new));
                    }))
                }
                4..7 if days.allow(from, -1) => (format!("删除 {photo} {from}"), Box::new(move |n| n.delete(photo))),
                7 if !midway && days.allow(from, -1) && !w.nas.lock().unwrap().videos.contains(&photo) => {
                    days.0.insert(from, Days::ANY);
                    w.app.db.tx(move |c| review::set_gone(c, photo, true)).await.unwrap();
                    (format!("本程序删除 {photo} {from}"), Box::new(move |n| n.delete(photo)))
                }
                8 if listed != from && days.allow(from, -1) && days.allow(listed, 1) => (format!("改日期 {photo} {from}→{listed} {day}"),
                    Box::new(move |n| if n.photos.contains_key(&photo) { (n.days.insert(photo, day), n.listed.insert(photo, listed)); })),
                9 | 10 => (format!("加入 {photo} 相册 {album}"), Box::new(move |n| if n.photos.contains_key(&photo) && let Some(a) = n.albums.get_mut(&album) { a.insert(photo); })),
                11 => (format!("移出 {photo} 相册 {album}，没有就新建"), Box::new(move |n| if let Some(a) = n.albums.get_mut(&album) && !a.remove(&photo) && n.photos.contains_key(&photo) {
                    n.albums.insert(new, [photo].into());
                })),
                12 if album > 1000 => (format!("删相册 {album}"), Box::new(move |n| { n.albums.remove(&album); })),
                _ => continue,
            };
            let mut n = w.nas.lock().unwrap();
            let after = if midway { 1 + dice.roll(8) } else { 0 };
            log.push(format!("{round} {what}，{after}"));
            if midway { n.later.push((after, change)) } else { change(&mut n) }
        }

        let broken = (dice.roll(6) == 0).then(|| (["相册", "每天的张数", "2026:05"][dice.roll(3)], dice.roll(2) == 0));
        {
            let mut n = w.nas.lock().unwrap();
            n.broken = broken;
            n.skipped = if dice.roll(2) == 0 { n.photos.keys().copied().filter(|_| dice.roll(15) == 0).collect() } else { Default::default() };
        }
        let how = dice.roll(6);
        match how {
            0 => w.scanner.watcher = Default::default(), // 重启后的完整扫描
            1 => w.app.sync_soon(),
            _ => w.app.look_soon(),
        }
        log.push(format!("{round} 扫描 {how}，{broken:?}，漏读 {:?}", w.nas.lock().unwrap().skipped));
        for _ in 0..3 {
            let _ = w.scanner.step().await;
        }
        {
            let mut n = w.nas.lock().unwrap();
            n.broken = None;
            std::mem::take(&mut n.later).into_iter().for_each(|(_, change)| change(&mut n));
            settled.retain(|id| n.photos.contains_key(id) && !n.videos.contains(id));
        }
        for &id in &settled {
            assert!(w.here(id).await, "{seed}：{id} 一直在飞牛里，却当成了删除\n{log:#?}");
        }
        days.close();
        if broken.is_none() && !midway {
            assert_eq!(w.differences().await, "", "{seed}：{log:#?}");
            settled = w.nas.lock().unwrap().photos.keys().copied().collect();
            days = Days::default();
        }
    }
}

/// 2025 年的第几天（每月算 28 天）
fn day(i: i64) -> &'static str {
    Box::leak(format!("2025:{:02}:{:02}", 1 + i / 28, 1 + i % 28).into_boxed_str())
}

test! {

async fn a_quiet_library_costs_two_requests() {
    let mut w = World::new(&[(1, "1:0.05"), (2, "real")]).await;
    w.nas.lock().unwrap().videos.insert(2); // 视频也算在每天的数量里
    w.nas.lock().unwrap().covers.insert(1, "/p/api/v1/stream/p/t/103/s/u103");
    w.sync().await;
    let (edits, revision) = (w.edits().await, w.app.status.lock().unwrap().revision);
    for _ in 0..3 {
        w.app.status.lock().unwrap().looked_at = 0;
        assert_eq!(w.look().await, QUIET);
        assert!(w.app.status.lock().unwrap().looked_at > 0);
    }
    assert_eq!((w.edits().await, w.app.status.lock().unwrap().revision), (edits, revision), "数据库没有改动，网页也不用刷新");

    // 两分钟到了才问
    assert_eq!(w.scanner.step().await.unwrap(), Next::Idle);
    assert!(w.nas.lock().unwrap().asked.is_empty());
    w.scanner.looked = Some(Instant::now() - engine::LOOK);
    assert_eq!(w.scanner.step().await.unwrap(), Next::Idle);
    assert_eq!(w.nas.lock().unwrap().asked, QUIET);
}

async fn new_photos_are_found_without_a_full_scan() {
    let mut w = World::new(&[(1, "1:0.05")]).await;
    w.scan().await;
    w.upload(2, "2026:02:02", "2:0.05");
    assert_eq!(w.look().await, ["相册列表", "每天的张数", "2026:02:02"]);
    assert_eq!((w.tiers().await, w.last_event().await), ("1=high 2=high".into(), "扫描到变化：新增 1 张".into()));
    w.upload(3, "2026:02:02", "1:0.4");
    w.upload(4, "2020:05:05", "1:0.06"); // 旧照片，现在才传上来
    assert_eq!(w.look().await[2..], ["2020:05:05", "2026:02:02"]);
    assert_eq!(w.tiers().await, "1=high 2=high 3=unknown 4=high");
    assert_eq!(w.look().await, QUIET);
}

async fn photos_deleted_or_redated_in_fnos_are_followed() {
    let mut w = World::new(&[(1, "1:0.05"), (2, "1:0.06"), (3, "2:0.05")]).await;
    w.nas.lock().unwrap().days.extend([(3, "2026:03:03")]);
    w.sync().await;
    w.delete(2);
    assert_eq!(w.look().await[2..], ["2026:01:01", "2026:03:03"], "没单独读过的，前后一天也要看");
    assert_eq!((w.tiers().await, w.last_event().await), ("1=high 3=high".into(), "扫描到变化：移除 1 张".into()));
    w.delete(3); // 这一天没有别的照片了
    assert_eq!(w.look().await[2..], ["2026:03:03"]);
    assert_eq!(w.tiers().await, "1=high");
    w.nas.lock().unwrap().days.insert(1, "2026:04:04");
    assert_eq!(w.look().await[2..], ["2026:01:01", "2026:04:04"]);
    assert_eq!((w.tiers().await, w.text("SELECT substr(taken,1,10) AS x FROM photos WHERE id=1").await), ("1=high".into(), "2026:04:04".into()));
    assert_eq!(w.look().await, QUIET);
}

async fn album_changes_are_followed() {
    let mut w = World::new(&[(1, "1:0.05"), (2, "2:0.05")]).await;
    w.scan().await;
    let albums = async |w: &World| w.text("SELECT id||name||photo_count AS x FROM albums WHERE gone=0 ORDER BY id").await;
    // 用户自己把照片放进了相册
    w.nas.lock().unwrap().albums.get_mut(&9).unwrap().insert(1);
    assert_eq!(w.look().await, ["相册列表", "相册 9", "每天的张数"]);
    assert_eq!((w.tiers().await, w.counts().await), ("2=high".into(), "22 = 21 sorted + 1 review; 识别 1/1".into()));
    // 又移了出来，同时新建一个相册、给另一个改名和换封面
    {
        let mut n = w.nas.lock().unwrap();
        n.albums.get_mut(&9).unwrap().remove(&1);
        n.albums.insert(10, [2].into());
        n.names.insert(3, "新名字".into());
        n.covers.insert(3, "/p/api/v1/stream/p/t/301/s/u301");
    }
    assert_eq!(w.look().await, ["相册列表", "相册 3", "相册 9", "相册 10", "每天的张数"]);
    assert_eq!(w.tiers().await, "1=high");
    assert_eq!(albums(&w).await, "1角色18 2角色28 3新名字3 9角色91 10角色101");
    assert_eq!(w.text("SELECT photo_id AS x FROM album_covers WHERE album_id=3").await, "301");
    // 删掉相册，照片还在
    w.nas.lock().unwrap().albums.remove(&10);
    assert_eq!(w.look().await, QUIET);
    assert_eq!((w.tiers().await, albums(&w).await), ("1=high 2=high".into(), "1角色18 2角色28 3新名字3 9角色91".into()));
    assert_eq!(w.look().await, QUIET);
}

async fn moving_photos_updates_references_but_own_writes_do_not() {
    let mut w = World::new(&[(1, "1:0.05"), (2, "1:0.06")]).await;
    w.scan().await;
    let look = async |w: &mut World| {
        w.app.look_soon();
        w.scanner.step().await.unwrap();
        w.app.refs_dirty.load(Relaxed)
    };
    // 本程序写入的：相册信息会重新读，但不重排列表，免得审核时跳动
    w.group(1, &[1], &[]).await;
    w.write_all().await;
    let revision = w.app.status.lock().unwrap().revision;
    assert!(!look(&mut w).await);
    assert!(w.nas.lock().unwrap().asked.contains(&"相册 1".into()));
    assert_eq!(w.app.status.lock().unwrap().revision, revision, "写入时已经记过了");
    // 用户自己放进去的，要用来参考
    w.nas.lock().unwrap().albums.get_mut(&1).unwrap().insert(2);
    assert!(look(&mut w).await);
}

/// 飞牛按北京时间分天，照片上写的是当地时间。10 是普通照片，11、12 对调了日子，数量正好一样，看不出来
async fn photos_from_other_time_zones_are_not_lost() {
    let mut w = World::new(&[(1, "1:0.05"), (10, "1:0.06"), (11, "1:0.07"), (12, "1:0.08"), (13, "2:0.05"), (14, "2:0.06"), (15, "2:0.07")]).await;
    {
        let mut n = w.nas.lock().unwrap();
        n.days.extend([(10, "2026:05:05"), (11, "2026:05:05"), (12, "2026:05:04"), (13, "2026:06:06"), (14, "2026:06:07"), (15, "2026:06:08")]);
        n.listed.extend([(11, "2026:05:04"), (12, "2026:05:05")]);
        n.listed.extend([(13, "2026:06:05"), (14, "2026:06:06"), (15, "2026:06:07")]); // 一串都差一天，中间两天数量一样
    }
    let all = "1=high 10=high 11=high 12=high 13=high 14=high 15=high";
    w.sync().await;
    assert_eq!(w.tiers().await, all);
    assert_eq!(w.look().await, QUIET);
    // 那天来了新照片，读到的名单里没有 11，却多了 12
    w.upload(16, "2026:05:05", "real");
    assert_eq!(w.look().await[2..], ["2026:05:05", "2026:05:04"]);
    assert_eq!(w.tiers().await, format!("{} 16=unknown", all));
    // 真的删了，也看得出来
    w.delete(11);
    w.delete(14);
    w.look().await;
    assert_eq!(w.tiers().await, "1=high 10=high 12=high 13=high 15=high 16=unknown");
    w.sync().await;
    assert_eq!(w.tiers().await, "1=high 10=high 12=high 13=high 15=high 16=unknown");
}

async fn photos_without_a_date_wait_for_the_full_scan() {
    let mut w = World::new(&[(1, "1:0.05"), (2, "1:0.06")]).await;
    w.nas.lock().unwrap().days.insert(1, "日期不详了");
    w.nas.lock().unwrap().listed.insert(1, "2026:01:01");
    w.sync().await;
    assert_eq!((w.tiers().await, w.look().await), ("1=high 2=high".into(), QUIET.map(String::from).to_vec()));
    w.delete(1);
    w.look().await;
    assert!(w.here(1).await, "说不准时先当作还在");
    w.sync().await;
    assert_eq!(w.tiers().await, "2=high");
}

async fn a_full_scan_that_skips_photos_is_completed_at_once() {
    let mut w = World::new(&[(1, "1:0.05"), (2, "2:0.05"), (3, "1:0.06")]).await;
    w.nas.lock().unwrap().days.extend([(2, "2026:02:02"), (3, "2026:02:02")]);
    w.sync().await;
    // 读整个图库时有照片进出，翻页会漏掉几张
    w.nas.lock().unwrap().skipped.extend([1, 2]);
    w.delete(3);
    w.nas.lock().unwrap().asked.clear();
    w.sync().await;
    assert_eq!(w.tiers().await, "1=high 2=high");
    assert_eq!(w.nas.lock().unwrap().asked[5..], ["每天的张数", "整个图库", "每天的张数", "2026:01:01", "2026:02:02"]);
}

async fn an_incomplete_day_is_read_again() {
    let mut w = World::new(&[(1, "1:0.05"), (2, "2:0.05"), (3, "1:0.06")]).await;
    w.nas.lock().unwrap().days.extend([(2, "2026:02:02"), (3, "2026:03:03")]);
    w.sync().await;
    // 飞牛说有两张，却只给一张。同时别的日子删了一张：没读全之前，先不当作删了
    w.nas.lock().unwrap().extra.insert("2026:02:02", 1);
    w.delete(3);
    assert!(w.look().await.contains(&"2026:02:02".into()));
    assert!(w.here(2).await && w.here(3).await);
    assert_eq!(w.look().await[2..], ["2026:02:02"], "两分钟后再读");
    // 给全了
    w.nas.lock().unwrap().extra.clear();
    w.upload(4, "2026:02:02", "1:0.07");
    w.look().await;
    assert_eq!((w.tiers().await, w.look().await), ("1=high 2=high 4=high".into(), QUIET.map(String::from).to_vec()));

    // 一直对不上：读一小时后以读到的为准，不再每次都读
    w.nas.lock().unwrap().extra.insert("2026:02:02", 2);
    w.delete(4);
    let settle = async |w: &mut World| {
        let mut looks = 0;
        while w.look().await != QUIET {
            looks += 1;
            assert!(looks < 40);
        }
        looks
    };
    assert_eq!((settle(&mut w).await, w.tiers().await), (31, "1=high 2=high".into()));
    // 本程序删掉那天的照片，也一样
    w.app.db.tx(|c| review::set_gone(c, 2, true)).await.unwrap();
    w.nas.lock().unwrap().extra.insert("2026:02:02", 5);
    w.delete(2);
    assert_eq!((settle(&mut w).await, w.tiers().await), (31, "1=high".into()));
}

async fn a_day_fnos_cannot_list_does_not_stop_the_rest() {
    let mut w = World::new(&[(1, "1:0.05"), (2, "2:0.05")]).await;
    w.nas.lock().unwrap().days.insert(2, "2026:02:02");
    w.sync().await;
    w.nas.lock().unwrap().broken = Some(("2026:02:02", false));
    w.upload(3, "2026:02:02", "1:0.06");
    w.upload(4, "2026:03:03", "1:0.07");
    w.look().await;
    assert_eq!(w.tiers().await, "1=high 2=high 4=high", "原有的还在，别的日子照常");
    w.sync().await; // 完整扫描也不受影响
    assert_eq!(w.tiers().await, "1=high 2=high 3=high 4=high");
    // 一直给不出：一小时后不再反复要，照片还在
    let mut looks = 0;
    while w.look().await != QUIET || looks < 5 {
        looks += 1;
        assert!(looks < 40);
    }
    assert_eq!(w.tiers().await, "1=high 2=high 3=high 4=high");
    w.nas.lock().unwrap().broken = None;
    w.upload(5, "2026:02:02", "1:0.08");
    w.look().await;
    assert_eq!((w.tiers().await, w.look().await), ("1=high 2=high 3=high 4=high 5=high".into(), QUIET.map(String::from).to_vec()));
}

async fn failed_requests_change_nothing_and_are_repeated() {
    let mut w = World::new(&[(1, "1:0.05"), (2, "1:0.06")]).await;
    w.sync().await;
    for (what, outage) in [("相册列表", true), ("相册 2", true), ("相册 2", false), ("每天的张数", true), ("每天的张数", false), ("2026:01:01", true)] {
        w.nas.lock().unwrap().broken = Some((what, outage));
        w.nas.lock().unwrap().albums.get_mut(&2).unwrap().insert(1);
        w.delete(2);
        let edits = w.edits().await;
        w.app.look_soon();
        // 连不上时整个后台都等着；只是飞牛答不上来时，照常做别的事
        assert_eq!(w.scanner.step().await.is_err(), outage, "{what}");
        assert_eq!((w.scanner.trouble.is_some(), w.edits().await), (!outage, edits), "{what}：不能只改一半");
        w.nas.lock().unwrap().broken = None;
        w.look().await;
        assert_eq!((w.tiers().await, w.scanner.trouble.is_some()), ("".into(), false), "{what}");
        // 恢复原样
        w.nas.lock().unwrap().albums.get_mut(&2).unwrap().remove(&1);
        w.upload(2, "2026:01:01", "1:0.06");
        w.look().await;
        assert_eq!(w.tiers().await, "1=high 2=high", "{what}");
    }
}

async fn trouble_is_shown_while_recognition_goes_on() {
    let mut w = World::new(&[(1, "1:0.05")]).await;
    w.scan().await;
    w.upload(2, "2026:02:02", "1:0.06");
    w.app.look_soon();
    assert_eq!(w.scanner.step().await.unwrap(), Next::Again); // 找到了，还没识别
    w.nas.lock().unwrap().broken = Some(("每天的张数", false));
    w.app.look_soon();
    let (app, nas) = (w.app.clone(), w.nas.clone());
    let task = tokio::spawn(std::mem::replace(&mut w.scanner, Scanner::new(app.clone(), Box::new(w.analyzed.clone()))).run());
    let until = async |done: &dyn Fn(Option<String>) -> bool| {
        for _ in 0..200 {
            if done(app.status.lock().unwrap().error.clone()) && app.status.lock().unwrap().phase == "idle" {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("等不到：{:?}", app.status.lock().unwrap().error);
    };
    until(&|e| e.is_some_and(|e| e.contains("没能查看飞牛有没有新照片") && e.contains("出错了"))).await;
    assert_eq!(w.tiers().await, "1=high 2=high");
    nas.lock().unwrap().broken = None;
    app.look_soon();
    until(&|e| e.is_none()).await;
    assert_eq!(w.text("SELECT count(*) AS x FROM events WHERE level='error'").await, "1", "同样的错误只记一次");
    task.abort();
}

async fn photos_wait_for_their_thumbnails() {
    let mut w = World::new(&[]).await;
    w.scan().await;
    let seen = w.analyzed.0.lock().unwrap().len();
    // 刚传上来，缩略图还在生成：先列出来，过两分钟再看
    w.upload(1, "2026:02:02", "1:0.05");
    w.upload(2, "2026:02:02", "1:0.06");
    w.nas.lock().unwrap().thumbs.extend([(1, 2), (2, -1)]);
    for _ in 0..3 {
        assert_eq!(w.look().await[2..], ["2026:02:02"]);
        assert_eq!((w.tiers().await, w.analyzed.0.lock().unwrap().len()), ("1=unknown 2=unknown".into(), seen));
    }
    w.nas.lock().unwrap().thumbs.remove(&1);
    w.look().await;
    assert_eq!(w.tiers().await, "1=high 2=unknown");
    // 完整扫描不会打断等待，也不用单独读那一天
    w.nas.lock().unwrap().asked.clear();
    w.sync().await;
    assert!(!w.nas.lock().unwrap().asked.contains(&"2026:02:02".into()));
    // 飞牛说生成失败：再等一小时，然后照样试着识别一次
    w.upload(3, "2026:02:03", "1:0.07");
    w.nas.lock().unwrap().thumbs.insert(3, 3);
    let mut looks = 0;
    while w.tiers().await != "1=high 2=unknown 3=high" {
        assert!(w.look().await.contains(&"2026:02:03".into()));
        looks += 1;
        assert!(looks <= 31);
    }
    assert_eq!((looks, w.look().await), (31, QUIET.map(String::from).to_vec()));
    // 一直在生成：不再每次都看，但完整扫描时会接着等
    w.nas.lock().unwrap().thumbs.clear();
    w.sync().await;
    assert_eq!(w.tiers().await, "1=high 2=high 3=high");
    // 飞牛不支持的格式不用等
    w.upload(4, "2026:02:04", "real");
    w.nas.lock().unwrap().thumbs.insert(4, 0);
    w.nas.lock().unwrap().no_thumb.insert(4);
    w.look().await;
    assert_eq!((w.tiers().await, w.look().await), ("1=high 2=high 3=high 4=unknown".into(), QUIET.map(String::from).to_vec()));
}

async fn a_new_photo_replacing_a_recycled_one_is_found() {
    let mut w = World::new(&[(1, "1:0.05"), (2, "1:0.06")]).await;
    w.sync().await;
    // 本程序把 2 移到了回收站，同一天又来了一张新的：数量没变
    w.app.db.tx(|c| review::set_gone(c, 2, true)).await.unwrap();
    let old = w.nas.lock().unwrap().photos.remove(&2).unwrap();
    w.upload(3, "2026:01:01", "2:0.05");
    assert_eq!(w.look().await[2..], ["2026:01:01"]);
    assert_eq!((w.tiers().await, w.look().await), ("1=high 3=high".into(), QUIET.map(String::from).to_vec()));
    // 从回收站还原
    w.nas.lock().unwrap().photos.insert(2, old);
    w.app.db.tx(|c| review::set_gone(c, 2, false)).await.unwrap();
    w.look().await;
    assert_eq!((w.tiers().await, w.look().await), ("1=high 2=high 3=high".into(), QUIET.map(String::from).to_vec()));
}

/// 唯一看不出来的情况：两分钟之内，用户在飞牛里删了一张，同一天又正好来了一张
async fn the_full_scan_catches_what_a_look_cannot_see() {
    let mut w = World::new(&[(1, "1:0.05"), (2, "1:0.06")]).await;
    w.sync().await;
    w.delete(2);
    w.upload(3, "2026:01:01", "2:0.05");
    assert_eq!(w.look().await, QUIET);
    w.sql("UPDATE meta SET value=value-6*3600 WHERE key='last_sync'").await; // 六小时到了
    w.scan().await;
    assert_eq!((w.tiers().await, w.last_event().await), ("1=high 3=high".into(), "完整扫描完成：新增 1 张，移除 1 张".into()));
}

/// 随机上传、删除、改日期、换相册，照片有五分之一在别的时区；中途断网、翻页漏读、扫描到一半又有变化。
/// 每次扫描后都要和飞牛完全一致。唯一避开的是看不出来的那种情况：两次扫描之间，同一天既有进又有出
async fn random_changes_are_all_found() {
    let seeds: Vec<u64> = std::env::var("SEEDS").map_or((0..12).collect(), |s| { let (a, b) = s.split_once('-').unwrap(); (a.parse().unwrap()..b.parse().unwrap()).collect() });
    for runs in seeds.chunks(4) {
        futures_util::future::join_all(runs.iter().map(|&seed| random_changes(seed))).await;
    }
}

async fn a_long_list_of_days_is_read_in_parts() {
    let mut w = World::new(&[(1, "1:0.05"), (2, "1:0.06"), (4, "1:0.07"), (5, "1:0.08")]).await;
    {
        let mut n = w.nas.lock().unwrap();
        n.days.extend([(1, "2024:12:31"), (4, "2026:05:05"), (5, "2026:05:04")]);
        n.listed.extend([(4, "2026:05:04"), (5, "2026:05:05")]); // 在别的时区拍的，正好对调，数量看不出来
    }
    w.sync().await;
    w.upload(3, "2026:01:01", "real");
    w.look().await;
    for i in 0..250 {
        w.upload(1000 + i, day(i), "real");
    }
    w.upload(6, "2026:05:05", "real");
    w.delete(2);
    let read = async |w: &mut World| (w.look().await.len() - 2, w.text("SELECT count(*) AS x FROM photos WHERE id>=1000").await, w.here(2).await);
    assert_eq!(read(&mut w).await, (100, "98".into(), true), "新的在前；没读完之前不判断哪些删了");
    assert_eq!(read(&mut w).await, (100, "198".into(), true));
    assert_eq!(read(&mut w).await, (52, "250".into(), false));
    assert_eq!(w.look().await, QUIET);
    assert!(w.here(1).await && w.here(4).await && w.here(5).await, "顾不上看前后两天时，不能当成删了");
}

/// 一次导入了很多旧照片，飞牛还在慢慢生成缩略图：这时来的新照片不能等
async fn waiting_for_thumbnails_does_not_hold_up_new_photos() {
    let mut w = World::new(&[(1, "1:0.05"), (2, "1:0.06")]).await;
    w.nas.lock().unwrap().days.insert(2, "2020:02:02");
    w.sync().await;
    for i in 0..150 {
        w.upload(1000 + i, day(i), "real");
        w.nas.lock().unwrap().thumbs.insert(1000 + i, -1);
    }
    for want in [100, 100, 100] {
        assert_eq!(w.look().await.len() - 2, want);
    }
    assert_eq!(w.text("SELECT count(*) AS x FROM photos WHERE id>=1000 AND tier='unknown'").await, "150");
    w.upload(3, "2019:09:09", "1:0.07");
    w.delete(2);
    let asked = w.look().await;
    assert!(asked.len() == 102 && asked.contains(&"2019:09:09".into()) && asked.contains(&"2020:02:02".into()));
    assert!(w.here(3).await && !w.here(2).await);
}

async fn scanning_goes_on_while_recognition_is_paused() {
    let mut w = World::new(&[(1, "1:0.05")]).await;
    w.scan().await;
    w.settings(|s| s.paused = true).await;
    w.upload(2, "2026:02:02", "1:0.06");
    w.look().await;
    assert_eq!(w.counts().await, "22 = 20 sorted + 1 review + 1 new; 识别 1/2");
    w.settings(|s| s.paused = false).await;
    w.scan().await;
    assert_eq!(w.tiers().await, "1=high 2=high");
}

async fn scan_now_shows_new_photos_first() {
    let mut w = World::new(&[(1, "1:0.05")]).await;
    w.scan().await;
    w.upload(2, "2026:02:02", "1:0.06");
    w.nas.lock().unwrap().asked.clear();
    let seen = w.analyzed.0.lock().unwrap().len();
    w.app.sync_soon();
    assert_eq!(w.scanner.step().await.unwrap(), Next::Again);
    assert_eq!(w.nas.lock().unwrap().asked, ["相册列表", "每天的张数", "2026:02:02"], "先看有没有新照片");
    assert_eq!(w.scanner.step().await.unwrap(), Next::Again);
    assert_eq!((w.tiers().await, w.analyzed.0.lock().unwrap().len()), ("1=high 2=high".into(), seen + 1), "马上识别");
    assert!(w.app.sync_now.load(Relaxed) && !w.nas.lock().unwrap().asked.contains(&"整个图库".into()));
    w.scan().await;
    assert!(!w.app.sync_now.load(Relaxed) && w.nas.lock().unwrap().asked.contains(&"整个图库".into()), "然后完整扫描");
    // 暂停时也能扫描
    w.settings(|s| s.paused = true).await;
    w.nas.lock().unwrap().reads = 0;
    w.app.sync_soon();
    w.scan().await;
    assert_eq!((w.nas.lock().unwrap().reads, w.app.sync_now.load(Relaxed)), (1, false));
}

async fn a_restart_or_new_login_begins_with_a_full_scan() {
    let mut w = World::new(&[(1, "1:0.05")]).await;
    w.scan().await;
    w.nas.lock().unwrap().reads = 0;
    w.restart().await;
    w.scan().await;
    assert_eq!(w.nas.lock().unwrap().reads, 1);
    let endpoint = Endpoint { url: w.app.nas.status().url.unwrap(), cert_sha256: None };
    w.app.nas.connect(session(endpoint, "T2")).unwrap();
    w.scan().await;
    assert_eq!((w.nas.lock().unwrap().reads, w.tiers().await), (2, "1=high".into()));
}

/// 飞牛刚开机、还没准备好时，不能把相册和照片都当成删了：确认过的会退回审核，待审核的会消失
async fn a_library_that_suddenly_looks_empty_is_not_believed_at_once() {
    let mut w = World::new(&[(1, "1:0.05"), (2, "1:0.06")]).await;
    w.scan().await;
    w.group(1, &[1], &[]).await;
    w.write_all().await;
    let state = async |w: &World| (w.tiers().await, w.counts().await, w.text("SELECT count(*) AS x FROM albums WHERE gone=0").await, w.text("SELECT count(*) AS x FROM decisions WHERE accepted=1").await);
    w.look().await;
    let before = state(&w).await;
    let (albums, photos) = { let n = w.nas.lock().unwrap(); (n.albums.clone(), n.photos.clone()) };

    w.nas.lock().unwrap().albums.clear();
    for restart in [false, true] {
        if restart {
            w.restart().await;
            assert!(w.scanner.step().await.unwrap_err().to_string().contains("相册数量突然从 4 变成 0"), "完整扫描也一样");
        } else {
            w.look().await;
            assert!(w.scanner.trouble.as_ref().unwrap().contains("相册数量突然从 4 变成 0"));
        }
        assert_eq!(state(&w).await, before);
    }
    w.nas.lock().unwrap().albums = albums;
    w.scan().await;
    assert_eq!((state(&w).await, w.scanner.trouble.clone()), (before.clone(), None));

    w.nas.lock().unwrap().photos.clear();
    w.look().await;
    assert!(w.scanner.trouble.as_ref().unwrap().contains("照片数量突然从 22 变成 0"));
    assert_eq!(state(&w).await, before);
    // 十分钟后还是这样，就是真的删了
    w.scanner.watcher.few_photos = Some(Instant::now() - sync::DOUBT);
    w.look().await;
    assert_eq!((w.tiers().await, w.scanner.trouble.clone()), (String::new(), None));
    // 又都回来了：用户的决定还在
    w.nas.lock().unwrap().photos = photos;
    w.look().await;
    assert_eq!(state(&w).await, before);
}

async fn deletion_waits_for_a_recent_scan() {
    let mut w = World::new(&[(1, "1:0.05"), (2, "1:0.05")]).await;
    w.scan().await;
    w.sql("INSERT INTO removals (photo_id, keep, inherit, batch, state, created_at, updated_at) VALUES (2, '[1]', 0, 1, 'queued', 0, 0)").await;
    w.app.status.lock().unwrap().looked_at -= 600;
    w.nas.lock().unwrap().asked.clear();
    assert_eq!(duplicates::remove_step(&w.app, 0).await.unwrap(), None);
    assert!(w.bin().is_empty());
    w.scan().await;
    assert_eq!(w.nas.lock().unwrap().asked, QUIET, "问一次就够，不用完整扫描");
    w.work().await;
    assert_eq!(w.bin(), [2]);
}

}
