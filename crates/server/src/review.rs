//! 审核列表与用户的决定。写入记录只在这里产生，且只来自用户的操作。

use std::collections::HashSet;

use anyhow::Result;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};

use crate::db;
use crate::settings::Settings;
use crate::suggest::{UNSORTED, derive};

const IGNORED: &str = "p.verdict='ignored'";

/// 没认出来的原因：读不出图片、可能是实拍、人物太小、和现有角色都不像
const WHY: &str = "CASE WHEN p.scan='failed' OR p.m_url='' THEN 'failed' WHEN p.anime<0.5 THEN 'real' WHEN p.people=0 THEN 'small' ELSE 'other' END";

/// 各档有多少张。`changes` 是数据库改动过多少次，网页凭它判断列表是否需要重新核对
pub fn summary(c: &Connection) -> Result<Value> {
    let count = |tier: &str| c.query_row("SELECT count(*) FROM photos WHERE tier=?", [tier], |r| r.get::<_, i64>(0));
    let groups: Vec<Value> = c.prepare("SELECT a.id, a.name, count(*), min(r.distance) FROM proposals r
        JOIN photos p ON p.id=r.photo_id AND p.tier='high' JOIN albums a ON a.id=r.album_id
        GROUP BY a.id ORDER BY count(*) DESC, a.name")?
        .query_map([], |r| Ok(json!({"album_id": r.get::<_, i64>(0)?, "name": r.get::<_, String>(1)?, "count": r.get::<_, i64>(2)?})))?
        .collect::<Result<_, _>>()?;
    let ignored: i64 = c.query_row(&format!("SELECT count(*) FROM photos p WHERE {IGNORED} AND {UNSORTED}"), [], |r| r.get(0))?;
    let why = c.prepare(&format!("SELECT {WHY}, count(*) FROM photos p WHERE p.tier='unknown' GROUP BY 1"))?
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?.into())))?.collect::<Result<serde_json::Map<_, Value>, _>>()?;
    Ok(json!({"changes": c.total_changes(), "why": why, "high": count("high")?, "maybe": count("maybe")?, "unknown": count("unknown")?, "ignored": ignored, "groups": groups}))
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

