//! 写入飞牛：加入相册、新建相册、失败与恢复。

use std::fs;

use super::*;
use crate::{review, writer};

test! {

async fn undo_window_delays_writing() {
    let mut w = World::new(&[(1, "1:0.05")]).await;
    w.scan().await;
    w.group(1, &[1], &[]).await;
    let nas = w.app.nas.photos().unwrap();
    assert!(matches!(writer::step(&w.app, &nas, 30).await.unwrap(), writer::Step::Idle));
    assert!(matches!(writer::step(&w.app, &nas, 0).await.unwrap(), writer::Step::Wrote { count: 1, .. }));
}

async fn new_characters_get_an_album_after_the_undo_window() {
    let mut w = World::new(&[(1, "5:0"), (2, "5:0.02"), (3, "5:0.03"), (4, "1:0.05 5:0.4"), (5, "6:0")]).await;
    w.nas.lock().unwrap().covers.insert(10, "/p/api/v1/stream/p/t/4/s/u4");
    w.scan().await;
    assert_eq!(w.tiers().await, "1=unknown 2=unknown 3=unknown 4=high 5=unknown");
    // 撤销后不留下任何东西
    let (batch, count, new) = w.assign(&[1, 2], &[], "新人").await.unwrap();
    assert_eq!((count, new, w.tiers().await), (2, true, "3=unknown 4=high 5=unknown".into()));
    assert!(matches!(writer::step(&w.app, &w.app.nas.photos().unwrap(), 30).await.unwrap(), writer::Step::Idle), "撤销时间内不创建");
    assert_eq!(w.app.db.tx(move |c| review::undo(c, batch)).await.unwrap(), (2, 0));
    assert_eq!((w.tiers().await, w.text("SELECT id AS x FROM albums WHERE id<0").await), ("1=unknown 2=unknown 3=unknown 4=high 5=unknown".into(), String::new()));
    w.write_all().await;
    assert!(w.log().is_empty());

    // 先后两次输入同一个名字，只建一个相册；多人图可以同时加入已有的角色；其间的同步不影响
    assert_eq!(w.assign(&[1], &[], " 新人 ").await.unwrap().1, 1);
    w.sync().await;
    assert_eq!(w.assign(&[4], &[1], "新人").await.unwrap().1, 1);
    assert_eq!(w.text("SELECT name AS x FROM albums WHERE gone=0 ORDER BY id").await, "角色1 角色2 角色3 角色9", "建好之前不出现在相册列表里");
    w.write_all().await;
    assert_eq!(w.log(), ["新建新人:{1, 4}", "加入1:[4]"]);
    assert_eq!(w.text("SELECT id||name||enabled||gone||photo_count AS x FROM albums WHERE name='新人'").await, "10新人102");
    assert_eq!(w.text("SELECT photo_id AS x FROM album_covers WHERE album_id=10").await, "4", "封面也跟着飞牛");
    assert_eq!(w.text("SELECT photo_id||'>'||album_id||state AS x FROM writes ORDER BY 1").await, "1>10done 4>10done 4>1done");

    // 新相册立即作为参考，同一角色的其他照片得到建议；再次输入名字时直接加入
    w.app.refs_dirty.store(true, Relaxed);
    w.scan().await;
    assert_eq!((w.tiers().await, w.proposals().await), ("2=maybe 3=maybe 5=unknown".into(), "2>10 3>10".into()));
    assert_eq!(w.assign(&[2], &[], "新人").await.unwrap().2, false);
    w.write_all().await;
    assert_eq!(w.log().last().unwrap(), "加入10:[2]");
    w.sync().await;
    assert_eq!(w.tiers().await, "3=maybe 5=unknown");

    for name in ["", "  ", "a\nb", &"长".repeat(41)] {
        assert!(w.assign(&[5], &[], name).await.is_err());
    }
    assert!(w.assign(&[1, 999], &[], "别人").await.is_err(), "已处理过的照片");
    assert_eq!(w.text("SELECT id AS x FROM albums WHERE id<0").await, "");
}

async fn new_albums_survive_crashes_and_refusals() {
    let mut w = World::new(&[(1, "5:0"), (2, "6:0"), (3, "1:0.05")]).await;
    w.scan().await;
    // 飞牛已经建好，程序没来得及记录就退出：重启后不重复创建
    w.assign(&[1], &[], "甲").await.unwrap();
    {
        let mut n = w.nas.lock().unwrap();
        n.names.insert(20, "甲".into());
        n.albums.insert(20, BTreeSet::new());
    }
    w.write_all().await;
    assert_eq!(w.log(), ["加入20:[1]"]);
    // 名字被拒绝：不反复重试，放回审核，其他写入照常
    w.nas.lock().unwrap().refuse = Some("名称不可用");
    w.assign(&[2], &[], "乙").await.unwrap();
    w.group(1, &[3], &[]).await;
    w.write_all().await;
    assert_eq!((w.tiers().await, w.log().last().unwrap().as_str()), ("2=unknown".into(), "加入1:[3]"));
    assert_eq!(w.text("SELECT message AS x FROM events WHERE level='error'").await, "飞牛没有创建相册「乙」：名称不可用。照片已放回审核，可以换个名字");
    assert_eq!(w.text("SELECT id AS x FROM albums WHERE id<0").await, "");
    // 连不上时保留，恢复后继续
    w.nas.lock().unwrap().refuse = None;
    w.assign(&[2], &[], "丙").await.unwrap();
    w.nas.lock().unwrap().unauthorized = true;
    engine::write_step(&w.app).await.unwrap();
    assert_eq!(w.text("SELECT state AS x FROM writes WHERE photo_id=2").await, "queued");
}

async fn writing_stops_after_repeated_failures_and_resumes() {
    let mut w = World::new(&[(1, "1:0.05")]).await;
    w.scan().await;
    for lie in [true, false] {
        {
            let mut n = w.nas.lock().unwrap();
            (n.lie, n.reject_writes) = (lie, !lie);
            n.writes.clear();
        }
        w.group(1, &[1], &[]).await;
        for _ in 0..6 {
            engine::write_step(&w.app).await.unwrap();
        }
        assert_eq!(w.written().len(), 3, "连续失败 3 次后应停止");
        assert!(w.app.db.call(|c| writer::stopped(c)).await.unwrap().is_some());
        assert_eq!(w.text("SELECT state AS x FROM writes").await, "failed");
        w.app.db.tx(|c| writer::resume(c)).await.unwrap();
    }
    {
        let mut n = w.nas.lock().unwrap();
        (n.lie, n.reject_writes) = (false, false);
    }
    w.write_all().await;
    assert!(w.nas.lock().unwrap().albums[&1].contains(&1));
}

async fn crash_while_writing_does_not_write_twice() {
    let mut w = World::new(&[(1, "1:0.05"), (2, "1:0.06")]).await;
    w.scan().await;
    w.group(1, &[1, 2], &[]).await;
    // 照片 1 已写进飞牛，但程序在记录结果之前崩溃
    w.sql("UPDATE writes SET state='writing'").await;
    w.nas.lock().unwrap().albums.get_mut(&1).unwrap().insert(1);
    w.app = World::open(w.dir.path(), None).await;
    w.write_all().await;
    assert_eq!(w.written(), [(1, vec![2])]);
    assert_eq!(w.text("SELECT state AS x FROM writes").await, "done done");
}

async fn expired_session_keeps_everything() {
    let mut w = World::new(&[(1, "1:0.05"), (2, "1:0.06")]).await;
    w.scan().await;
    w.group(1, &[1], &[]).await;
    w.nas.lock().unwrap().unauthorized = true;
    engine::write_step(&w.app).await.unwrap();
    assert_eq!((w.app.nas.status().state, w.text("SELECT state||attempts AS x FROM writes").await), ("expired", "queued0".into()));
    w.nas.lock().unwrap().unauthorized = false;
    let endpoint = Endpoint { url: w.app.nas.status().url.unwrap(), cert_sha256: None };
    w.app.nas.connect(session(endpoint, "T2")).unwrap();
    w.write_all().await;
    assert_eq!(w.written(), [(1, vec![1])]);
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(fs::metadata(w.dir.path().join("session.json")).unwrap().permissions().mode() & 0o777, 0o600);
}

}
