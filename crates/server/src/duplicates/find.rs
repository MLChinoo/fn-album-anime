//! 查找：给每张照片算指纹，再与已有的照片比较。

use std::collections::HashMap;

use anyhow::{Result, bail};
use fnos::Photos;
use futures_util::{StreamExt, stream};
use recognize::similar::{self, COMPARE_VERSION, Key, Kind, Print, Region};
use rusqlite::{Connection, OptionalExtension, params};

use super::MAX_ATTEMPTS;
use crate::app::App;
use crate::settings::Settings;
use crate::suggest::in_scope;

/// 每次读取多少张来算指纹
const PRINT_BATCH: usize = 16;
/// 攒够这么多张新指纹就先比较，让用户早点看到结果
const COMPARE_AFTER: usize = 400;
const COMPARE_BATCH: usize = 50;

/// 全部指纹的筛选部分，约 400 字节一张，只在查重期间留在内存里。
#[derive(Default)]
pub struct Finder {
    index: Option<Vec<Entry>>,
}

struct Entry {
    photo: i64,
    key: Key,
    done: bool,
}

struct Todo {
    id: i64,
    uuid: String,
    url: String,
}

fn print_work(c: &Connection, s: &Settings) -> Result<Vec<Todo>> {
    Ok(c.prepare_cached(&format!("SELECT p.id, p.uuid, p.m_url FROM photos p LEFT JOIN cache.prints x ON x.photo_id=p.id AND x.uuid=p.uuid
        WHERE {} AND x.data IS NULL AND ifnull(x.attempts,0)<{MAX_ATTEMPTS} ORDER BY ifnull(x.attempts,0), p.taken DESC, p.id DESC LIMIT {PRINT_BATCH}", in_scope(s)))?
        .query_map([], |r| Ok(Todo { id: r.get(0)?, uuid: r.get(1)?, url: r.get(2)? }))?.collect::<Result<_, _>>()?)
}

/// 已有指纹、还没按现在的规则比对的照片
fn compare_work(c: &Connection, s: &Settings) -> Result<Vec<i64>> {
    Ok(c.prepare_cached(&format!("SELECT p.id FROM photos p JOIN cache.prints x ON x.photo_id=p.id AND x.uuid=p.uuid AND x.data IS NOT NULL
        LEFT JOIN dup_compared d ON d.photo_id=p.id AND d.rules>={COMPARE_VERSION} WHERE {} AND d.photo_id IS NULL ORDER BY p.taken DESC, p.id DESC", in_scope(s)))?
        .query_map([], |r| r.get(0))?.collect::<Result<_, _>>()?)
}

impl Finder {
    /// 返回是否真的释放了内容
    pub fn release(&mut self) -> bool {
        self.index.take().is_some()
    }

    /// 做一部分工作。返回 false 表示已经全部完成。
    pub async fn step(&mut self, app: &App, nas: &Photos, s: &Settings) -> Result<bool> {
        let settings = s.clone();
        let (prints, compares) = app.db.call(move |c| Ok((print_work(c, &settings)?, compare_work(c, &settings)?))).await?;
        if !compares.is_empty() && (prints.is_empty() || compares.len() >= COMPARE_AFTER) {
            app.phase("comparing");
            self.compare(app, nas, compares.into_iter().take(COMPARE_BATCH).collect()).await?;
            return Ok(true);
        }
        if prints.is_empty() {
            return Ok(false);
        }
        app.phase("fingerprints");
        self.print(app, nas, prints).await?;
        Ok(true)
    }

    async fn print(&mut self, app: &App, nas: &Photos, todo: Vec<Todo>) -> Result<()> {
        // 同时处理两张：一张在下载时，另一张在计算
        let done: Vec<(Todo, Result<Vec<u8>, String>)> = stream::iter(todo).map(async |t| {
            let bytes = match app.nas.check(nas.image(&t.url).await) {
                Ok((bytes, _)) => bytes,
                Err(e) if e.is_outage() => return Err(e),
                Err(e) => return Ok((t, Err(e.to_string()))),
            };
            let print = tokio::task::spawn_blocking(move || Print::new(&recognize::decode(&bytes)?)).await;
            let print = print.map_err(|_| "处理图片时出错".to_string()).and_then(|r| r.map_err(|e| format!("{e:#}")));
            Ok((t, print.map(|p| p.to_bytes())))
        }).buffer_unordered(2).collect::<Vec<_>>().await.into_iter().collect::<fnos::Result<_>>()?;
        if done.len() >= 10 && done.iter().all(|(_, r)| r.is_err()) {
            bail!("连续 {} 张图片都读取失败，稍后再试。最后一次：{}", done.len(), done[0].1.as_ref().unwrap_err());
        }
        let skipped = app.db.tx(move |c| {
            let mut skipped = vec![];
            for (t, r) in done {
                let (data, error) = match r { Ok(d) => (Some(d), None), Err(e) => (None, Some(e)) };
                let attempts: u32 = c.query_row("INSERT INTO cache.prints VALUES (?1,?2,?3,1) ON CONFLICT DO UPDATE
                    SET data=?3, attempts=iif(uuid=?2, attempts+1, 1), uuid=?2 RETURNING attempts", params![t.id, t.uuid, data], |r| r.get(0))?;
                if let (Some(e), true) = (error, attempts >= MAX_ATTEMPTS) {
                    skipped.push(format!("查重跳过了照片 {}：{e}", t.id));
                }
            }
            Ok(skipped)
        }).await?;
        for text in skipped {
            app.event("warn", text).await;
        }
        self.index = None;
        Ok(())
    }

    async fn compare(&mut self, app: &App, nas: &Photos, batch: Vec<i64>) -> Result<()> {
        let index = match self.index.take() {
            Some(i) => i,
            None => app.db.call(|c| Ok(c.prepare(&format!("SELECT x.photo_id, substr(x.data,1,{}), d.photo_id IS NOT NULL FROM cache.prints x
                    JOIN photos p ON p.id=x.photo_id AND p.uuid=x.uuid LEFT JOIN dup_compared d ON d.photo_id=p.id AND d.rules>={COMPARE_VERSION} WHERE x.data IS NOT NULL", Key::BYTES))?
                .query_map([], |r| Ok((r.get(0)?, r.get::<_, Vec<u8>>(1)?, r.get(2)?)))?
                .collect::<Result<Vec<(i64, Vec<u8>, bool)>, _>>()?.into_iter()
                .filter_map(|(photo, key, done)| Some(Entry { photo, key: Key::from_bytes(&key)?, done })).collect())).await?,
        };
        // 1. 指纹筛选：每张新照片只和比较过的、以及本批里排在前面的比
        let (mut index, batch, candidates) = tokio::task::spawn_blocking(move || {
            let mut index: Vec<Entry> = index;
            let at: HashMap<i64, usize> = index.iter().enumerate().map(|(i, e)| (e.photo, i)).collect();
            let mut found = vec![];
            for id in &batch {
                let Some(&i) = at.get(id) else { continue };
                found.extend(index.iter().filter(|e| e.done && e.key.may_match(&index[i].key)).map(|e| (*id, e.photo)));
                index[i].done = true;
            }
            (index, batch, found)
        }).await?;

        // 2. 用小图对齐，排除绝大多数候选
        let aligned: Vec<(i64, i64, Region)> = app.db.call(move |c| {
            let mut prints = HashMap::new();
            for id in candidates.iter().flat_map(|(a, b)| [*a, *b]) {
                if let std::collections::hash_map::Entry::Vacant(v) = prints.entry(id) {
                    let data: Vec<u8> = c.prepare_cached("SELECT data FROM cache.prints WHERE photo_id=?")?.query_row([id], |r| r.get(0))?;
                    v.insert(Print::from_bytes(&data));
                }
            }
            Ok((candidates, prints))
        }).await.map(|(candidates, prints)| tokio::task::spawn_blocking(move || {
            let mut out = vec![];
            for (a, b) in candidates {
                let (Some(Some(x)), Some(Some(y))) = (prints.get(&a), prints.get(&b)) else { continue };
                if let Some((first, r)) = similar::align(x, y)? {
                    out.push(if first { (a, b, r) } else { (b, a, r) });
                }
            }
            Ok::<_, anyhow::Error>(out)
        }))?.await??;

        // 3. 重新读取较清晰的图，逐块核对
        let mut pairs = vec![];
        for (outer, inner, region) in aligned {
            let (Some(a), Some(b)) = (load(app, nas, outer).await?, load(app, nas, inner).await?) else { continue };
            let found = tokio::task::spawn_blocking(move || similar::compare(&recognize::decode(&a)?, &recognize::decode(&b)?, region)).await?;
            if let Ok(Some(l)) = found {
                let kind = match l.kind { Kind::Same => "same", Kind::Cropped => "cropped", Kind::Different => "different" };
                pairs.push((outer.min(inner), outer.max(inner), kind, l.score, l.overlap));
            }
        }
        app.db.tx(move |c| {
            for (a, b, kind, score, overlap) in pairs {
                // 比较期间照片可能已经消失
                c.prepare_cached("INSERT OR REPLACE INTO dup_pairs SELECT x.id, y.id, ?3, ?4, ?5 FROM photos x, photos y WHERE x.id=?1 AND y.id=?2")?
                    .execute(params![a, b, kind, score, overlap])?;
            }
            for id in batch {
                c.prepare_cached("INSERT OR REPLACE INTO dup_compared SELECT id, ?2 FROM photos WHERE id=?1")?.execute(params![id, COMPARE_VERSION])?;
            }
            Ok(())
        }).await?;
        index.shrink_to_fit();
        self.index = Some(index);
        Ok(())
    }
}

/// 读取一张照片用于核对；照片自身有问题时返回 None
async fn load(app: &App, nas: &Photos, id: i64) -> Result<Option<Vec<u8>>> {
    let url: Option<String> = app.db.call(move |c| Ok(c.query_row("SELECT m_url FROM photos WHERE id=? AND gone=0", [id], |r| r.get(0)).optional()?)).await?;
    let Some(url) = url else { return Ok(None) };
    match app.nas.check(nas.image(&url).await) {
        Ok((bytes, _)) => Ok(Some(bytes)),
        Err(e) if e.is_outage() => Err(e.into()),
        Err(_) => Ok(None),
    }
}
