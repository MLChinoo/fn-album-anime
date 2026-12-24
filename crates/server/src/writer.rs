//! 把用户确认过的照片加入飞牛相册。
//!
//! 每批：标记 writing → 读相册（跳过已在其中的）→ 写入 → 回读核对。
//! 用户新建的角色先在 albums 里占一行，编号为负；写入时才在飞牛创建相册，然后换成真正的编号。
//! 崩溃后重启时 writing 会退回 queued；因为写前先读，重做不会重复添加。

use std::collections::HashSet;

use anyhow::Result;
use fnos::{Album, Error, Photos};
use rusqlite::{Connection, OptionalExtension, params};

use crate::db::{self, Db};
use crate::review;

const BATCH: usize = 50;
const MAX_ATTEMPTS: u32 = 3;
/// 连续失败这么多次就停止写入，等用户处理
const STOP_AFTER: u32 = 3;

#[derive(Debug)]
pub enum Step {
    /// 没有到时间的写入
    Idle,
    Wrote { album: String, count: usize },
    /// 飞牛不接受这个相册名，照片已放回审核
    Refused { album: String, why: String },
    /// 部分或全部失败，稍后重试
    Failed(String),
    /// 连续失败，已停止写入
    Stopped(String),
    Unauthorized,
}

struct Batch {
    album: i64,
    /// 还没创建的相册的名字
    create: Option<String>,
    items: Vec<(i64, i64)>, // (writes.id, photo_id)
}

/// 程序启动时调用
pub fn recover(c: &Connection) -> Result<()> {
    c.execute("UPDATE writes SET state='queued' WHERE state='writing'", [])?;
    Ok(())
}

pub fn stopped(c: &Connection) -> Result<Option<String>> {
    db::get(c, "writes_stopped")
}

/// 用户点击“重试写入”：清除停止状态，全部重新排队，并恢复成批写入
pub fn resume(c: &Connection) -> Result<()> {
    c.execute("DELETE FROM meta WHERE key IN ('writes_stopped','write_failures')", [])?;
    c.execute("UPDATE writes SET state='queued', attempts=0, updated_at=? WHERE state='failed' OR (state='queued' AND attempts>0)", [db::now()])?;
    Ok(())
}

