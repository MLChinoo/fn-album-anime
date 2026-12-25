//! 审核：用户的决定与撤销。

use super::*;
use crate::{review, suggest, writer};

test! {

async fn confirm_group_writes_once_and_verifies() {
    let mut w = World::new(&[(1, "1:0.05"), (2, "1:0.06"), (3, "1:0.07"), (6, "1:0.05 2:0.06")]).await;
    w.scan().await;
    w.group(1, &[1, 2, 6, 6, 999], &[3]).await; // 重复和不存在的照片应被忽略
    assert_eq!(w.tiers().await, "3=maybe 6=high");
    w.write_all().await;
    assert_eq!(w.written(), [(1, vec![1, 2, 6])]);
    assert_eq!(w.proposals().await, "3>1 6>2", "多人图的另一个角色仍等待确认");
    w.group(2, &[6], &[]).await;
    w.group(2, &[6], &[]).await; // 重复提交
    w.write_all().await;
    // 同步后，由本程序写入的照片不会再冒出来
    w.sync().await;
    assert_eq!(w.written(), [(1, vec![1, 2, 6]), (2, vec![6])]);
    assert_eq!((w.tiers().await, w.proposals().await), ("3=maybe".into(), "3>1".into()));
}

async fn task_page_counts_every_photo_once() {
    // 2 画了两个角色，5 读不出来。另有 20 张用户自己归类的
    let mut w = World::new(&[(1, "1:0.05"), (2, "1:0.05 2:0.06"), (3, "1:0.05"), (4, "5:0"), (5, "bad"), (6, "1:0.05"), (7, "1:0.05")]).await;
    assert_eq!(w.counts().await, "27 = 20 sorted + 7 new; 识别 0/7");
    w.scan().await;
    assert_eq!(w.counts().await, "27 = 20 sorted + 7 review; 识别 7/7");
    w.group(1, &[1, 2, 3], &[]).await;
    w.app.db.tx(|c| review::ignore(c, &[4, 7])).await.unwrap();
    let waiting = "27 = 20 sorted + 2 writing + 2 ignored + 3 review; 识别 7/7";
    assert_eq!(w.counts().await, waiting, "2 的另一个角色还要用户决定");
    w.sql("UPDATE writes SET state='failed'").await;
    assert_eq!(w.counts().await, waiting, "写入失败的不能算已归类");
    w.app.db.tx(|c| writer::resume(c)).await.unwrap();
    w.write_all().await;
    assert_eq!(w.counts().await, "27 = 22 sorted + 2 ignored + 3 review; 识别 7/7");
    w.group(2, &[2], &[]).await;
    assert_eq!(w.counts().await, "27 = 23 sorted + 2 ignored + 2 review; 识别 7/7");
    // 用户在飞牛里：移出 1，删除 5，自己归类 4 和 6
    {
        let mut n = w.nas.lock().unwrap();
        n.albums.get_mut(&1).unwrap().remove(&1);
        n.photos.remove(&5);
        n.albums.get_mut(&2).unwrap().extend([4, 6]);
    }
    w.sync().await;
    assert_eq!(w.counts().await, "26 = 24 sorted + 1 ignored + 1 review; 识别 4/4", "自己归类的不再需要识别");
    let summary = w.app.db.call(|c| review::summary(c)).await.unwrap();
    assert_eq!(["high", "maybe", "unknown", "ignored"].map(|t| summary[t].as_i64().unwrap()).iter().sum::<i64>(), 2, "和审核页一致");
    // 换了识别模型，除了用户自己归类的都要重新识别：已经处理完的不能变回待识别
    w.sql("UPDATE photos SET scan='pending', tier=NULL").await;
    assert_eq!(w.counts().await, "26 = 24 sorted + 1 ignored + 1 new; 识别 0/4");
}

async fn held_photos_wait_for_individual_review() {
    // 4 画了两个角色；5 本来就是待确认，日期最新
    let mut w = World::new(&[(1, "1:0.05"), (2, "1:0.05"), (3, "1:0.05"), (4, "1:0.05 2:0.06"), (5, "2:0.15")]).await;
    w.scan().await;
    let list = async |w: &World| {
        let l = w.app.db.call(|c| review::list(c, "maybe", "", &[], 60)).await.unwrap();
        l["photos"].as_array().unwrap().iter().map(|p| format!("{}<{}", p["id"], p["moved_from"].as_str().unwrap_or("-"))).collect::<Vec<_>>().join(" ")
    };
    let batch = w.group(1, &[1], &[2, 4, 999]).await;
    assert_eq!(w.tiers().await, "2=maybe 3=high 4=maybe 5=maybe");
    assert_eq!(list(&w).await, "4<角色1 2<角色1 5<-", "移来的排在最前");
    assert_eq!(w.proposals().await, "2>1 3>1 4>1 4>2 5>2", "原来的角色仍是候选");
    // 已移走的，不能再被旧页面整组确认；多人图也不会留在另一个角色的分组里
    w.group(1, &[2, 4], &[]).await;
    w.group(2, &[4], &[]).await;
    assert!(w.app.db.call(|c| review::group(c, 2, 0, 60)).await.unwrap().is_empty());
    // 重新同步、重新推导后仍留在待确认
    w.sync().await;
    w.app.db.tx(|c| suggest::derive_all(c, &Settings::load(c)?)).await.unwrap();
    assert_eq!(w.tiers().await, "2=maybe 3=high 4=maybe 5=maybe");

    // 一起撤销：加入的和移走的都恢复
    assert_eq!(w.app.db.tx(move |c| review::undo(c, batch)).await.unwrap(), (4 - 1, 0));
    assert_eq!(w.tiers().await, "1=high 2=high 3=high 4=high 5=maybe");

    // 看过之后：可以选回原来的角色，也可以换成别的，此时才记下“不是原来那个”
    w.group(1, &[], &[2, 4]).await;
    let back = w.photo(2, &[1]).await.unwrap();
    w.photo(4, &[2]).await.unwrap();
    assert_eq!(w.text("SELECT photo_id||':'||album_id||'='||accepted AS x FROM decisions ORDER BY 1").await, "2:1=1 4:1=0 4:2=1");
    // 撤销逐张确认后，回到待确认而不是高把握
    w.app.db.tx(move |c| review::undo(c, back)).await.unwrap();
    assert_eq!(w.tiers().await, "1=high 2=maybe 3=high 5=maybe");
    w.photo(2, &[9]).await.unwrap();
    w.write_all().await;
    assert_eq!(w.written(), [(2, vec![4]), (9, vec![2])]);
    w.sync().await;
    assert_eq!(w.tiers().await, "1=high 3=high 5=maybe");
}

async fn ignored_photos_can_be_listed_and_put_back() {
    let mut w = World::new(&[(1, "1:0.05"), (2, "1:0.4"), (3, "2:0.4"), (4, "1:0.4")]).await;
    w.scan().await;
    for ids in [&[2][..], &[1, 3]] {
        w.app.db.tx(move |c| review::ignore(c, ids)).await.unwrap();
    }
    let list = async |w: &World| {
        let (l, n) = w.app.db.call(|c| Ok((review::list(c, "ignored", "", &[], 60)?, review::summary(c)?["ignored"].clone()))).await.unwrap();
        let l = l["photos"].as_array().unwrap();
        assert_eq!(n, l.len());
        l.iter().map(|p| p["id"].to_string()).collect::<Vec<_>>().join(" ")
    };
    assert_eq!(list(&w).await, "3 1 2", "最近忽略的在前");
    // 用户在飞牛里自己归类后，不再列出
    w.nas.lock().unwrap().albums.get_mut(&9).unwrap().insert(3);
    w.sync().await;
    assert_eq!(list(&w).await, "1 2");
    assert_eq!(w.app.db.tx(|c| review::unignore(c, &[1, 2, 4, 999])).await.unwrap(), 2);
    assert_eq!(w.tiers().await, "1=high 2=unknown 4=unknown", "回到原来的分档");
    assert_eq!(list(&w).await, "");
}

async fn an_open_page_catches_up_without_missing_any() {
    let mut w = World::new(&[(1, "1:0.4"), (2, "1:0.4"), (3, "1:0.4")]).await;
    w.scan().await;
    // 网页上有 have，后端回答：不在了的、接着给出的、还剩几张
    let ask = async |w: &World, have: &'static [i64], limit: usize| {
        let r = w.app.db.call(move |c| review::list(c, "unknown", "", have, limit)).await.unwrap();
        let ids = |v: &serde_json::Value| v.as_array().unwrap().iter().map(|p| p.get("id").unwrap_or(p).to_string()).collect::<Vec<_>>().join(" ");
        (ids(&r["gone"]), ids(&r["photos"]), r["left"].as_i64().unwrap())
    };
    let changes = async |w: &World| w.app.db.call(|c| review::summary(c)).await.unwrap()["changes"].as_u64().unwrap();
    let answer = |gone: &str, new: &str, left| (gone.to_string(), new.to_string(), left);
    assert_eq!(ask(&w, &[], 2).await, answer("", "3 2", 1));
    let before = changes(&w).await;
    assert_eq!((w.scanner.step().await.unwrap(), changes(&w).await), (Next::Idle, before), "空闲时不变，网页不用反复核对");

    // 又识别出 4、5，排在最前；同时 2 在别处归类了
    {
        let mut n = w.nas.lock().unwrap();
        n.photos.extend([(4, "1:0.4".into()), (5, "2:0.4".into())]);
        n.albums.get_mut(&1).unwrap().insert(2);
    }
    w.sync().await;
    assert_ne!(changes(&w).await, before);
    assert_eq!(ask(&w, &[3, 2], 0).await, answer("2", "", 3), "只核对，不往下读");
    assert_eq!(ask(&w, &[3], 2).await, answer("", "5 4", 1), "新来的也给出来，不会因为排在前面而漏掉");
    assert_eq!(ask(&w, &[3, 5, 4], 60).await, answer("", "1", 0));
    assert_eq!(ask(&w, &[3, 5, 4, 1], 60).await, answer("", "", 0));
    assert_eq!(ask(&w, &[999, 100], 60).await, answer("999 100", "5 4 3 1", 0), "不存在的、不在这一档的都算不在了");
}

