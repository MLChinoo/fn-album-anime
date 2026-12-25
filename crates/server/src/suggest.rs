//! 参考库、相似度排序，以及由此推导出的待审核列表。
//!
//! 人物 → `candidates`（最接近的几个相册）→ `proposals`（等用户决定的相册）+ `photos.tier`。
//! 后两步只依赖数据库内容，随时可以重算，不需要重新识别图片。

use std::collections::HashMap;

use anyhow::Result;
use recognize::{Analysis, FEATURE_LEN, Reference, rank};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::db::{self, Db};
use crate::settings::Settings;
use crate::sync::CAMERA_KINDS;

const CANDIDATES: usize = 5;
/// 为凑够参考图，每个相册最多识别目标数量的几倍（合照多的相册很难凑够）
const EXAMINE: u32 = 3;
/// 固定的伪随机顺序：抽样分散，重复运行结果一致
const SHUFFLE: &str = "(p.id * 2654435761) % 4294967296";

/// 没被用户自己归类过。由本程序写入的相册不算，否则多人图确认一个角色后，其余建议会丢失。
pub const UNSORTED: &str = "p.gone=0 AND NOT EXISTS (SELECT 1 FROM members m WHERE m.photo_id=p.id
    AND NOT EXISTS (SELECT 1 FROM writes w WHERE w.photo_id=p.id AND w.album_id=m.album_id))";

/// 相册里的照片。CROSS JOIN 固定为“先相册后照片”的顺序，否则 SQLite 会为每个相册扫描全部照片
pub const IN_ALBUM: &str = "members m CROSS JOIN photos p ON p.id=m.photo_id";

fn kind_filter(s: &Settings) -> String {
    if s.skip_camera { format!("p.kind NOT IN ({CAMERA_KINDS})") } else { "1".into() }
}

/// 照片日期在用户设定的范围内。日期保存前已校验格式。
fn in_range(s: &Settings) -> String {
    let limit = |op: &str, day: &Option<String>| day.as_ref().map_or(String::new(), |d| format!(" AND substr(p.taken,1,10){op}'{}'", d.replace('-', ":")));
    format!("1{}{}", limit(">=", &s.since), limit("<=", &s.until))
}

/// 用户设定的扫描范围（日期、是否跳过相机照片）内的照片，包括已归类的；查重用
pub fn in_scope(s: &Settings) -> String {
    format!("p.gone=0 AND p.m_url<>'' AND {} AND {}", kind_filter(s), in_range(s))
}

/// 需要用户决定的照片：范围内、没归类、已有识别结果。读不出来的也算，哪怕什么都没认出来也要列出，不能悄悄漏掉
fn eligible(s: &Settings) -> String {
    format!("(p.scan<>'pending' OR p.m_url='') AND p.verdict IS NULL AND {} AND {} AND {UNSORTED}", kind_filter(s), in_range(s))
}

/// 日期范围内的照片扫描和识别到了哪里
#[derive(Serialize)]
pub struct Progress {
    /// 总数，不含按设置跳过的相机照片
    pub total: i64,
    pub skipped: i64,
    /// 需要识别的照片里，已经识别过的（包括识别不了的）和还没识别的。用户自己归类的不需要识别，都不算
    pub recognised: i64,
    pub pending: i64,
    /// 总数里的每张照片只算在下面一处。已归类：在相册里，包括用户自己归类的
    pub sorted: i64,
    /// 用户确认了，还没写入
    pub writing: i64,
    pub ignored: i64,
    /// 等用户决定，和审核页一致。多人图加入一个相册后，可能还有别的角色要决定，也算在这里
    pub review: i64,
    /// 扫描到了，等着识别
    pub new: i64,
}