/// 取一批到时间的写入。`delay` 秒内的仍可撤销，不取。
fn claim(c: &Connection, delay: i64) -> Result<Option<Batch>> {
    if stopped(c)?.is_some() {
        return Ok(None);
    }
    let due = db::now() - delay;
    let first: Option<(i64, u32)> = c.query_row("SELECT album_id, attempts FROM writes WHERE state='queued' AND created_at<=?
        ORDER BY attempts, id LIMIT 1", [due], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
    let Some((album, attempts)) = first else { return Ok(None) };
    // 失败过的单独重试，避免一张有问题的照片连累整批
    let limit = if attempts > 0 { 1 } else { BATCH };
    let items: Vec<(i64, i64)> = c.prepare("SELECT id, photo_id FROM writes WHERE state='queued' AND created_at<=? AND album_id=? AND attempts=?
        ORDER BY id LIMIT ?")?.query_map(params![due, album, attempts, limit as i64], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?;
    for (id, _) in &items {
        c.execute("UPDATE writes SET state='writing', updated_at=? WHERE id=?", params![db::now(), id])?;
    }
    let create = if album < 0 { Some(c.query_row("SELECT name FROM albums WHERE id=?", [album], |r| r.get(0))?) } else { None };
    Ok(Some(Batch { album, create, items }))
}

async fn members(nas: &Photos, album: i64) -> fnos::Result<HashSet<i64>> {
    Ok(nas.album_photos(album).await?.iter().map(|p| p.id).collect())
}

/// 返回相册和写入后其中的照片；飞牛拒绝新建相册时返回原因。
async fn write(nas: &Photos, batch: &Batch, photos: &[i64]) -> fnos::Result<Result<(Album, HashSet<i64>), String>> {
    let find = async || Ok::<_, Error>(nas.albums().await?.into_iter().find(|a| match &batch.create {
        Some(name) => a.album_name == *name,
        None => a.album_id == batch.album,
    }));
    let album = match (find().await?, &batch.create) {
        (Some(a), _) => a, // 包括上次已经创建、但没来得及记录的
        (None, None) => return Err(Error::Api { code: 0, msg: "相册已不存在".into() }),
        (None, Some(name)) => {
            match nas.create_album(name, photos).await {
                Err(Error::Api { msg, .. }) => return Ok(Err(msg)), // 重试也没有用
                r => r?,
            }
            find().await?.ok_or_else(|| Error::Api { code: 0, msg: format!("飞牛报告已创建相册「{name}」，但列表里没有") })?
        }
    };
    let album_id = album.album_id;
    let before = members(nas, album_id).await?;
    let missing: Vec<i64> = photos.iter().copied().filter(|p| !before.contains(p)).collect();
    if missing.is_empty() {
        return Ok(Ok((album, before)));
    }
    nas.add_to_album(&album, &missing).await?;
    let after = members(nas, album_id).await?;
    Ok(Ok((album, after)))
}

pub async fn step(db: &Db, nas: &Photos, delay: i64) -> Result<Step> {
    let Some(batch) = db.tx(move |c| claim(c, delay)).await? else { return Ok(Step::Idle) };
    let photos: Vec<i64> = batch.items.iter().map(|x| x.1).collect();
    let result = write(nas, &batch, &photos).await;
    db.tx(move |c| finish(c, &batch, result)).await
}

/// 相册已经创建：占位的编号换成真正的编号，并作为角色参与识别
fn adopt(c: &Connection, placeholder: i64, album: &Album) -> Result<()> {
    c.execute("INSERT INTO albums (id, name, photo_count, enabled) VALUES (?1,?2,?3,1) ON CONFLICT (id) DO UPDATE SET name=?2, gone=0",
        params![album.album_id, album.album_name, album.photo_count])?;
    for table in ["writes", "decisions"] {
        c.execute(&format!("UPDATE OR REPLACE {table} SET album_id=? WHERE album_id=?"), [album.album_id, placeholder])?;
    }
    c.execute("DELETE FROM albums WHERE id=?", [placeholder])?;
    Ok(())
}

fn finish(c: &Connection, batch: &Batch, result: fnos::Result<Result<(Album, HashSet<i64>), String>>) -> Result<Step> {
    let now = db::now();
    let requeue = |id: i64, error: &str, attempt: bool| c.execute(
        "UPDATE writes SET attempts=attempts+?1, state=CASE WHEN attempts+?1>=?2 THEN 'failed' ELSE 'queued' END, error=?3, updated_at=?4 WHERE id=?5",
        params![attempt, MAX_ATTEMPTS, error, now, id]);
    let error = match result {
        Err(e @ Error::Unauthorized) => {
            for (id, _) in &batch.items {
                requeue(*id, &e.to_string(), false)?;
            }
            return Ok(Step::Unauthorized);
        }
        Err(e) => {
            // 连不上 NAS 不是照片的问题，不计入照片的重试次数
            let blame = !matches!(e, Error::Network(_) | Error::Certificate);
            for (id, _) in &batch.items {
                requeue(*id, &e.to_string(), blame)?;
            }
            e.to_string()
        }
        Ok(Err(why)) => {
            review::reopen(c, batch.album)?;
            return Ok(Step::Refused { album: batch.create.clone().unwrap_or_default(), why });
        }
        Ok(Ok((album, now_in))) => {
            if batch.create.is_some() {
                adopt(c, batch.album, &album)?;
            }
            let mut done = 0;
            for (id, photo) in &batch.items {
                if now_in.contains(photo) {
                    c.execute("UPDATE writes SET state='done', error=NULL, updated_at=? WHERE id=?", [now, *id])?;
                    c.execute("INSERT OR IGNORE INTO members VALUES (?,?)", [album.album_id, *photo])?;
                    done += 1;
                } else {
                    requeue(*id, "飞牛报告成功，但回读时照片不在相册里", true)?;
                }
            }
            c.execute("UPDATE albums SET photo_count=? WHERE id=?", [now_in.len() as i64, album.album_id])?;
            if done == batch.items.len() {
                c.execute("DELETE FROM meta WHERE key='write_failures'", [])?;
                return Ok(Step::Wrote { album: album.album_name, count: done });
            }
            format!("相册「{}」有 {} 张没有写入成功", album.album_name, batch.items.len() - done)
        }
    };
    let failures = db::get(c, "write_failures")?.unwrap_or(0u32) + 1;
    db::set(c, "write_failures", &failures)?;
    if failures >= STOP_AFTER {
        db::set(c, "writes_stopped", &error)?;
        return Ok(Step::Stopped(error));
    }
    Ok(Step::Failed(error))
}