async fn recycling_needs_a_listed_photo_and_can_be_undone() {
    let mut w = World::new(&[(1, "1:0.05"), (2, "1:0.15"), (3, "2:0.4"), (4, "1:0.05 2:0.06")]).await;
    w.scan().await;
    w.app.db.tx(|c| review::ignore(c, &[3])).await.unwrap();
    let (url, cookie) = sign_in(&w.app).await;
    let http = client();
    assert_eq!(http.post(format!("{url}/api/review/photos/2/recycle")).send().await.unwrap().status().as_u16(), 401, "未登录不能删除");
    let post = async |path: &str| http.post(format!("{url}/api{path}")).header("cookie", &cookie).send().await.unwrap().status().as_u16();
    let bin = |w: &World| w.nas.lock().unwrap().bin.keys().copied().collect::<Vec<_>>();

    // 已在相册里的参考图、不存在的照片，都不能删
    assert_eq!((post("/review/photos/100/recycle").await, post("/review/photos/999/recycle").await), (409, 409));
    // 等待加入相册的也不能删
    w.group(1, &[4], &[]).await;
    assert_eq!(post("/review/photos/4/recycle").await, 409);
    assert!(bin(&w).is_empty());
    // 飞牛拒绝时，照片仍留在列表里
    w.nas.lock().unwrap().reject_writes = true;
    assert_eq!(post("/review/photos/2/recycle").await, 502);
    w.nas.lock().unwrap().reject_writes = false;
    assert_eq!(w.tiers().await, "1=high 2=maybe 4=high");

    assert_eq!((post("/review/photos/2/recycle").await, post("/review/photos/3/recycle").await), (200, 200));
    assert_eq!(bin(&w), [2, 3]);
    assert_eq!(post("/review/photos/2/recycle").await, 409, "重复提交");
    w.sync().await;
    assert_eq!(w.tiers().await, "1=high 4=high");

    // 还原后回到原处，不重新识别
    let analyzed = w.analyzed.0.lock().unwrap().len();
    assert_eq!((post("/review/photos/2/restore").await, post("/review/photos/3/restore").await), (200, 200));
    assert_eq!(post("/review/photos/1/restore").await, 409);
    assert!(bin(&w).is_empty());
    w.sync().await;
    assert_eq!(w.tiers().await, "1=high 2=maybe 4=high");
    assert_eq!(w.text("SELECT id AS x FROM photos WHERE verdict='ignored'").await, "3");
    assert_eq!(w.analyzed.0.lock().unwrap().len(), analyzed);
}

async fn undo_before_writing_and_not_after() {
    let mut w = World::new(&[(1, "1:0.05"), (2, "2:0.15"), (3, "3:0.4")]).await;
    w.scan().await;
    let start = w.tiers().await;
    let a = w.group(1, &[1], &[]).await;
    let b = w.photo(2, &[1, 3]).await.unwrap();
    let c = w.app.db.tx(|c| review::ignore(c, &[3])).await.unwrap();
    assert_eq!(w.tiers().await, "");
    for batch in [a, b, c] {
        assert_eq!(w.app.db.tx(move |c| review::undo(c, batch)).await.unwrap(), (1, 0));
    }
    assert_eq!(w.tiers().await, start);
    w.write_all().await;
    assert!(w.written().is_empty());

    let a = w.group(1, &[1], &[]).await;
    w.write_all().await;
    assert_eq!(w.app.db.tx(move |c| review::undo(c, a)).await.unwrap(), (0, 1));
}

}