pub fn progress(c: &Connection, s: &Settings) -> Result<Progress> {
    let mut q = c.prepare(&format!("SELECT CASE WHEN NOT ({}) THEN 'skipped' WHEN p.tier IS NOT NULL THEN 'review'
            WHEN NOT ({UNSORTED}) THEN 'own' WHEN p.verdict='ignored' THEN 'ignored'
            WHEN EXISTS (SELECT 1 FROM members m WHERE m.photo_id=p.id) THEN 'added'
            WHEN EXISTS (SELECT 1 FROM writes w WHERE w.photo_id=p.id AND w.state<>'done') THEN 'writing' ELSE 'new' END,
        count(*), sum(p.scan='pending' AND p.m_url<>'')
        FROM photos p WHERE p.gone=0 AND {} GROUP BY 1", kind_filter(s), in_range(s)))?;
    let found: HashMap<String, (i64, i64)> = q.query_map([], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?))))?.collect::<Result<_, _>>()?;
    let count = |place: &str| found.get(place).map_or(0, |f| f.0);
    let (own, added, writing, ignored, review, new) = (count("own"), count("added"), count("writing"), count("ignored"), count("review"), count("new"));
    let needed = added + writing + ignored + review + new;
    let pending = found.iter().filter(|(place, _)| !["own", "skipped"].contains(&place.as_str())).map(|(_, f)| f.1).sum();
    Ok(Progress { total: own + needed, skipped: count("skipped"), recognised: needed - pending, pending, sorted: own + added, writing, ignored, review, new })
}

fn ids(c: &Connection, sql: &str, p: impl rusqlite::Params) -> Result<Vec<i64>> {
    Ok(c.prepare_cached(sql)?.query_map(p, |r| r.get(0))?.collect::<Result<_, _>>()?)
}

fn enabled_albums(c: &Connection) -> Result<Vec<i64>> {
    ids(c, "SELECT id FROM albums WHERE enabled=1 AND gone=0 ORDER BY id", [])
}

