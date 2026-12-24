//! 用户的决定：删哪几张、都保留、撤销。

use anyhow::Result;
use rusqlite::{Connection, params};
use serde::Deserialize;

use super::groups::groups;
use crate::settings::Settings;
use crate::{db, review, suggest};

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
pub(super) fn inherit(c: &Connection, photo: i64, keep: &[i64], batch: i64, since: i64) -> Result<usize> {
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
        suggest::derive(c, best, &Settings::load(c)?)?;
    }
    Ok(missing.len())
}

/// 撤销：取消还没开始的删除，恢复被隐藏的分组。返回（取消的数量，来不及的数量）。
pub fn undo(c: &Connection, batch: i64) -> Result<(usize, usize)> {
    let canceled = c.execute("DELETE FROM removals WHERE batch=? AND state='queued' AND attempts=0", [batch])?;
    let late: i64 = c.query_row("SELECT count(*) FROM removals WHERE batch=? AND state IN ('working','done')", [batch], |r| r.get(0))?;
    let shown = c.execute("DELETE FROM dup_dismissed WHERE batch=?", [batch])?;
    Ok((canceled.max(usize::from(shown > 0)), late as usize))
}
