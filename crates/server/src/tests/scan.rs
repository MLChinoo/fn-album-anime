//! 同步、识别、分档，以及扫描范围。

use super::*;
use crate::{db, review, suggest};

test! {

async fn scan_sorts_photos_into_tiers() {
    let mut w = World::new(&[
        (1, "1:0.05"), (2, "2:0.15"), (3, "1:0.4"), (4, "real"), (5, "3:0.02"),
        (6, "1:0.05 2:0.06"), (7, "1:0.05 2:0.06:0.01"), (8, "9:0"), (9, "1:0.01"),
    ]).await;
    w.nas.lock().unwrap().kinds.insert(9, "HEIC");
    w.sync().await;
    // 5：小相册不进整组确认；7：太小的人物不参与；8：相册没启用；9：相机格式跳过
    assert_eq!(w.tiers().await, "1=high 2=maybe 3=unknown 4=unknown 5=maybe 6=high 7=high 8=unknown");
    assert_eq!(w.proposals().await, "1>1 2>2 5>3 6>1 6>2 7>1");
    assert_eq!(w.analyzed.0.lock().unwrap().iter().filter(|t| *t == "9:0").count(), 1, "不启用的相册不应识别");
    assert!(w.written().is_empty(), "未经确认不能写入");
    w.write_all().await;
    assert!(w.written().is_empty(), "未经确认不能写入");
}

async fn every_photo_in_range_is_listed() {
    // 1、2 像实拍；3 人物太小；4 坏图；6 都不像；7 是 HEIC；8 不在日期范围内
    let mut w = World::new(&[
        (1, "real"), (2, "real 1:0.05"), (3, "1:0.05:0.01"), (4, "bad"), (6, "1:0.4"), (7, "real"), (8, "real"),
    ]).await;
    {
        let mut n = w.nas.lock().unwrap();
        n.kinds.insert(7, "HEIC");
        n.days.insert(8, "2020:01:01");
        n.photos.insert(5, "1:0.05".into()); // 刚上传，还没有缩略图
        n.no_thumb.insert(5);
    }
    let set = async |w: &World, skip_camera: bool| {
        let s = Settings { skip_camera, since: Some("2025-01-01".into()), ..Default::default() };
        w.app.db.tx(move |c| { s.save(c)?; suggest::derive_all(c, &s) }).await.unwrap();
    };
    let list = async |w: &World, why: &'static str| {
        let (l, n) = w.app.db.call(move |c| Ok((review::list(c, "unknown", why, &[], 60)?, review::summary(c)?))).await.unwrap();
        let l = l["photos"].as_array().unwrap();
        assert_eq!(*if why.is_empty() { &n["unknown"] } else { &n["why"][why] }, l.len());
        l.iter().map(|p| p["id"].to_string()).collect::<Vec<_>>().join(" ")
    };
    set(&w, true).await;
    w.sync().await;
    // 2 足够像，进待确认，但不进高把握
    assert_eq!(w.tiers().await, "1=unknown 2=maybe 3=unknown 4=unknown 5=unknown 6=unknown");
    assert_eq!(list(&w, "").await, "6 5 4 3 1");
    assert_eq!(list(&w, "failed").await, "5 4");
    assert_eq!((list(&w, "real").await, list(&w, "small").await, list(&w, "other").await), ("1".into(), "3".into(), "6".into()));
    let small = w.app.db.call(|c| review::list(c, "unknown", "small", &[], 60)).await.unwrap();
    assert_eq!(small["photos"][0]["people"][0]["candidates"][0]["album_id"], 1, "太小的人物也给出候选");
    assert_eq!(w.counts().await, "26 = 20 sorted + 6 review; 识别 6/6; 跳过 1", "没有缩略图的不算待识别");
    assert!(w.photo(4, &[2]).await.is_some(), "读不出来的也能手动处理");

    // 缩略图生成后自动识别
    w.nas.lock().unwrap().no_thumb.clear();
    w.sync().await;
    assert_eq!(w.tiers().await, "1=unknown 2=maybe 3=unknown 5=high 6=unknown");
    // 相机格式跟随设置，关掉、再打开都立即生效
    set(&w, false).await;
    assert_eq!(w.counts().await, "27 = 20 sorted + 1 writing + 5 review + 1 new; 识别 6/7");
    w.scan().await;
    assert_eq!(w.tiers().await, "1=unknown 2=maybe 3=unknown 5=high 6=unknown 7=unknown");
    set(&w, true).await;
    assert_eq!(w.tiers().await, "1=unknown 2=maybe 3=unknown 5=high 6=unknown");
}

