//! 删除：把用户确认过的照片移到飞牛的回收站，并核对结果。

use std::collections::HashSet;
use std::time::Duration;

use anyhow::Result;
use rusqlite::{Connection, params};

use super::MAX_ATTEMPTS;
use super::decide::inherit;
use crate::app::App;
use crate::{db, review};

const REMOVE_BATCH: usize = 50;
/// 超过这么久没有扫描，就先扫描，免得漏掉用户刚在飞牛里做的归类
const FRESH: i64 = 300;

enum Plan {
    Nothing,
    /// 需要先扫描
    Stale,
    Ready {
        photos: Vec<i64>,
        /// 其中有以前试过、但没确认结果的
        tried: bool,
        canceled: Vec<String>,
    },
}

fn plan(c: &Connection, delay: i64, looked_at: i64) -> Result<Plan> {
    let now = db::now();
    let due: Vec<(i64, String, bool, i64, i64, u32, String, bool)> = c.prepare_cached(&format!("SELECT r.photo_id, r.keep, r.inherit, r.batch, r.created_at, r.attempts, p.name, r.state='working' OR r.error IS NOT NULL
        FROM removals r JOIN photos p ON p.id=r.photo_id WHERE r.state IN ('queued','working') AND r.created_at<=? ORDER BY r.attempts, r.created_at, r.photo_id LIMIT {}", REMOVE_BATCH * 20))?
        .query_map([now - delay], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?)))?.collect::<Result<_, _>>()?;
    if due.is_empty() {
        return Ok(Plan::Nothing);
    }
    if now - looked_at > FRESH {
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
    let looked_at = app.status.lock().unwrap().looked_at;
    let (photos, tried, canceled) = match app.db.tx(move |c| plan(c, delay, looked_at)).await? {
        Plan::Nothing => return Ok(None),
        Plan::Stale => {
            app.look_soon();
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
    let result = app.nas.check(async {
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
    }.await);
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
        Err(e) => (photos.iter().copied().collect(), e.to_string(), !e.is_outage()),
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
