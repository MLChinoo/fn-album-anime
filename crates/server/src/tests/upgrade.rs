//! 用旧版本留下的数据库启动。

use super::duplicates::{picture, toned};
use super::*;
use crate::{duplicates, review};

test! {

async fn old_databases_gain_the_new_table() {
    let mut w = World::new(&[(1, "1:0.05")]).await;
    w.scan().await;
    w.sql("DROP TABLE held").await; // 0.1.3 的数据库
    let app = World::open(w.dir.path(), None).await;
    app.db.tx(|c| review::decide_group(c, 1, &[], &[1])).await.unwrap();
    assert_eq!(w.tiers().await, "1=maybe");
    // 照片从图库删除后，记录一并清掉
    w.sql("DELETE FROM photos WHERE id=1").await;
    assert_eq!(w.text("SELECT photo_id AS x FROM held").await, "");
}

async fn photos_hidden_by_older_versions_come_back() {
    let mut w = World::new(&[(1, "real 1:0.05"), (2, "1:0.05:0.01"), (3, "bad")]).await;
    w.scan().await;
    assert_eq!(w.tiers().await, "1=maybe 2=unknown 3=unknown");
    // 第二遍：更新之后又临时退回过旧版本
    for _ in 0..2 {
        // 0.2.1：判成实拍的没有检测人物，三张都不显示
        w.sql("DELETE FROM people WHERE photo_id=1; UPDATE photos SET people=0 WHERE id=1; UPDATE photos SET tier=NULL").await;
        let before = w.analyzed.0.lock().unwrap().len();
        w.app = World::open(w.dir.path(), None).await;
        assert_eq!(w.tiers().await, "2=unknown 3=unknown", "启动时立即显示");
        w.scanner = Scanner::new(w.app.clone(), Box::new(w.analyzed.clone()));
        w.scan().await;
        assert_eq!(w.tiers().await, "1=maybe 2=unknown 3=unknown");
        assert_eq!(w.analyzed.0.lock().unwrap().len(), before + 1, "只补扫缺少的");
    }
}

async fn details_missing_after_an_upgrade_are_fetched_first() {
    let mut w = World::with_pictures(&[(1, picture(7777)), (2, picture(7777))]).await;
    w.scan().await;
    let before = w.duplicates().await;
    assert!(!before.is_empty());
    // 从 0.1.5 升级：没有分辨率，也不知道哪些是动态照片
    w.sql("DELETE FROM photo_info; UPDATE photos SET verdict='unknown' WHERE id=(SELECT min(id) FROM photos)").await;
    let app = World::open(w.dir.path(), None).await;
    let incomplete = async || app.db.call(|c| duplicates::summary(c)).await.unwrap()["incomplete"].clone();
    assert_eq!(incomplete().await, true);
    assert_eq!(app.db.call(|c| Ok(duplicates::groups(c, &Settings::load(c)?)?.len())).await.unwrap(), 0, "补全之前不能选择");
    assert!(app.sync_now.load(Relaxed), "不等定时同步");
    assert_eq!(w.text("SELECT count(*) AS x FROM photos WHERE verdict='unknown'").await, "0", "不再有“其他角色”标记");
    w.sync().await;
    assert_eq!((incomplete().await, w.duplicates().await), (false.into(), before));
    assert!(!World::open(w.dir.path(), None).await.sync_now.load(Relaxed));
}

async fn covers_missing_after_an_upgrade_are_fetched_first() {
    let mut w = World::new(&[]).await;
    w.nas.lock().unwrap().covers.insert(1, "/p/api/v1/stream/p/t/103/s/u103");
    w.sql("DROP TABLE album_covers").await; // 0.3.2 的数据库
    w.app = World::open(w.dir.path(), None).await;
    assert!(w.app.sync_now.load(Relaxed), "不等定时扫描");
    w.scanner = Scanner::new(w.app.clone(), Box::new(w.analyzed.clone()));
    w.scan().await;
    assert_eq!(w.text("SELECT album_id||'>'||ifnull(photo_id,'-') AS x FROM album_covers ORDER BY album_id").await, "1>103 2>- 3>- 9>-");
    assert!(!World::open(w.dir.path(), None).await.sync_now.load(Relaxed));
}

async fn duplicates_are_compared_again_when_the_rules_change() {
    let (a, b, d) = (picture(7777), picture(8888), picture(9999));
    let mut w = World::with_pictures(&[(1, a.clone()), (2, toned(&a)), (3, b.clone()), (4, b.clone()), (201, d.clone()), (202, d)]).await;
    w.settings(|s| s.min_similarity = 0.6).await;
    w.sync().await;
    assert_eq!(w.duplicates().await, "different:2,1 same:202,201 same:4,3");
    w.app.db.tx(|c| duplicates::dismiss(c, &[201, 202])).await.unwrap();
    // 第一遍：0.2.4 留下的数据，不到 80% 的没有保存。第二遍：退回去用过一阵。第三遍：以后规则又变了
    for old in ["CREATE TABLE dup_done (photo_id INTEGER PRIMARY KEY); INSERT INTO dup_done SELECT id FROM photos; DELETE FROM dup_compared",
        "DELETE FROM dup_compared WHERE photo_id=1", "UPDATE dup_compared SET rules=0"] {
        w.sql("DELETE FROM dup_pairs WHERE score<0.8").await;
        w.sql(old).await;
        w.app = World::open(w.dir.path(), None).await;
        w.scanner = Scanner::new(w.app.clone(), Box::new(w.analyzed.clone()));
        assert_eq!(w.duplicates().await, "same:4,3", "已经找到的照常显示");
        w.scan().await;
        assert_eq!(w.duplicates().await, "different:2,1 same:4,3", "补上缺少的，看过的不再提示");
        assert_eq!(w.text("SELECT max(attempts) AS x FROM cache.prints").await, "1", "指纹不用重算");
    }
}

}