async fn photos_removed_from_albums_come_back() {
    let mut w = World::new(&[(1, "1:0.05"), (2, "1:0.05 2:0.06"), (3, "2:0.05"), (4, "1:0.05")]).await;
    w.scan().await;
    w.group(1, &[1, 2, 4], &[]).await;
    w.photo(3, &[9]).await.unwrap();
    w.write_all().await;
    w.sync().await;
    assert_eq!(w.tiers().await, "2=high");
    {
        let mut n = w.nas.lock().unwrap();
        n.albums.get_mut(&1).unwrap().retain(|p| ![1, 2].contains(p)); // 移出相册
        n.albums.remove(&9);                                         // 相册被删
    }
    w.sync().await;
    // 不再建议刚被移出的角色，也不建议用户否定过的（3 当初没选角色 2）；900 原本就在被删的相册里
    assert_eq!((w.tiers().await, w.proposals().await), ("1=unknown 2=high 3=unknown 900=unknown".into(), "2>2".into()));
    // 可以再次加入；还没写入时同步，不能当成被移出
    w.photo(1, &[1]).await.unwrap();
    w.sync().await;
    assert_eq!(w.tiers().await, "2=high 3=unknown 900=unknown");
    w.write_all().await;
    w.sync().await;
    assert!(w.nas.lock().unwrap().albums[&1].contains(&1));
    assert_eq!(w.tiers().await, "2=high 3=unknown 900=unknown");
}

async fn rescan_only_handles_new_and_moved_photos() {
    let mut w = World::new(&[(1, "1:0.05"), (2, "1:0.06"), (3, "1:0.07")]).await;
    w.scan().await;
    let before = w.analyzed.0.lock().unwrap().len();
    {
        let mut n = w.nas.lock().unwrap();
        n.albums.get_mut(&9).unwrap().insert(1); // 用户自己归类了
        n.photos.remove(&2);                     // 用户删除了
        n.photos.insert(4, "2:0.05".into());
    }
    w.sync().await;
    assert_eq!(w.tiers().await, "3=high 4=high");
    assert_eq!(w.analyzed.0.lock().unwrap().len(), before + 1, "已识别过的不应重复识别");
}

async fn bad_images_are_skipped_but_outages_are_not_blamed() {
    let mut w = World::new(&[(1, "bad"), (2, "crash"), (3, "1:0.05")]).await;
    w.nas.lock().unwrap().image_down = true;
    for _ in 0..5 {
        assert!(w.scanner.step().await.is_err());
    }
    assert_eq!(w.text("SELECT id AS x FROM photos WHERE attempts>0 OR scan<>'pending'").await, "");
    w.nas.lock().unwrap().image_down = false;
    w.scan().await;
    assert_eq!(w.text("SELECT id||':'||attempts AS x FROM photos WHERE scan='failed' ORDER BY id").await, "1:3 2:3");
    assert_eq!(w.tiers().await, "1=unknown 2=unknown 3=high", "认不了的也要列出来");
}

async fn resumes_after_restart_without_repeating() {
    let mut w = World::new(&[(1, "1:0.05"), (2, "2:0.05"), (3, "1:0.06"), (4, "2:0.06")]).await;
    for _ in 0..21 { // 19 张参考图 + 2 张待识别
        w.scanner.step().await.unwrap();
    }
    w.app = World::open(w.dir.path(), None).await;
    w.scanner = Scanner::new(w.app.clone(), Box::new(w.analyzed.clone()));
    w.scan().await;
    assert_eq!(w.tiers().await, "1=high 2=high 3=high 4=high");
    assert_eq!(w.analyzed.0.lock().unwrap().len(), 23);
}

async fn pause_window_and_settings() {
    let mut w = World::new(&[(1, "1:0.05"), (2, "1:0.15")]).await;
    let set = async |app: &App, s: Settings| app.db.tx(move |c| s.save(c)).await.unwrap();
    set(&w.app, Settings { paused: true, ..Default::default() }).await;
    assert_eq!(w.scanner.step().await.unwrap(), Next::Idle);
    // 暂停识别时照样扫描：能看到新照片，但不识别
    w.nas.lock().unwrap().photos.insert(3, "1:0.05".into());
    w.sync().await;
    assert_eq!(w.counts().await, "23 = 20 sorted + 3 new; 识别 0/3");
    assert!(w.analyzed.0.lock().unwrap().is_empty());
    assert_eq!(w.app.status.lock().unwrap().phase, "paused");
    let clock = w.text("SELECT strftime('%H','now','localtime') AS x").await.parse::<u32>().unwrap();
    let window = Some((format!("{:02}:00", (clock + 2) % 24), format!("{:02}:00", (clock + 3) % 24)));
    set(&w.app, Settings { window, ..Default::default() }).await;
    assert_eq!(w.scanner.step().await.unwrap(), Next::Idle);
    assert_eq!(w.app.status.lock().unwrap().phase, "waiting");
    w.app.force.store(true, Relaxed); // 手动开始时不受时段限制
    w.scan().await;
    assert_eq!(w.tiers().await, "1=high 2=maybe 3=high");
    assert!(!w.app.force.load(Relaxed));
}

