//! 查重：查找、分组、选择、删除。

use std::fs;

use image::{Rgb, RgbImage, imageops};
use serde_json::{Value, json};

use super::*;
use crate::{duplicates, review, writer};

/// 随机色块放大成的图，编号不同画面就不同
pub fn picture(seed: u64) -> RgbImage {
    let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    let mut next = || { x ^= x << 13; x ^= x >> 7; x ^= x << 17; (x >> 32) as u8 };
    imageops::resize(&RgbImage::from_fn(9, 12, |_, _| Rgb([next(), next(), next()])), 360, 480, imageops::FilterType::CatmullRom)
}

fn png(i: &RgbImage) -> Vec<u8> {
    let mut out = std::io::Cursor::new(vec![]);
    i.write_to(&mut out, image::ImageFormat::Png).unwrap();
    out.into_inner()
}

fn smaller(i: &RgbImage) -> RgbImage {
    imageops::resize(i, 180, 240, imageops::FilterType::Triangle)
}

fn edited(i: &RgbImage) -> RgbImage {
    let mut i = i.clone();
    imageops::replace(&mut i, &RgbImage::from_pixel(50, 50, Rgb([255, 0, 255])), 200, 300);
    i
}

/// 整体调亮：还是同一张图，但相似度在 60–80% 之间
pub fn toned(i: &RgbImage) -> RgbImage {
    let mut i = i.clone();
    i.pixels_mut().for_each(|p| p.0 = p.0.map(|v| (v as f32 * 0.91 + 255.0 * 0.09) as u8));
    i
}

fn cropped(i: &RgbImage) -> RgbImage {
    imageops::crop_imm(i, 20, 20, 320, 430).to_image()
}

impl World {
    /// 1–4 未归类，100 等在相册里；每张图都不同，除了 `same` 指定的
    pub async fn with_pictures(same: &[(i64, RgbImage)]) -> Self {
        let w = Self::new(&[(1, "1:0.4"), (2, "1:0.4"), (3, "1:0.4"), (4, "1:0.4")]).await;
        {
            let mut n = w.nas.lock().unwrap();
            let ids: Vec<i64> = n.photos.keys().copied().collect();
            n.pictures = ids.iter().map(|&id| (id, png(&picture(id as u64)))).collect();
            n.pictures.extend(same.iter().map(|(id, i)| (*id, png(i))));
            // 编号越大分辨率越高，质量排序就是编号从大到小
            n.sizes = ids.iter().map(|&id| (id, (1000 + id, 1000, 5000))).collect();
        }
        w.app.sync_now.store(true, Relaxed);
        w.sql("UPDATE photos SET scan='done', anime=0.1; UPDATE albums SET enabled=0 WHERE id<>1").await; // 不测识别
        w.settings(|s| s.find_duplicates = true).await;
        w
    }

    /// 形如 `same:101,2 different:101,3`，每组第一张是建议保留的
    pub async fn duplicates(&self) -> String {
        let all = self.app.db.call(|c| duplicates::groups(c, &Settings::load(c)?)).await.unwrap();
        let mut out: Vec<String> = all.iter().map(|g| format!("{}:{}", g.tier, g.photos.iter().map(|p| p.id.to_string()).collect::<Vec<_>>().join(","))).collect();
        out.sort();
        out.join(" ")
    }

    async fn resolve(&self, choices: &[(&[i64], &[i64])]) -> Result<(i64, usize), &'static str> {
        let choices: Vec<_> = choices.iter().map(|(p, r)| duplicates::Choice { photos: p.to_vec(), remove: r.to_vec() }).collect();
        self.app.db.tx(move |c| duplicates::resolve(c, &choices)).await.unwrap()
    }
}