/// 接下来需要识别、用作参考的照片。
pub fn reference_work(c: &Connection, s: &Settings) -> Result<Vec<i64>> {
    let mut out = vec![];
    for album in enabled_albums(c)? {
        let (examined, good): (u32, u32) = c.prepare_cached(&format!("SELECT count(*), ifnull(sum(p.anime>=0.5 AND p.people=1),0)
            FROM {IN_ALBUM} WHERE m.album_id=? AND p.gone=0 AND p.scan<>'pending'"))?
            .query_row([album], |r| Ok((r.get(0)?, r.get(1)?)))?;
        let want = s.references.saturating_sub(good).min((s.references * EXAMINE).saturating_sub(examined));
        out.extend(ids(c, &format!("SELECT p.id FROM {IN_ALBUM}
            WHERE m.album_id=? AND p.gone=0 AND p.scan='pending' AND p.m_url<>'' AND {} ORDER BY p.attempts, {SHUFFLE} LIMIT ?", kind_filter(s)),
            [album, want.into()])?);
    }
    Ok(out)
}

pub fn next_unsorted(c: &Connection, s: &Settings) -> Result<Option<i64>> {
    Ok(ids(c, &format!("SELECT p.id FROM photos p WHERE p.scan='pending' AND p.m_url<>'' AND {} AND {} AND {UNSORTED}
        ORDER BY p.attempts, p.taken DESC LIMIT 1", kind_filter(s), in_range(s)), [])?.pop())
}

pub fn store_analysis(c: &Connection, photo: i64, a: &Analysis, s: &Settings) -> Result<()> {
    c.execute("DELETE FROM people WHERE photo_id=?", [photo])?;
    for p in &a.people {
        c.execute("INSERT INTO people (photo_id, bbox, area, score, feature) VALUES (?,?,?,?,?)",
            params![photo, serde_json::to_string(&p.bbox)?, p.area, p.score, db::feature_blob(&p.feature)])?;
    }
    let people = a.people.iter().filter(|p| p.area >= s.min_area).count() as i64;
    c.execute("UPDATE photos SET scan='done', anime=?, people=? WHERE id=?", params![a.anime, people, photo])?;
    Ok(())
}

/// 全部参考特征。只在识别期间留在内存里（约 3 KB 一张）。
#[derive(Default)]
pub struct References {
    albums: Vec<i64>,
    features: Vec<f32>,
    /// 内容标识，用于判断是否需要全部重新排序
    pub key: String,
}

impl References {
    pub fn load(c: &Connection, s: &Settings) -> Result<Self> {
        let mut me = Self::default();
        let mut hash = Sha256::new();
        hash.update(s.min_area.to_le_bytes());
        // 只用单人图；同时属于多个角色相册的，说不清画的是谁，不用
        let base = format!("SELECT pe.id, pe.feature FROM {IN_ALBUM}
            CROSS JOIN people pe ON pe.photo_id=p.id AND pe.area>=?2
            LEFT JOIN writes w ON w.photo_id=p.id AND w.album_id=m.album_id
            WHERE m.album_id=?1 AND p.gone=0 AND p.scan='done' AND p.anime>=0.5 AND p.people=1
            AND (SELECT count(*) FROM members x JOIN albums a ON a.id=x.album_id AND a.enabled=1 WHERE x.photo_id=p.id)=1");
        for album in enabled_albums(c)? {
            for part in [format!("{base} AND w.id IS NULL ORDER BY {SHUFFLE} LIMIT ?3"),
                         format!("{base} AND w.id IS NOT NULL ORDER BY w.updated_at DESC, w.id DESC LIMIT ?3")] {
                let mut q = c.prepare_cached(&part)?;
                let mut rows = q.query(params![album, s.min_area, s.references])?;
                while let Some(r) = rows.next()? {
                    let feature = db::feature_from(r.get_ref(1)?.as_blob()?);
                    if feature.len() == FEATURE_LEN {
                        hash.update(album.to_le_bytes());
                        hash.update(r.get::<_, i64>(0)?.to_le_bytes());
                        me.albums.push(album);
                        me.features.extend(feature);
                    }
                }
            }
        }
        me.key = bundle::hex(&hash.finalize());
        Ok(me)
    }

    fn rank(&self, query: &[f32]) -> Vec<(i64, f32)> {
        let refs: Vec<_> = self.albums.iter().zip(self.features.chunks_exact(FEATURE_LEN))
            .map(|(&album, feature)| Reference { album, feature }).collect();
        let mut out = rank(query, &refs);
        out.truncate(CANDIDATES);
        out
    }
}

/// 重算一批照片的候选相册。计算时不占用数据库。
pub async fn rank_photos(db: &Db, refs: std::sync::Arc<References>, photos: Vec<i64>) -> Result<()> {
    let people = db.call(move |c| {
        let mut out = vec![];
        for id in photos {
            let mut q = c.prepare_cached("SELECT id, feature FROM people WHERE photo_id=?")?;
            for row in q.query_map([id], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Vec<u8>>(1)?)))? {
                out.push(row?);
            }
        }
        Ok(out)
    }).await?;
    let ranked = tokio::task::spawn_blocking(move || people.into_iter()
        .map(|(id, f)| (id, db::feature_from(&f))).filter(|(_, f)| f.len() == FEATURE_LEN)
        .map(|(id, f)| (id, refs.rank(&f))).collect::<Vec<_>>()).await?;
    db.tx(move |c| {
        let mut clear = c.prepare_cached("DELETE FROM candidates WHERE person_id=?")?;
        // 计算期间照片可能已被删除，所以用 SELECT 限定人物仍存在
        let mut put = c.prepare_cached("INSERT INTO candidates SELECT id, ?2, ?3 FROM people WHERE id=?1")?;
        for (person, list) in &ranked {
            clear.execute([person])?;
            for (album, distance) in list {
                put.execute(params![person, album, distance])?;
            }
        }
        Ok(())
    }).await
}

/// 参考库变化后，重排所有未归类照片。
pub async fn rank_all(db: &Db, refs: std::sync::Arc<References>) -> Result<()> {
    let todo = db.call(|c| ids(c, &format!("SELECT p.id FROM photos p WHERE p.scan='done' AND {UNSORTED}"), [])).await?;
    for chunk in todo.chunks(200) {
        rank_photos(db, refs.clone(), chunk.to_vec()).await?;
    }
    let key = refs.key.clone();
    db.tx(move |c| {
        derive_all(c, &Settings::load(c)?)?; // 计算期间用户可能改了设置
        db::set(c, "refs_key", &key)
    }).await
}

pub fn derive_all(c: &Connection, s: &Settings) -> Result<()> {
    c.execute("UPDATE photos SET people=(SELECT count(*) FROM people WHERE photo_id=photos.id AND area>=?1) WHERE scan='done'", [s.min_area])?;
    c.execute("DELETE FROM proposals", [])?;
    c.execute("UPDATE photos SET tier=NULL WHERE tier IS NOT NULL", [])?;
    for id in ids(c, &format!("SELECT p.id FROM photos p WHERE {}", eligible(s)), [])? {
        derive(c, id, s)?;
    }
    Ok(())
}

/// 根据候选和用户已有的决定，更新一张照片的待审核状态。
pub fn derive(c: &Connection, photo: i64, s: &Settings) -> Result<()> {
    c.prepare_cached("DELETE FROM proposals WHERE photo_id=?")?.execute([photo])?;
    let anime: Option<bool> = c.prepare_cached(&format!("SELECT ifnull(p.anime>=0.5, 0) FROM photos p WHERE p.id=? AND {}", eligible(s)))?
        .query_row([photo], |r| r.get(0)).optional()?;
    let mut tier = None;
    if let Some(anime) = anime {
        let decided: HashMap<i64, bool> = c.prepare_cached("SELECT album_id, accepted FROM decisions WHERE photo_id=?")?
            .query_map([photo], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?;
        let mut q = c.prepare_cached("SELECT pe.id, k.album_id, k.distance, a.photo_count FROM people pe
            JOIN candidates k ON k.person_id=pe.id JOIN albums a ON a.id=k.album_id AND a.enabled=1 AND a.gone=0
            WHERE pe.photo_id=? AND pe.area>=? AND k.distance<=? ORDER BY pe.id, k.distance")?;
        let rows: Vec<(i64, i64, f32, u32)> = q.query_map(params![photo, s.min_area, s.maybe],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?.collect::<Result<_, _>>()?;
        let (mut settled, mut all_high, mut any) = (None, anime, false); // 可能是实拍的不进高把握，免得被整组加入;
        for (person, album, distance, photos) in rows {
            if settled == Some(person) {
                continue; // 每个人物只建议最接近的一个角色
            }
            match decided.get(&album) {
                Some(false) => continue, // 用户否定过，看下一个候选
                Some(true) => {}
                None => {
                    c.prepare_cached("INSERT INTO proposals VALUES (?1,?2,?3)
                        ON CONFLICT DO UPDATE SET distance=min(distance, ?3)")?.execute(params![photo, album, distance])?;
                    any = true;
                    all_high &= distance <= s.high && photos >= s.small_album;
                }
            }
            settled = Some(person);
        }
        tier = match (any, all_high) {
            (true, true) => Some("high"),
            (true, false) => Some("maybe"),
            // 已确认过角色，剩下的认不出也不再打扰
            (false, _) if decided.values().any(|&accepted| accepted) => None,
            (false, _) => Some("unknown"),
        };
        // 用户要求单独看的，一直留在待确认，直到处理完
        if c.prepare_cached("SELECT 1 FROM held WHERE photo_id=?")?.exists([photo])? {
            tier = Some("maybe");
        }
    }
    c.prepare_cached("UPDATE photos SET tier=? WHERE id=?")?.execute(params![tier, photo])?;
    Ok(())
}