/// 逐张审核用的列表，和网页上已有的照片 `have` 核对：哪些不在这一档了（gone）；没有的接着给出最多 `limit` 张，此外还有多少（left）。
///
/// 网页开着时照片会随时增减，按已有的编号来核对，才不会漏掉或重复。从高把握移来的、最近忽略的排在最前。`why` 只看某种原因，空则全部。
pub fn list(c: &Connection, tier: &str, why: &str, have: &[i64], limit: usize) -> Result<Value> {
    let filter = if tier == "ignored" { format!("{IGNORED} AND {UNSORTED} AND ?1=?1") } else { "p.tier=?1".into() };
    let all: Vec<i64> = c.prepare(&format!("SELECT p.id FROM photos p LEFT JOIN held h ON h.photo_id=p.id
        WHERE {filter} AND (?2='' OR {WHY}=?2) ORDER BY ifnull(p.verdict_batch, h.batch) DESC NULLS LAST, p.taken DESC, p.id DESC"))?
        .query_map([tier, why], |r| r.get(0))?.collect::<Result<_, _>>()?;
    let (here, shown) = (all.iter().collect::<HashSet<_>>(), have.iter().collect::<HashSet<_>>());
    let gone: Vec<i64> = have.iter().filter(|id| !here.contains(id)).copied().collect();
    let rest: Vec<i64> = all.iter().filter(|id| !shown.contains(id)).copied().collect();
    let s = Settings::load(c)?;
    let photos = rest.iter().take(limit).map(|&id| photo(c, id, &s)).collect::<Result<Vec<_>>>()?;
    Ok(json!({"gone": gone, "left": rest.len() - photos.len(), "photos": photos}))
}

/// 一张照片的人物位置和候选角色
fn photo(c: &Connection, id: i64, s: &Settings) -> Result<Value> {
    // 全都太小时也列出来，供手动选择
    let people: Vec<(i64, String)> = c.prepare_cached("SELECT id, bbox FROM people WHERE photo_id=?1
            AND (area>=?2 OR NOT EXISTS (SELECT 1 FROM people WHERE photo_id=?1 AND area>=?2)) ORDER BY area DESC")?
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
    Ok(c.prepare_cached(&format!("SELECT p.name, p.taken, iif(h.batch IS NULL, NULL, ifnull(a.name, '已删除的相册')), {WHY}
        FROM photos p LEFT JOIN held h ON h.photo_id=p.id LEFT JOIN albums a ON a.id=h.album_id WHERE p.id=?"))?
        .query_row([id], |r| Ok(json!({
            "id": id, "name": r.get::<_, String>(0)?, "taken": r.get::<_, String>(1)?, "moved_from": r.get::<_, Option<String>>(2)?, "why": r.get::<_, String>(3)?,
            "people": people, "proposals": proposals, "accepted": accepted,
        })))?)
}

pub fn next_batch(c: &Connection) -> Result<i64> {
    let n = db::get(c, "last_batch")?.unwrap_or(0i64) + 1;
    db::set(c, "last_batch", &n)?;
    Ok(n)
}

/// 记录用户对一个（照片，相册）的决定；同意时排队等待写入
pub fn decide(c: &Connection, photo: i64, album: i64, accepted: bool, batch: i64) -> Result<()> {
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

/// 飞牛允许的相册名长度
const MAX_NAME: usize = 40;

/// 按名字找相册。没有就先占一行，等过了撤销时间、真正写入时才在飞牛创建。
fn album_named(c: &Connection, name: &str) -> Result<i64> {
    if let Some(id) = c.query_row("SELECT id FROM albums WHERE name=? AND (gone=0 OR id<0) ORDER BY id DESC LIMIT 1", [name], |r| r.get(0)).optional()? {
        return Ok(id);
    }
    // gone=1：不出现在相册列表里，也不参与识别
    Ok(c.query_row("INSERT INTO albums (id, name, gone) SELECT min(ifnull(min(id),0),0)-1, ?, 1 FROM albums RETURNING id", [name], |r| r.get(0))?)
}

/// 用户输入了角色名：这些照片加入同名相册，没有就新建。`albums` 是同时加入的已有相册。
/// 返回（批次号，生效的照片数，是否新建）；不符合条件时返回给用户看的原因。
pub fn assign(c: &Connection, photos: &[i64], albums: &[i64], name: &str) -> Result<Result<(i64, usize, bool), &'static str>> {
    let name = name.trim();
    if name.is_empty() || name.encode_utf16().count() > MAX_NAME || name.chars().any(char::is_control) {
        return Ok(Err("名字不能为空，最多 40 个字"));
    }
    let target = album_named(c, name)?;
    let mut albums = albums.to_vec();
    if !albums.contains(&target) {
        albums.push(target);
    }
    let (batch, mut count) = (next_batch(c)?, 0);
    for &p in photos {
        count += usize::from(settle(c, p, &albums, batch)?);
    }
    drop_unused(c)?;
    Ok(if count > 0 { Ok((batch, count, target < 0)) } else { Err("照片已处理，或所选相册不存在") })
}

/// 新相册建不成：其中的照片放回审核
pub fn reopen(c: &Connection, album: i64) -> Result<()> {
    let photos: Vec<i64> = c.prepare("DELETE FROM writes WHERE album_id=? RETURNING photo_id")?.query_map([album], |r| r.get(0))?.collect::<Result<_, _>>()?;
    c.execute("DELETE FROM decisions WHERE album_id=?", [album])?;
    let s = Settings::load(c)?;
    for p in photos {
        c.execute("UPDATE photos SET verdict=NULL, verdict_batch=NULL WHERE id=? AND verdict='done'", [p])?;
        derive(c, p, &s)?;
    }
    drop_unused(c)
}

/// 清理撤销后不再需要创建的相册
fn drop_unused(c: &Connection) -> Result<()> {
    c.execute("DELETE FROM albums WHERE id<0 AND NOT EXISTS (SELECT 1 FROM writes w WHERE w.album_id=albums.id)", [])?;
    Ok(())
}

/// 逐张确认：用户给出这张图的全部角色，此后不再询问。
pub fn decide_photo(c: &Connection, photo: i64, albums: &[i64]) -> Result<Option<i64>> {
    let batch = next_batch(c)?;
    Ok(settle(c, photo, albums, batch)?.then_some(batch))
}

fn settle(c: &Connection, photo: i64, albums: &[i64], batch: i64) -> Result<bool> {
    let open = exists(c, "SELECT 1 FROM photos WHERE id=? AND gone=0 AND verdict IS NULL AND tier IS NOT NULL", [photo])?;
    for a in albums {
        if !exists(c, "SELECT 1 FROM albums WHERE id=? AND (gone=0 OR id<0)", [a])? {
            return Ok(false);
        }
    }
    if !open || albums.is_empty() {
        return Ok(false);
    }
    let proposed: Vec<i64> = c.prepare_cached("SELECT album_id FROM proposals WHERE photo_id=?")?
        .query_map([photo], |r| r.get(0))?.collect::<Result<_, _>>()?;
    for a in proposed.iter().filter(|a| !albums.contains(a)) {
        decide(c, photo, *a, false, batch)?;
    }
    for a in albums {
        decide(c, photo, *a, true, batch)?;
    }
    verdict(c, photo, "done", batch)?;
    Ok(true)
}

fn verdict(c: &Connection, photo: i64, verdict: &str, batch: i64) -> Result<()> {
    c.execute("UPDATE photos SET verdict=?, verdict_batch=? WHERE id=?", params![verdict, batch, photo])?;
    derive(c, photo, &Settings::load(c)?)
}

/// 标记为忽略，不再出现在审核列表
pub fn ignore(c: &Connection, photos: &[i64]) -> Result<i64> {
    let batch = next_batch(c)?;
    for &p in photos {
        if exists(c, "SELECT 1 FROM photos WHERE id=? AND tier IS NOT NULL", [p])? {
            verdict(c, p, "ignored", batch)?;
        }
    }
    Ok(batch)
}

/// 把忽略的照片放回审核。返回其中会重新出现在审核列表里的数量（不在日期范围内的不会）。
pub fn unignore(c: &Connection, photos: &[i64]) -> Result<usize> {
    let s = Settings::load(c)?;
    let mut shown = 0;
    for &p in photos {
        if c.execute("UPDATE photos SET verdict=NULL, verdict_batch=NULL WHERE id=? AND verdict='ignored'", [p])? > 0 {
            derive(c, p, &s)?;
            shown += usize::from(exists(c, "SELECT 1 FROM photos WHERE id=? AND tier IS NOT NULL", [p])?);
        }
    }
    Ok(shown)
}

/// 可以删除的照片的文件名：必须是审核或忽略列表里的，且没有正在等待加入相册。
pub fn deletable(c: &Connection, photo: i64) -> Result<Option<String>> {
    Ok(c.query_row("SELECT name FROM photos p WHERE id=? AND gone=0 AND (tier IS NOT NULL OR verdict='ignored')
        AND NOT EXISTS (SELECT 1 FROM writes w WHERE w.photo_id=p.id AND w.state IN ('queued','writing'))", [photo], |r| r.get(0)).optional()?)
}

/// 照片进出回收站后更新本地状态；识别结果和用户的决定都保留，还原后照旧。
pub fn set_gone(c: &Connection, photo: i64, gone: bool) -> Result<()> {
    c.execute("UPDATE photos SET gone=? WHERE id=?", params![gone, photo])?;
    derive(c, photo, &Settings::load(c)?)
}

/// 撤销一次操作中尚未写入飞牛的部分。返回（已撤销照片数，已写入而无法撤销的数量）。
pub fn undo(c: &Connection, batch: i64) -> Result<(usize, usize)> {
    let photos: Vec<i64> = c.prepare("SELECT photo_id FROM decisions WHERE batch=?1 UNION SELECT id FROM photos WHERE verdict_batch=?1
            UNION SELECT photo_id FROM held WHERE batch=?1")?
        .query_map([batch], |r| r.get(0))?.collect::<Result<_, _>>()?;
    let s = Settings::load(c)?;
    let (mut undone, mut kept) = crate::duplicates::undo(c, batch)?;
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
    drop_unused(c)?;
    Ok((undone, kept))
}