test! {

async fn duplicates_are_found_and_sorted_by_kind() {
    let a = picture(7777);
    let mut w = World::with_pictures(&[(1, smaller(&a)), (2, a.clone()), (3, edited(&a)), (102, a.clone()), (201, cropped(&picture(202)))]).await;
    assert_eq!(w.duplicates().await, "");
    w.scan().await;
    // 几乎相同的先单独成组；与改动过的那张只由建议保留的代表。已归类的也参与
    assert_eq!(w.duplicates().await, "cropped:202,201 different:102,3 same:102,2,1");
    let v = &w.app.db.call(|c| duplicates::list(c, "same", &[], 10)).await.unwrap()["groups"][0];
    assert_eq!((&v["photos"][0]["albums"], &v["photos"][0]["match"], &v["photos"][0]["width"]), (&json!(["角色1"]), &Value::Null, &json!(1102)));
    assert!(v["photos"][1]["match"]["score"].as_f64().unwrap() > 0.99);

    // 全部比较过后不再重复工作；新照片只和已有的比较
    let count = || w.text("SELECT count(*) AS x FROM dup_compared");
    let before: i64 = count().await.parse().unwrap();
    {
        let mut n = w.nas.lock().unwrap();
        n.photos.insert(5, "1:0.4".into());
        n.pictures.insert(5, png(&smaller(&picture(3000))));
        n.photos.insert(6, "1:0.4".into());
        n.pictures.insert(6, png(&picture(103)));
        n.sizes.insert(6, (10, 10, 1));
    }
    w.sync().await;
    assert_eq!(w.text("SELECT count(*) AS x FROM dup_compared").await, (before + 2).to_string());
    assert_eq!(w.duplicates().await, "cropped:202,201 different:102,3 same:102,2,1 same:103,6");
}

async fn an_open_page_catches_up_with_new_groups() {
    let (a, b, d) = (picture(7777), picture(8888), picture(9999));
    let mut w = World::with_pictures(&[(1, a.clone()), (2, a.clone()), (3, b.clone()), (4, b.clone())]).await;
    w.sync().await;
    // 网页上显示着 have，后端回答：不需要处理了的、接着给出的、还剩几组
    let ask = async |w: &World, have: &[&[i64]], limit: usize| {
        let have: Vec<Vec<i64>> = have.iter().map(|g| g.to_vec()).collect();
        let r = w.app.db.call(move |c| duplicates::list(c, "same", &have, limit)).await.unwrap();
        let groups: Vec<String> = r["groups"].as_array().unwrap().iter().map(|g| g["photos"].as_array().unwrap().iter().map(|p| p["id"].to_string()).collect::<Vec<_>>().join(",")).collect();
        format!("去掉 {}；加上 {}；还有 {}", r["gone"], groups.join(" "), r["left"])
    };
    assert_eq!(ask(&w, &[], 1).await, "去掉 []；加上 4,3；还有 1", "新照片在前");
    assert_eq!(ask(&w, &[&[4, 3]], 0).await, "去掉 []；加上 ；还有 1");
    // 新找到一组；另外 7 和 3、4 一样，而且更清晰
    {
        let mut n = w.nas.lock().unwrap();
        for (id, picture) in [(5, &d), (6, &d), (7, &b)] {
            n.photos.insert(id, "1:0.4".into());
            n.pictures.insert(id, png(picture));
            n.sizes.insert(id, (1000 + id, 1000, 5000));
        }
    }
    w.sync().await;
    assert_eq!(w.duplicates().await, "same:2,1 same:6,5 same:7,4,3");
    assert_eq!(ask(&w, &[&[2, 1], &[4, 3]], 20).await, "去掉 []；加上 6,5；还有 0", "正在看的组不会突然变样");
    // 在别处处理完一组
    w.resolve(&[(&[2, 1], &[1])]).await.unwrap();
    assert_eq!(ask(&w, &[&[2, 1], &[4, 3], &[6, 5]], 20).await, "去掉 [2]；加上 ；还有 0");
    // 组里少了一张：旧的去掉，换成现在的样子
    w.resolve(&[(&[7, 4, 3], &[3])]).await.unwrap();
    w.sql("DELETE FROM dup_dismissed").await;
    assert_eq!(ask(&w, &[&[7, 4, 3], &[6, 5]], 20).await, "去掉 [7]；加上 7,4；还有 0");
}

async fn duplicates_follow_the_scan_range() {
    let a = picture(7777);
    let mut w = World::with_pictures(&[(1, a.clone()), (2, a.clone()), (101, a.clone())]).await;
    {
        let mut n = w.nas.lock().unwrap();
        n.kinds.insert(2, "heic");
        n.days.insert(1, "2024:12:31");
    }
    w.settings(|s| s.since = Some("2025-01-01".into())).await;
    w.sync().await;
    assert_eq!(w.duplicates().await, "", "范围外和相机照片都不参与");
    assert_eq!(w.text("SELECT count(*) AS x FROM cache.prints WHERE photo_id IN (1,2)").await, "0");
    w.settings(|s| s.since = None).await;
    w.scan().await;
    assert_eq!(w.duplicates().await, "same:101,1");
    w.settings(|s| s.skip_camera = false).await;
    w.scan().await;
    assert_eq!(w.duplicates().await, "same:101,2,1");
    // 收窄后隐藏，已有结果保留
    w.settings(|s| s.since = Some("2025-01-01".into())).await;
    assert_eq!(w.duplicates().await, "same:101,2");
    // 含相机原片的不能批量处理，单独处理可以
    assert!(w.resolve(&[(&[101, 2], &[2]), (&[101, 2], &[2])]).await.is_err());
    assert!(w.resolve(&[(&[101, 2], &[2])]).await.is_ok());
}

async fn only_similar_enough_photos_are_shown() {
    let (a, b) = (picture(7777), picture(8888));
    let mut w = World::with_pictures(&[(1, a.clone()), (2, toned(&a)), (3, b.clone()), (4, edited(&b))]).await;
    w.sync().await;
    let scores = w.text("SELECT score AS x FROM dup_pairs ORDER BY a").await;
    let [tone, edit] = scores.split(' ').map(|v| v.parse::<f64>().unwrap()).collect::<Vec<_>>()[..] else { panic!("{scores}") };
    assert!((0.6..0.8).contains(&tone) && (0.9..0.99).contains(&edit), "{scores}");
    assert_eq!(w.duplicates().await, "different:4,3");
    let counted = |least: f32| w.app.db.call(move |c| duplicates::overview(c, &Settings { min_similarity: least, ..Settings::load(c)? }));
    for (least, groups) in [(0.6, 2), (0.8, 1), (0.99, 0)] {
        assert_eq!(counted(least).await.unwrap()["groups"], json!({"same": 0, "cropped": 0, "different": groups}), "{least}");
    }
    // 改设置后马上生效，不用重新比对
    w.settings(|s| s.min_similarity = 0.6).await;
    assert_eq!(w.duplicates().await, "different:2,1 different:4,3");
    // 调高后隐藏的不能删除，但不会当成已经看过
    w.settings(|s| s.min_similarity = 0.99).await;
    assert_eq!(w.duplicates().await, "");
    assert!(w.resolve(&[(&[4, 3], &[3])]).await.is_err());
    w.settings(|s| s.min_similarity = 0.8).await;
    assert_eq!(w.resolve(&[(&[4, 3], &[3])]).await.unwrap().1, 1);
}

async fn live_photos_are_not_deleted_in_bulk() {
    let a = picture(7777);
    let mut w = World::with_pictures(&[(1, a.clone()), (2, a.clone()), (3, picture(8888)), (4, picture(8888))]).await;
    w.nas.lock().unwrap().live.insert(1);
    w.sync().await;
    assert_eq!(w.duplicates().await, "same:2,1 same:4,3");
    assert!(w.resolve(&[(&[4, 3], &[3]), (&[2, 1], &[1])]).await.is_err());
    assert!(w.resolve(&[(&[2, 1], &[1])]).await.is_ok());
}

async fn photos_of_unknown_size_are_not_deleted_in_bulk() {
    let mut w = World::with_pictures(&[(1, picture(7777)), (2, picture(7777)), (3, picture(8888)), (4, picture(8888))]).await;
    w.nas.lock().unwrap().sizes.insert(1, (0, 0, 0));
    w.sync().await;
    assert!(w.resolve(&[(&[4, 3], &[3]), (&[2, 1], &[1])]).await.is_err());
    assert!(w.resolve(&[(&[4, 3], &[3])]).await.is_ok());
}

async fn albums_are_inherited_before_deleting() {
    let a = picture(7777);
    let mut w = World::with_pictures(&[(3, a.clone()), (4, a.clone()), (102, a.clone())]).await;
    // 未归类的 4 分辨率最高，相册里的 102 是要删的
    w.nas.lock().unwrap().sizes.insert(4, (9000, 9000, 1));
    w.sync().await;
    assert_eq!(w.duplicates().await, "same:4,102,3");
    let (_, count) = w.resolve(&[(&[4, 102, 3], &[102, 3])]).await.unwrap();
    assert_eq!((count, w.duplicates().await), (2, String::new()));
    assert!(w.log().is_empty());

    // 加入相册失败时，绝不删除
    w.nas.lock().unwrap().reject_writes = true;
    for _ in 0..6 { engine::write_or_remove(&w.app).await.unwrap(); }
    assert!(w.nas.lock().unwrap().albums[&1].contains(&102) && !w.bin().contains(&102));
    w.nas.lock().unwrap().reject_writes = false;
    w.nas.lock().unwrap().log.clear();
    w.app.db.tx(|c| writer::resume(c)).await.unwrap();
    w.sql("UPDATE removals SET state='queued', attempts=0").await;
    w.work().await;
    let log = w.log();
    assert_eq!(log[0], "加入1:[4]", "先加入相册：{log:?}");
    assert_eq!(w.bin(), [3, 102]);
    assert!(w.nas.lock().unwrap().albums[&1].contains(&4));
    // 不会重复执行；同步后也不再出现
    w.nas.lock().unwrap().albums.get_mut(&1).unwrap().remove(&102);
    w.sync().await;
    w.work().await;
    assert_eq!((w.log().len(), w.duplicates().await), (log.len(), String::new()));
}

async fn duplicate_options_can_be_turned_off() {
    let a = picture(7777);
    let mut w = World::with_pictures(&[(4, a.clone()), (102, a.clone())]).await;
    w.nas.lock().unwrap().sizes.insert(4, (9000, 9000, 1));
    w.sync().await;
    assert!(w.resolve(&[(&[4, 102], &[4, 102])]).await.unwrap_err().contains("至少要保留一张"));
    w.settings(|s| (s.keep_one, s.inherit_albums) = (false, false)).await;
    let (batch, _) = w.resolve(&[(&[4, 102], &[102])]).await.unwrap();
    assert_eq!(w.text("SELECT count(*) AS x FROM writes").await, "0", "不继承相册");
    w.app.db.tx(move |c| review::undo(c, batch)).await.unwrap();
    assert_eq!(w.resolve(&[(&[4, 102], &[4, 102])]).await.unwrap().1, 2);
    w.work().await;
    assert_eq!((w.bin(), w.written()), (vec![4, 102], vec![]));
}

async fn undoing_a_deletion_never_touches_the_nas() {
    let a = picture(7777);
    let mut w = World::with_pictures(&[(4, a.clone()), (3, edited(&a)), (102, a.clone())]).await;
    w.nas.lock().unwrap().sizes.insert(4, (9000, 9000, 1));
    w.sync().await;
    let before = w.duplicates().await;
    assert_eq!(before, "different:4,3 same:4,102");
    let (batch, _) = w.resolve(&[(&[4, 102], &[102])]).await.unwrap();
    assert_eq!(duplicates::remove_step(&w.app, 30).await.unwrap(), None, "撤销时间内不执行");
    assert_eq!(w.app.db.tx(move |c| review::undo(c, batch)).await.unwrap().1, 0);
    w.work().await;
    assert_eq!((w.duplicates().await, w.log().len()), (before.clone(), 0));

    // 不是重复：不再提示，也可以撤销
    let batch = w.app.db.tx(|c| duplicates::dismiss(c, &[4, 3])).await.unwrap();
    assert_eq!(w.duplicates().await, "same:4,102");
    assert_eq!(w.app.db.tx(move |c| review::undo(c, batch)).await.unwrap(), (1, 0));
    assert_eq!(w.duplicates().await, before);

    // 已经删除的不能撤销
    let (batch, _) = w.resolve(&[(&[4, 102], &[102])]).await.unwrap();
    w.work().await;
    let (_, late) = w.app.db.tx(move |c| review::undo(c, batch)).await.unwrap();
    assert!(late > 0 && w.bin() == [102]);
}

async fn kept_photos_are_not_asked_about_again() {
    let a = picture(7777);
    let mut w = World::with_pictures(&[(1, a.clone()), (2, a.clone()), (3, a.clone())]).await;
    w.sync().await;
    assert_eq!(w.duplicates().await, "same:3,2,1");
    w.resolve(&[(&[3, 2, 1], &[1])]).await.unwrap();
    w.work().await;
    assert_eq!((w.duplicates().await, w.bin()), (String::new(), vec![1]));
}

async fn deletion_survives_restart_and_lost_replies() {
    let a = picture(7777);
    let mut w = World::with_pictures(&[(1, a.clone()), (2, a.clone())]).await;
    w.sync().await;
    w.resolve(&[(&[2, 1], &[1])]).await.unwrap();
    // 已经删除成功，但程序在记录前退出
    w.sql("UPDATE removals SET state='working'").await;
    { let mut n = w.nas.lock().unwrap(); let x = n.photos.remove(&1).unwrap(); n.bin.insert(1, x); }
    w.restart().await;
    w.work().await;
    assert_eq!(w.text("SELECT state AS x FROM removals").await, "working", "等启动后的扫描");
    w.scan().await;
    w.work().await;
    assert!(w.log().is_empty(), "不重复删除");
    assert_eq!(w.text("SELECT state||p.gone AS x FROM removals JOIN photos p ON p.id=photo_id").await, "done1");
}

async fn deletion_rereads_the_gallery_only_when_unsure() {
    let (a, b) = (picture(7777), picture(8888));
    let mut w = World::with_pictures(&[(1, a.clone()), (2, a.clone()), (3, b.clone()), (4, b.clone())]).await;
    w.sync().await;
    let reads = |w: &World| std::mem::take(&mut w.nas.lock().unwrap().reads);
    reads(&w);
    w.resolve(&[(&[2, 1], &[1])]).await.unwrap();
    w.work().await;
    assert_eq!((w.bin(), reads(&w)), (vec![1], 1), "删除后核对一遍即可");

    // 飞牛已经照做，但回应丢了：先核对，不重复提交
    w.nas.lock().unwrap().lose_reply = true;
    w.resolve(&[(&[4, 3], &[3])]).await.unwrap();
    w.work().await;
    assert_eq!(w.text("SELECT state||attempts AS x FROM removals WHERE photo_id=3").await, "queued0");
    w.work().await;
    assert_eq!((w.log().len(), w.bin(), reads(&w)), (2, vec![1, 3], 1));
    assert_eq!(w.text("SELECT state AS x FROM removals WHERE photo_id=3").await, "done");
}

async fn deletion_stops_when_it_cannot_be_right() {
    let (a, b) = (picture(7777), picture(8888));
    let mut w = World::with_pictures(&[(1, a.clone()), (2, a.clone()), (3, b.clone()), (4, b.clone())]).await;
    w.sync().await;
    // 要保留的照片消失了
    w.resolve(&[(&[2, 1], &[1])]).await.unwrap();
    w.nas.lock().unwrap().photos.remove(&2);
    w.sync().await;
    w.work().await;
    assert_eq!((w.log().len(), w.text("SELECT state AS x FROM removals").await), (0, "canceled".into()));

    // 飞牛说成功了，其实照片还在：三次后放弃，照片重新出现在查重页
    w.nas.lock().unwrap().lie = true;
    w.resolve(&[(&[4, 3], &[3])]).await.unwrap();
    for _ in 0..5 { engine::write_or_remove(&w.app).await.unwrap(); }
    assert_eq!((w.log().len(), w.duplicates().await), (3, "same:4,3".into()));
    let v = w.app.db.call(|c| duplicates::summary(c)).await.unwrap();
    assert!(v["remove_error"].as_str().unwrap().contains("仍在图库里") && v["groups"]["same"] == 1);

    // 会话失效不算照片的错，重新登录后继续
    w.nas.lock().unwrap().lie = false;
    w.nas.lock().unwrap().unauthorized = true;
    w.resolve(&[(&[4, 3], &[3])]).await.unwrap();
    engine::write_or_remove(&w.app).await.unwrap();
    assert_eq!(w.text("SELECT state||attempts AS x FROM removals WHERE photo_id=3").await, "queued0");
    w.nas.lock().unwrap().unauthorized = false;
    let url = w.nas.lock().unwrap().log.len();
    assert_eq!(url, 3);
}

async fn invalid_deletions_are_refused() {
    let (a, b, d) = (picture(7777), picture(8888), picture(9999));
    let mut w = World::with_pictures(&[(1, a.clone()), (2, a.clone()), (3, b.clone()), (4, b.clone()), (201, d.clone()), (202, edited(&d))]).await;
    w.sync().await;
    assert_eq!(w.duplicates().await, "different:202,201 same:2,1 same:4,3");
    for (why, choices) in [
        ("不同组", &[(&[2, 1, 3][..], &[3][..])][..]),
        ("没有相似照片", &[(&[203, 204], &[204])]),
        ("名单外的照片", &[(&[2, 1], &[100])]),
        ("批量里有局部不同的", &[(&[2, 1], &[1]), (&[202, 201], &[201])]),
    ] {
        assert!(w.resolve(choices).await.is_err(), "{why}");
    }
    assert_eq!(w.text("SELECT count(*) AS x FROM removals").await, "0", "一组无效则全部不生效");
    // 等待加入相册的不能删
    w.sql("INSERT INTO writes (photo_id, album_id, batch, created_at, updated_at) VALUES (1,1,9,0,0)").await;
    assert!(w.resolve(&[(&[2, 1], &[1])]).await.is_err());
    w.sql("DELETE FROM writes").await;
    assert_eq!(w.resolve(&[(&[2, 1], &[1]), (&[4, 3], &[3])]).await.unwrap().1, 2);
    assert!(w.resolve(&[(&[2, 1], &[1])]).await.is_err(), "重复提交");
}

async fn unreadable_pictures_do_not_block_the_rest() {
    let a = picture(7777);
    let mut w = World::with_pictures(&[(1, a.clone()), (2, a.clone())]).await;
    w.nas.lock().unwrap().pictures.insert(3, b"broken".to_vec());
    w.sync().await;
    assert_eq!(w.duplicates().await, "same:2,1");
    let v = w.app.db.call(|c| duplicates::summary(c)).await.unwrap();
    assert_eq!((v["failed"].clone(), v["total"].as_i64().unwrap() - 1), (json!(1), v["compared"].as_i64().unwrap()));
    // 读不到 NAS 时不怪照片
    w.sql("DELETE FROM cache.prints; DELETE FROM dup_compared").await;
    w.nas.lock().unwrap().image_down = true;
    assert!(w.scanner.step().await.is_err());
    assert_eq!(w.text("SELECT count(*) AS x FROM cache.prints").await, "0");
}

async fn fingerprints_are_disposable() {
    let a = picture(7777);
    let mut w = World::with_pictures(&[(1, a.clone()), (2, a.clone()), (3, edited(&a))]).await;
    w.sync().await;
    w.app.db.tx(|c| duplicates::dismiss(c, &[2, 3])).await.unwrap();
    assert_eq!(w.duplicates().await, "same:2,1");
    w.app.db.close().await;
    // 指纹文件损坏：自动重建，用户的决定还在
    let dir = tempfile::tempdir().unwrap();
    w.app.db.call({ let to = dir.path().join("app.db"); move |c| Ok(c.execute("VACUUM INTO ?", [to.to_string_lossy()])?) }).await.unwrap();
    fs::write(dir.path().join("prints.db"), "不是数据库".repeat(1000)).unwrap();
    fs::copy(w.dir.path().join("session.json"), dir.path().join("session.json")).unwrap();
    let app = World::open(dir.path(), None).await;
    let mut scanner = Scanner::new(app.clone(), Box::new(FakeAnalyzer::default()));
    assert_eq!(app.db.call(|c| Ok(c.query_row("SELECT count(*) FROM dup_compared", [], |r| r.get::<_, i64>(0))?)).await.unwrap(), 0);
    while scanner.step().await.unwrap() == Next::Again {}
    (w.app, w.scanner) = (app, scanner);
    assert_eq!(w.duplicates().await, "same:2,1");
}

}