async fn date_range_limits_unsorted_photos_only() {
    let mut w = World::new(&[(1, "1:0.05"), (2, "1:0.05"), (3, "1:0.05"), (4, "1:0.05 2:0.06"), (5, "2:0.05")]).await;
    {
        let mut n = w.nas.lock().unwrap();
        n.days.extend([(1, "2024:12:31"), (2, "2025:01:01"), (3, "2025:12:31"), (4, "2024:06:01"), (5, "2026:01:01")]);
        n.days.extend((100..108).map(|i| (i, "2019:01:01"))); // 角色 1 的参考图都很旧
    }
    let set = async |w: &World, since: Option<&str>, until: Option<&str>| {
        let s = Settings { since: since.map(Into::into), until: until.map(Into::into), ..Default::default() };
        w.app.db.tx(move |c| { s.save(c)?; suggest::derive_all(c, &s) }).await.unwrap();
    };
    set(&w, Some("2025-01-01"), Some("2025-12-31")).await;
    w.sync().await;
    assert_eq!(w.tiers().await, "2=high 3=high", "含首尾两天，参考图不受限制");
    assert_eq!(w.counts().await, "2 = 2 review; 识别 2/2");

    // 放宽后只识别新增的部分
    let before = w.analyzed.0.lock().unwrap().len();
    set(&w, None, Some("2025-12-31")).await;
    assert_eq!(w.counts().await, "12 = 8 sorted + 2 review + 2 new; 识别 2/4", "范围内的参考图是用户自己归类的，也算在内");
    w.scan().await;
    assert_eq!(w.tiers().await, "1=high 2=high 3=high 4=high");
    assert_eq!(w.analyzed.0.lock().unwrap().len(), before + 2);

    // 收窄后隐藏未审核的，已确认的照常写入；隐藏的照片不能被旧页面确认
    w.group(1, &[1, 4], &[]).await;
    set(&w, Some("2025-06-01"), None).await;
    assert_eq!(w.tiers().await, "3=high");
    w.group(1, &[2], &[]).await;
    assert_eq!(w.photo(2, &[1]).await, None);
    w.write_all().await;
    assert_eq!(w.written(), [(1, vec![1, 4])]);
    w.sync().await;
    assert_eq!(w.tiers().await, "3=high 5=high");

    // 再放宽，之前的结果直接恢复，不重新识别
    let before = w.analyzed.0.lock().unwrap().len();
    set(&w, None, None).await;
    w.scan().await;
    assert_eq!((w.tiers().await, w.proposals().await), ("2=high 3=high 4=high 5=high".into(), "2>1 3>1 4>2 5>2".into()));
    assert_eq!(w.analyzed.0.lock().unwrap().len(), before);
}

async fn settings_changed_while_analyzing_take_effect() {
    let mut w = World::new(&[(1, "1:0.05")]).await;
    w.scan().await;
    assert_eq!(w.tiers().await, "1=high");
    w.sql("UPDATE photos SET scan='pending', tier=NULL WHERE id=1").await;
    // 识别开始之后、归档之前，用户把这张排除在范围外
    *w.analyzed.1.lock().unwrap() = Some((w.app.clone(), Settings { since: Some("2027-01-01".into()), ..Default::default() }));
    w.scan().await;
    assert_eq!(w.tiers().await, "");
}

async fn confirmed_photos_become_references() {
    let mut w = World::new(&[(1, "3:0.05"), (2, "3:0.17")]).await;
    w.scan().await;
    let key = w.text("SELECT value AS x FROM meta WHERE key='refs_key'").await;
    w.photo(1, &[3]).await.unwrap();
    w.write_all().await;
    w.app.learned_at.store(db::now() - 601, Relaxed);
    w.scan().await;
    assert_ne!(w.text("SELECT value AS x FROM meta WHERE key='refs_key'").await, key);
}

}
