//! 审核列表与用户的决定。写入记录只在这里产生，且只来自用户的操作。

use anyhow::Result;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};

use crate::db;
use crate::settings::Settings;
use crate::suggest::derive;

pub fn summary(c: &Connection) -> Result<Value> {
    let count = |tier: &str| c.query_row("SELECT count(*) FROM photos WHERE tier=?", [tier], |r| r.get::<_, i64>(0));
    let groups: Vec<Value> = c.prepare("SELECT a.id, a.name, count(*), min(r.distance) FROM proposals r
        JOIN photos p ON p.id=r.photo_id AND p.tier='high' JOIN albums a ON a.id=r.album_id
        GROUP BY a.id ORDER BY count(*) DESC, a.name")?
        .query_map([], |r| Ok(json!({"album_id": r.get::<_, i64>(0)?, "name": r.get::<_, String>(1)?, "count": r.get::<_, i64>(2)?})))?
        .collect::<Result<_, _>>()?;
    Ok(json!({"high": count("high")?, "maybe": count("maybe")?, "unknown": count("unknown")?, "groups": groups}))
}

/// 某个角色的高把握照片，由近到远
pub fn group(c: &Connection, album: i64, offset: u32, limit: u32) -> Result<Vec<Value>> {
    Ok(c.prepare("SELECT p.id, p.name, p.taken, r.distance,
            (SELECT group_concat(a.name, '、') FROM proposals o JOIN albums a ON a.id=o.album_id WHERE o.photo_id=p.id AND o.album_id<>r.album_id)
        FROM proposals r JOIN photos p ON p.id=r.photo_id AND p.tier='high'
        WHERE r.album_id=? ORDER BY r.distance, p.id LIMIT ? OFFSET ?")?
        .query_map(params![album, limit, offset], |r| Ok(json!({
            "id": r.get::<_, i64>(0)?, "name": r.get::<_, String>(1)?, "taken": r.get::<_, String>(2)?,
            "distance": r.get::<_, f64>(3)?, "others": r.get::<_, Option<String>>(4)?,
        })))?.collect::<Result<_, _>>()?)
}

/// 逐张审核用的列表，带人物位置和候选角色。从高把握移来的排在最前
pub fn list(c: &Connection, tier: &str, offset: u32, limit: u32) -> Result<Vec<Value>> {
    let s = Settings::load(c)?;
    let photos: Vec<(i64, String, String, Option<String>)> = c.prepare("SELECT p.id, p.name, p.taken, iif(h.batch IS NULL, NULL, ifnull(a.name, '已删除的相册'))
        FROM photos p LEFT JOIN held h ON h.photo_id=p.id LEFT JOIN albums a ON a.id=h.album_id
        WHERE p.tier=? ORDER BY h.batch DESC NULLS LAST, p.taken DESC, p.id DESC LIMIT ? OFFSET ?")?
        .query_map(params![tier, limit, offset], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?.collect::<Result<_, _>>()?;
    photos.into_iter().map(|(id, name, taken, moved_from)| {
        let people: Vec<(i64, String)> = c.prepare_cached("SELECT id, bbox FROM people WHERE photo_id=? AND area>=? ORDER BY area DESC")?
            .query_map(params![id, s.min_area], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?;
        let people: Vec<Value> = people.into_iter().map(|(person, bbox)| {
            let candidates: Vec<Value> = c.prepare_cached("SELECT a.id, a.name, k.distance FROM candidates k
                JOIN albums a ON a.id=k.album_id AND a.enabled=1 AND a.gone=0 WHERE k.person_id=? ORDER BY k.distance LIMIT 3")?
                .query_map([person], |r| Ok(json!({"album_id": r.get::<_, i64>(0)?, "name": r.get::<_, String>(1)?, "distance": r.get::<_, f64>(2)?})))?
                .collect::<Result<_, _>>()?;
            Ok(json!({"bbox": serde_json::from_str::<Value>(&bbox)?, "candidates": candidates}))
        }).collect::<Result<_>>()?;
        let proposals: Vec<i64> = c.prepare_cached("SELECT album_id FROM proposals WHERE photo_id=? ORDER BY distance")?
            .query_map([id], |r| r.get(0))?.collect::<Result<_, _>>()?;
        let accepted: Vec<String> = c.prepare_cached("SELECT a.name FROM decisions d JOIN albums a ON a.id=d.album_id WHERE d.photo_id=? AND d.accepted=1")?
            .query_map([id], |r| r.get(0))?.collect::<Result<_, _>>()?;
        Ok(json!({"id": id, "name": name, "taken": taken, "people": people, "proposals": proposals, "accepted": accepted, "moved_from": moved_from}))
    }).collect()
}

fn next_batch(c: &Connection) -> Result<i64> {
    let n = db::get(c, "last_batch")?.unwrap_or(0i64) + 1;
    db::set(c, "last_batch", &n)?;
    Ok(n)
}

fn decide(c: &Connection, photo: i64, album: i64, accepted: bool, batch: i64) -> Result<()> {
    c.prepare_cached("INSERT INTO decisions VALUES (?1,?2,?3,?4) ON CONFLICT DO UPDATE SET accepted=?3, batch=?4")?
        .execute(params![photo, album, accepted, batch])?;
    if accepted {
        // 已在队列里的不重复添加；失败过的、或写入后又被用户移出相册的，重新排队
        c.prepare_cached("INSERT INTO writes (photo_id, album_id, batch, created_at, updated_at) VALUES (?1,?2,?3,?4,?4)
            ON CONFLICT (photo_id, album_id) DO UPDATE SET state='queued', attempts=0, error=NULL, batch=?3, created_at=?4, updated_at=?4
            WHERE state IN ('failed','done')")?.execute(params![photo, album, batch, db::now()])?;
    }
    Ok(())
}

fn exists(c: &Connection, sql: &str, p: impl rusqlite::Params) -> Result<bool> {
    Ok(c.prepare_cached(sql)?.exists(p)?)
}

/// 整组确认：`accept` 加入该相册，`hold` 移到待确认、由用户逐张处理。返回撤销用的批次号和两者实际生效的数量。
pub fn decide_group(c: &Connection, album: i64, accept: &[i64], hold: &[i64]) -> Result<(i64, usize, usize)> {
    let (s, batch) = (Settings::load(c)?, next_batch(c)?);
    // 页面打开后建议可能已变化，只处理用户当时看到且仍然有效的
    let valid = |photo: i64| exists(c, "SELECT 1 FROM proposals r JOIN photos p ON p.id=r.photo_id AND p.tier='high' WHERE r.photo_id=? AND r.album_id=?", [photo, album]);
    let (mut accepted, mut held) = (0, 0);
    for &photo in accept {
        if valid(photo)? {
            decide(c, photo, album, true, batch)?;
            derive(c, photo, &s)?;
            accepted += 1;
        }
    }
    for &photo in hold {
        if valid(photo)? {
            c.prepare_cached("INSERT OR REPLACE INTO held VALUES (?,?,?)")?.execute([photo, album, batch])?;
            derive(c, photo, &s)?;
            held += 1;
        }
    }
    Ok((batch, accepted, held))
}

/// 逐张确认：用户给出这张图的全部角色，此后不再询问。
pub fn decide_photo(c: &Connection, photo: i64, albums: &[i64]) -> Result<Option<i64>> {
    let open = exists(c, "SELECT 1 FROM photos WHERE id=? AND gone=0 AND verdict IS NULL AND tier IS NOT NULL", [photo])?;
    for a in albums {
        if !exists(c, "SELECT 1 FROM albums WHERE id=? AND gone=0", [a])? {
            return Ok(None);
        }
    }
    if !open || albums.is_empty() {
        return Ok(None);
    }
    let batch = next_batch(c)?;
    let proposed: Vec<i64> = c.prepare_cached("SELECT album_id FROM proposals WHERE photo_id=?")?
        .query_map([photo], |r| r.get(0))?.collect::<Result<_, _>>()?;
    for a in proposed.iter().filter(|a| !albums.contains(a)) {
        decide(c, photo, *a, false, batch)?;
    }
    for a in albums {
        decide(c, photo, *a, true, batch)?;
    }
    verdict(c, photo, "done", batch)?;
    Ok(Some(batch))
}

fn verdict(c: &Connection, photo: i64, verdict: &str, batch: i64) -> Result<()> {
    c.execute("UPDATE photos SET verdict=?, verdict_batch=? WHERE id=?", params![verdict, batch, photo])?;
    derive(c, photo, &Settings::load(c)?)
}

/// 标记为忽略或未知角色，不再出现在审核列表
pub fn mark(c: &Connection, photos: &[i64], as_: &str) -> Result<i64> {
    let batch = next_batch(c)?;
    for &p in photos {
        if exists(c, "SELECT 1 FROM photos WHERE id=? AND tier IS NOT NULL", [p])? {
            verdict(c, p, as_, batch)?;
        }
    }
    Ok(batch)
}

/// 撤销一次操作中尚未写入飞牛的部分。返回（已撤销照片数，已写入而无法撤销的数量）。
pub fn undo(c: &Connection, batch: i64) -> Result<(usize, usize)> {
    let photos: Vec<i64> = c.prepare("SELECT photo_id FROM decisions WHERE batch=?1 UNION SELECT id FROM photos WHERE verdict_batch=?1
            UNION SELECT photo_id FROM held WHERE batch=?1")?
        .query_map([batch], |r| r.get(0))?.collect::<Result<_, _>>()?;
    let s = Settings::load(c)?;
    let (mut undone, mut kept) = (0, 0);
    for p in photos {
        let started: Option<i64> = c.query_row("SELECT 1 FROM writes WHERE photo_id=? AND batch=? AND (state IN ('writing','done') OR attempts>0) LIMIT 1",
            [p, batch], |r| r.get(0)).optional()?;
        if started.is_some() {
            kept += 1;
            continue;
        }
        c.execute("DELETE FROM writes WHERE photo_id=? AND batch=?", [p, batch])?;
        c.execute("DELETE FROM decisions WHERE photo_id=? AND batch=?", [p, batch])?;
        c.execute("DELETE FROM held WHERE photo_id=? AND batch=?", [p, batch])?;
        c.execute("UPDATE photos SET verdict=NULL, verdict_batch=NULL WHERE id=? AND verdict_batch=?", [p, batch])?;
        derive(c, p, &s)?;
        undone += 1;
    }
    Ok((undone, kept))
}
