//! 与真实图库同等规模的数据：查询要快。

use std::fs;
use std::sync::atomic::AtomicU64;

use super::fake::feature;
use super::*;
use crate::{db, review, suggest};

/// 接近真实图库的数据：2.3 万张照片，大多是范围外的旧照片，或相册里用不着识别的；130 个角色相册，多数很小、凑不够参考图。
/// 编号从 10001 开始：先是 110 个小相册（各 15 张），再是 20 个大相册（各 540 张），然后是未归类的新照片和旧照片。
const FULL_SIZE: &str = "
WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<130)
    INSERT INTO albums (id, name, photo_count, enabled) SELECT 1000+i, '相册'||i, iif(i<=110, 15, 540), 1 FROM n;
WITH RECURSIVE n(i) AS (SELECT 0 UNION ALL SELECT i+1 FROM n WHERE i<23299)
    INSERT INTO photos (id, uuid, name, kind, taken, m_url, s_url) SELECT 10001+i, 'u'||i, i||'.jpg', 'jpeg', iif(i<13000, 2025, 2018)||':01:01 00:00:00', 'm', 's' FROM n;
INSERT INTO members SELECT 1001+(id-10001)/15, id FROM photos WHERE id BETWEEN 10001 AND 11650;
INSERT INTO members SELECT 1111+(id-11651)/540, id FROM photos WHERE id BETWEEN 11651 AND 22450;
UPDATE photos SET scan='done', anime=0.9, people=1 WHERE id BETWEEN 10001 AND 11650 OR id BETWEEN 11651 AND 22450 AND (id-11651)%540<40 OR id BETWEEN 22451 AND 23000;
INSERT INTO photo_info SELECT id, 1000, 1000, 1000, 0 FROM photos WHERE id>10000;
INSERT INTO cache.prints SELECT id, uuid, x'00', 1 FROM photos WHERE m_url<>'';
INSERT INTO dup_compared SELECT id, 1000 FROM photos;
INSERT INTO dup_pairs SELECT id, id+1, 'same', 1, 1 FROM photos WHERE id BETWEEN 10001 AND 10400 AND id%2=1;
";

test! {

/// 网页和后台会反复执行的查询，在真实规模的图库里也必须很轻。数的是 SQLite 执行的步数，不受机器快慢影响。
async fn repeated_queries_stay_cheap_in_a_full_size_library() {
    let mut w = World::new(&[]).await;
    w.scan().await;
    w.sql(FULL_SIZE).await;
    w.settings(|s| (s.since, s.find_duplicates) = (Some("2025-01-01".into()), true)).await;
    let steps = Arc::new(AtomicU64::new(0));
    let count = steps.clone();
    w.app.db.call(move |c| Ok(c.progress_handler(100, Some(move || { count.fetch_add(100, Relaxed); false }))?)).await.unwrap();

    let (url, cookie) = sign_in(&w.app).await;
    let mut slow = vec![];
    let get = ["/state", "/tasks", "/albums", "/review", "/duplicates", "/settings", "/events", "/writes", "/update"].map(|path| (path, None));
    let post = [("/review/photos", r#"{"tier":"unknown","limit":60}"#), ("/duplicates/groups", r#"{"tier":"same","limit":20}"#)].map(|(path, body)| (path, Some(body)));
    for (path, body) in get.into_iter().chain(post) {
        steps.store(0, Relaxed);
        let (http, url) = (client(), format!("{url}/api{path}"));
        let request = match body {
            Some(body) => http.post(url).header("content-type", "application/json").body(body),
            None => http.get(url),
        };
        assert_eq!(request.header("cookie", &cookie).send().await.unwrap().status().as_u16(), 200, "{path}");
        slow.push((path, steps.load(Relaxed)));
    }
    steps.store(0, Relaxed);
    assert_eq!(w.scanner.step().await.unwrap(), Next::Idle);
    slow.push(("后台检查一次", steps.load(Relaxed)));
    println!("{slow:?}");
    slow.retain(|(_, n)| *n > 3_000_000); // 现在最多约 170 万，即把全部照片数两三遍
    assert!(slow.is_empty(), "太慢：{slow:?}");
}

/// 与真实图库同等规模。手动运行：cargo test --release -p server -- --ignored --nocapture
#[ignore]
async fn full_size_library() {
    let w = World::new(&[]).await;
    w.sql(FULL_SIZE).await;
    w.settings(|s| s.since = Some("2025-01-01".into())).await;
    let app = &w.app;
    app.db.tx(|c| {
        for id in c.prepare("SELECT id FROM photos WHERE scan='done' AND id>10000")?.query_map([], |r| r.get::<_, i64>(0))?.collect::<Result<Vec<_>, _>>()? {
            let f = feature((id % 113 + 1) as usize, (id % 17) as f32 / 100.0);
            c.execute("INSERT INTO people (photo_id,bbox,area,score,feature) VALUES (?,'[]',0.3,0.9,?)", (id, db::feature_blob(&f)))?;
        }
        Ok(())
    }).await.unwrap();
    macro_rules! time {
        ($what:literal, $e:expr) => {{ let t = std::time::Instant::now(); let r = $e; println!("{}：{:?}", $what, t.elapsed()); r }};
    }
    let refs = time!("载入参考库", app.db.call(|c| suggest::References::load(c, &Settings::load(c)?)).await.unwrap());
    time!("全部重排", suggest::rank_all(&app.db, Arc::new(refs)).await.unwrap());
    time!("重新推导", app.db.tx(|c| suggest::derive_all(c, &Settings::load(c)?)).await.unwrap());
    time!("取下一张参考图", app.db.call(|c| suggest::reference_work(c, &Settings::load(c)?)).await.unwrap());
    time!("取下一张待识别", app.db.call(|c| suggest::next_unsorted(c, &Settings::load(c)?)).await.unwrap());
    time!("统计进度", app.db.call(|c| suggest::progress(c, &Settings::load(c)?)).await.unwrap());
    let summary = time!("审核概况", app.db.call(|c| review::summary(c)).await.unwrap());
    time!("逐张列表", app.db.call(|c| review::list(c, "maybe", "", &[], 60)).await.unwrap());
    println!("高把握 {}，待确认 {}，未知 {}", summary["high"], summary["maybe"], summary["unknown"]);
    println!("{}", fs::read_to_string("/proc/self/status").unwrap().lines().filter(|l| l.starts_with("VmHWM")).collect::<String>());
}

}
