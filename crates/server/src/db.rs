//! 全部状态都在一个 SQLite 数据库里（文件名 app.db 与启动器约定，更新前由它备份）。

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, ensure};
use recognize::similar::PRINT_VERSION;
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;
use serde::de::DeserializeOwned;

/// 改动表结构时加一，并在 [`migrate`] 里补上升级步骤。
pub use bundle::SCHEMA;

const SCHEMA_V1: &str = "
CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL) WITHOUT ROWID;
CREATE TABLE logins (token_hash TEXT PRIMARY KEY, expires_at INTEGER NOT NULL) WITHOUT ROWID;
CREATE TABLE events (id INTEGER PRIMARY KEY, at INTEGER NOT NULL, level TEXT NOT NULL, message TEXT NOT NULL);

CREATE TABLE albums (
  id INTEGER PRIMARY KEY, name TEXT NOT NULL,
  photo_count INTEGER NOT NULL DEFAULT 0,
  enabled INTEGER NOT NULL DEFAULT 0,          -- 作为角色参与识别
  gone INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE photos (
  id INTEGER PRIMARY KEY, uuid TEXT NOT NULL,
  name TEXT NOT NULL, kind TEXT NOT NULL, taken TEXT NOT NULL,
  m_url TEXT NOT NULL, s_url TEXT NOT NULL,
  gone INTEGER NOT NULL DEFAULT 0,
  scan TEXT NOT NULL DEFAULT 'pending' CHECK (scan IN ('pending','done','failed')),
  attempts INTEGER NOT NULL DEFAULT 0,
  anime REAL,
  people INTEGER NOT NULL DEFAULT 0,           -- 达到最小面积的人物数
  verdict TEXT CHECK (verdict IN ('done','ignored','unknown')),
  verdict_batch INTEGER,
  tier TEXT CHECK (tier IN ('high','maybe','unknown'))  -- 待审核的分档；NULL 表示不需要审核
);
CREATE INDEX photos_scan ON photos (scan, taken);
CREATE INDEX photos_tier ON photos (tier, taken) WHERE tier IS NOT NULL;
CREATE TABLE members (
  album_id INTEGER NOT NULL, photo_id INTEGER NOT NULL, PRIMARY KEY (album_id, photo_id)
) WITHOUT ROWID;
CREATE INDEX members_photo ON members (photo_id);
CREATE TABLE people (
  id INTEGER PRIMARY KEY, photo_id INTEGER NOT NULL REFERENCES photos ON DELETE CASCADE,
  bbox TEXT NOT NULL, area REAL NOT NULL, score REAL NOT NULL, feature BLOB NOT NULL
);
CREATE INDEX people_photo ON people (photo_id);

-- 每个人物最接近的几个相册
CREATE TABLE candidates (
  person_id INTEGER NOT NULL REFERENCES people ON DELETE CASCADE,
  album_id INTEGER NOT NULL, distance REAL NOT NULL, PRIMARY KEY (person_id, album_id)
) WITHOUT ROWID;
-- 等待用户决定的（照片，相册）；由 candidates 和 decisions 推导
CREATE TABLE proposals (
  photo_id INTEGER NOT NULL REFERENCES photos ON DELETE CASCADE,
  album_id INTEGER NOT NULL, distance REAL NOT NULL, PRIMARY KEY (photo_id, album_id)
) WITHOUT ROWID;
CREATE INDEX proposals_album ON proposals (album_id);
CREATE TABLE decisions (
  photo_id INTEGER NOT NULL, album_id INTEGER NOT NULL,
  accepted INTEGER NOT NULL, batch INTEGER NOT NULL, PRIMARY KEY (photo_id, album_id)
) WITHOUT ROWID;
CREATE INDEX decisions_batch ON decisions (batch);
-- 只有用户确认才会产生记录
CREATE TABLE writes (
  id INTEGER PRIMARY KEY, photo_id INTEGER NOT NULL, album_id INTEGER NOT NULL, batch INTEGER NOT NULL,
  state TEXT NOT NULL DEFAULT 'queued' CHECK (state IN ('queued','writing','done','failed')),
  attempts INTEGER NOT NULL DEFAULT 0, error TEXT,
  created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL,
  UNIQUE (photo_id, album_id)
);
CREATE INDEX writes_state ON writes (state);
";

/// 后来加的、旧版程序会直接忽略的表。不提高 SCHEMA，这样新版文件损坏、启动器退到上一个版本时仍能打开。
const EXTRA: &str = "
-- 用户从高把握移到待确认的照片，以及当时所在的角色
CREATE TABLE IF NOT EXISTS held (
  photo_id INTEGER PRIMARY KEY REFERENCES photos ON DELETE CASCADE,
  album_id INTEGER NOT NULL, batch INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS held_batch ON held (batch);

-- 原图的宽、高和字节数，0 表示不知道；live 表示动态照片
CREATE TABLE IF NOT EXISTS photo_info (
  photo_id INTEGER PRIMARY KEY REFERENCES photos ON DELETE CASCADE,
  width INTEGER NOT NULL, height INTEGER NOT NULL, size INTEGER NOT NULL, live INTEGER NOT NULL
);
-- 查重：相似的两张照片，a < b
CREATE TABLE IF NOT EXISTS dup_pairs (
  a INTEGER NOT NULL REFERENCES photos ON DELETE CASCADE,
  b INTEGER NOT NULL REFERENCES photos ON DELETE CASCADE,
  kind TEXT NOT NULL, score REAL NOT NULL, overlap REAL NOT NULL, PRIMARY KEY (a, b)
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS dup_pairs_b ON dup_pairs (b);
-- 已经和其余照片比对过的照片。rules 是当时的比对规则，规则变了要重新比对。
-- 0.2.4 及以前记在 dup_done 表里，不删，退回旧版本时还要用
CREATE TABLE IF NOT EXISTS dup_compared (
  photo_id INTEGER PRIMARY KEY REFERENCES photos ON DELETE CASCADE, rules INTEGER NOT NULL
);
-- 用户看过并决定都保留的配对，不再提示
CREATE TABLE IF NOT EXISTS dup_dismissed (
  a INTEGER NOT NULL REFERENCES photos ON DELETE CASCADE,
  b INTEGER NOT NULL REFERENCES photos ON DELETE CASCADE,
  batch INTEGER NOT NULL, PRIMARY KEY (a, b)
) WITHOUT ROWID;
-- 用户确认要移到回收站的照片。keep 是同组保留的照片（JSON 数组，最好的在前）
CREATE TABLE IF NOT EXISTS removals (
  photo_id INTEGER PRIMARY KEY REFERENCES photos ON DELETE CASCADE,
  keep TEXT NOT NULL, inherit INTEGER NOT NULL, batch INTEGER NOT NULL,
  state TEXT NOT NULL DEFAULT 'queued' CHECK (state IN ('queued','working','done','failed','canceled')),
  attempts INTEGER NOT NULL DEFAULT 0, error TEXT,
  created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS removals_state ON removals (state);
-- 飞牛里的相册封面：图片地址，以及它是图库里的哪张照片。不是图库里的照片（例如视频）时为 NULL
CREATE TABLE IF NOT EXISTS album_covers (
  album_id INTEGER PRIMARY KEY, url TEXT NOT NULL, photo_id INTEGER
);
";

/// 图片指纹随时可以重算，单独放一个文件，不进备份。
const CACHE: &str = "
CREATE TABLE cache.prints (
  photo_id INTEGER PRIMARY KEY, uuid TEXT NOT NULL,
  data BLOB,                                   -- NULL 表示还没成功
  attempts INTEGER NOT NULL DEFAULT 0
);
";

#[derive(Clone)]
pub struct Db(Arc<Mutex<Connection>>);

pub fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs() as i64
}

impl Db {
    pub fn open(path: &Path) -> Result<Self> {
        let mut c = Connection::open(path).context("无法打开数据库")?;
        c.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL; PRAGMA foreign_keys=ON; PRAGMA cache_size=-8000;")?;
        c.busy_timeout(std::time::Duration::from_secs(5))?;
        migrate(&mut c)?;
        let cache = path.with_file_name("prints.db");
        if attach_cache(&c, &cache.to_string_lossy()).is_err() {
            // 文件损坏：删掉重算
            let _ = c.execute_batch("DETACH cache");
            for suffix in ["", "-wal", "-shm"] {
                let _ = std::fs::remove_file(format!("{}{suffix}", cache.display()));
            }
            attach_cache(&c, &cache.to_string_lossy()).context("无法打开指纹数据库")?;
        }
        Ok(Self(Arc::new(Mutex::new(c))))
    }

    /// 在阻塞线程里执行，避免拖住网页请求。
    pub async fn call<T: Send + 'static>(&self, f: impl FnOnce(&mut Connection) -> Result<T> + Send + 'static) -> Result<T> {
        let db = self.0.clone();
        tokio::task::spawn_blocking(move || f(&mut db.lock().unwrap_or_else(|e| e.into_inner()))).await?
    }

    pub async fn tx<T: Send + 'static>(&self, f: impl FnOnce(&Connection) -> Result<T> + Send + 'static) -> Result<T> {
        self.call(move |c| {
            let tx = c.transaction()?;
            let out = f(&tx)?;
            tx.commit()?;
            Ok(out)
        }).await
    }

    /// 放掉缓存的数据（最多约 10 MB），以后用到再读。
    pub async fn shrink(&self) {
        let _ = self.call(|c| Ok(c.execute_batch("PRAGMA shrink_memory")?)).await;
    }

    /// 把 WAL 合并回主文件，退出前调用。
    pub async fn close(&self) {
        let _ = self.call(|c| Ok(c.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)")?)).await;
    }
}

fn migrate(c: &mut Connection) -> Result<()> {
    let found: u32 = c.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    ensure!(found <= SCHEMA, "数据库来自更新的版本（{found}），当前程序只支持到 {SCHEMA}");
    let tx = c.transaction()?;
    if found < 1 {
        tx.execute_batch(SCHEMA_V1)?;
    }
    tx.execute_batch(EXTRA)?;
    tx.pragma_update(None, "user_version", SCHEMA)?;
    tx.commit()?;
    Ok(())
}

fn attach_cache(c: &Connection, path: &str) -> Result<()> {
    c.execute("ATTACH ? AS cache", [path])?;
    c.execute_batch("PRAGMA cache.journal_mode=WAL; PRAGMA cache.synchronous=NORMAL;")?;
    let found: u32 = c.query_row("PRAGMA cache.user_version", [], |r| r.get(0))?;
    if found != PRINT_VERSION {
        // 新文件，或指纹算法变了：以前的比较结果也作废，用户的决定保留
        c.execute_batch("DROP TABLE IF EXISTS cache.prints; DELETE FROM dup_compared; DELETE FROM dup_pairs;")?;
        c.execute_batch(CACHE)?;
        c.pragma_update(Some("cache"), "user_version", PRINT_VERSION)?;
    }
    c.query_row("SELECT count(*) FROM (SELECT 1 FROM cache.prints LIMIT 1)", [], |_| Ok(()))?;
    Ok(())
}

pub fn get<T: DeserializeOwned>(c: &Connection, key: &str) -> Result<Option<T>> {
    let raw: Option<String> = c.query_row("SELECT value FROM meta WHERE key=?", [key], |r| r.get(0)).optional()?;
    raw.map(|r| serde_json::from_str(&r).with_context(|| format!("设置 {key} 已损坏"))).transpose()
}

pub fn set<T: Serialize>(c: &Connection, key: &str, value: &T) -> Result<()> {
    c.execute("INSERT OR REPLACE INTO meta VALUES (?, ?)", params![key, serde_json::to_string(value)?])?;
    Ok(())
}

pub fn feature_blob(v: &[f32]) -> Vec<u8> {
    v.iter().flat_map(|x| x.to_le_bytes()).collect()
}

pub fn feature_from(blob: &[u8]) -> Vec<f32> {
    blob.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect()
}

#[cfg(test)]
pub fn memory() -> Connection {
    let mut c = Connection::open_in_memory().unwrap();
    c.execute_batch("PRAGMA foreign_keys=ON").unwrap();
    migrate(&mut c).unwrap();
    attach_cache(&c, ":memory:").unwrap();
    c
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_newer_database() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("app.db");
        Db::open(&path).unwrap();
        Db::open(&path).unwrap(); // 重复打开不会重建表
        Connection::open(&path).unwrap().pragma_update(None, "user_version", SCHEMA + 1).unwrap();
        assert!(Db::open(&path).is_err());
    }
}
