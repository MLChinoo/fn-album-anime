//! 扫描：把飞牛的相册和图库同步到本地数据库，记下每张照片的时间、格式和所在相册。只读，不改动飞牛。

use std::collections::HashSet;

use anyhow::Result;
use fnos::{Album, Photo, Photos};
use rusqlite::{Connection, OptionalExtension, params};

use crate::db::{self, Db};

/// 相机格式：基本都是实拍照片
pub const CAMERA_KINDS: &str = "'heic','heif','cr2','cr3','dng','nef','arw','raf','rw2','orf'";

pub struct Snapshot {
    pub albums: Vec<Album>,
    pub members: Vec<(i64, i64)>,
    pub photos: Vec<Photo>,
}

/// 任何一步失败都整体放弃，避免把没读到的当成已删除。
pub async fn fetch(nas: &Photos) -> fnos::Result<Snapshot> {
    let albums = nas.albums().await?;
    let mut members = Vec::new();
    for a in &albums {
        members.extend(nas.album_photos(a.album_id).await?.into_iter().map(|photo| (a.album_id, photo)));
    }
    Ok(Snapshot { photos: nas.gallery().await?, albums, members })
}

#[derive(Debug, Default, PartialEq)]
pub struct Changes {
    pub added: usize,
    pub removed: usize,
}

pub async fn store(db: &Db, snapshot: Snapshot) -> Result<Changes> {
    db.tx(move |c| apply(c, &snapshot)).await
}

/// 记下飞牛里的相册封面。地址里有照片的编号和 uuid，由此找到图库里的那一张
pub fn put_cover(c: &Connection, a: &Album) -> Result<()> {
    let id = a.poster_url.split('/').find_map(|part| part.parse::<i64>().ok());
    let photo: Option<i64> = c.prepare_cached("SELECT id FROM photos WHERE id=? AND uuid<>'' AND instr(?, uuid)")?
        .query_row(params![id, a.poster_url], |r| r.get(0)).optional()?;
    c.prepare_cached("INSERT OR REPLACE INTO album_covers VALUES (?,?,?)")?.execute(params![a.album_id, a.poster_url, photo])?;
    Ok(())
}

fn apply(c: &Connection, s: &Snapshot) -> Result<Changes> {
    c.execute("UPDATE albums SET gone=1", [])?;
    let mut put = c.prepare("INSERT INTO albums (id, name, photo_count) VALUES (?1,?2,?3)
        ON CONFLICT (id) DO UPDATE SET name=?2, photo_count=?3, gone=0")?;
    for a in &s.albums {
        put.execute(params![a.album_id, a.album_name, a.photo_count])?;
    }

    let existed: HashSet<i64> = c.prepare("SELECT id FROM photos WHERE gone=0")?
        .query_map([], |r| r.get(0))?.collect::<Result<_, _>>()?;
    // 同一 id 换了 uuid，说明飞牛重建过图库，旧的识别结果作废
    let mut stale = c.prepare("DELETE FROM photos WHERE id=? AND uuid<>?")?;
    let mut put = c.prepare("INSERT INTO photos (id, uuid, name, kind, taken, m_url, s_url) VALUES (?1,?2,?3,?4,?5,?6,?7)
        ON CONFLICT (id) DO UPDATE SET name=?3, kind=?4, taken=?5, m_url=iif(?6='', m_url, ?6), s_url=iif(?7='', s_url, ?7), gone=0")?;
    let mut info = c.prepare("INSERT OR REPLACE INTO photo_info VALUES (?,?,?,?,?)")?;
    let (mut seen, mut added) = (HashSet::new(), 0);
    for p in s.photos.iter().filter(|p| p.category != "video") {
        // 刚上传的可能还没有缩略图：先记下来，有了再识别
        let m = p.medium_url().unwrap_or_default();
        if stale.execute(params![p.id, p.uuid])? > 0 {
            c.execute("DELETE FROM decisions WHERE photo_id=?", [p.id])?;
            c.execute("DELETE FROM writes WHERE photo_id=?", [p.id])?;
        }
        put.execute(params![p.id, p.uuid, p.file_name, p.file_type.to_lowercase(), p.date_time, m, p.small_url().unwrap_or(m)])?;
        info.execute([p.id, p.width, p.height, p.file_size, i64::from(p.is_live != 0)])?;
        seen.insert(p.id);
        added += usize::from(!existed.contains(&p.id));
    }
    let mut remove = c.prepare("UPDATE photos SET gone=1 WHERE id=?")?;
    let mut removed = 0;
    for id in existed.difference(&seen) {
        removed += remove.execute([id])?;
    }

    for a in &s.albums {
        put_cover(c, a)?;
    }

    c.execute("DELETE FROM members", [])?;
    let mut put = c.prepare("INSERT OR IGNORE INTO members VALUES (?,?)")?;
    for m in &s.members {
        put.execute(*m)?;
    }
    // 加入过相册，后来又被移出、或相册被删了：重新审核，不再建议原来的角色
    let loose = "NOT EXISTS (SELECT 1 FROM members m WHERE m.photo_id=p.id)
        AND NOT EXISTS (SELECT 1 FROM writes w WHERE w.photo_id=p.id AND w.state<>'done')";
    c.execute(&format!("UPDATE decisions SET accepted=0 WHERE accepted=1 AND photo_id IN (SELECT p.id FROM photos p WHERE p.gone=0 AND {loose})"), [])?;
    c.execute(&format!("UPDATE photos AS p SET verdict=NULL, verdict_batch=NULL WHERE p.verdict='done' AND p.gone=0 AND {loose}"), [])?;
    db::set(c, "last_sync", &db::now())?;
    Ok(Changes { added, removed })
}
