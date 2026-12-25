//! 数据目录的布局、启动器状态、数据库备份。

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use bundle::Version;
use serde::{Deserialize, Serialize};

/// 与 server 约定：全部状态都在这一个 SQLite 数据库里
const DB: &str = "app.db";
const DB_SIDE_FILES: [&str; 2] = ["app.db-wal", "app.db-shm"];

pub struct Paths {
    pub data: PathBuf,
    pub seed: PathBuf,
}

impl Paths {
    pub fn new(data: PathBuf, seed: PathBuf) -> Self {
        Self { data, seed }
    }
    pub fn state(&self) -> PathBuf {
        self.data.join("launcher.json")
    }
    pub fn pending(&self) -> PathBuf {
        self.data.join("pending.json")
    }
    fn versions(&self) -> PathBuf {
        self.data.join("versions")
    }
    pub fn version(&self, v: Version) -> PathBuf {
        self.versions().join(v.to_string())
    }
    fn backup(&self, name: &str) -> PathBuf {
        self.data.join("backups").join(name)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// 镜像自带的程序
    Seed,
    /// 应用内更新下载的版本
    Data(Version),
}

/// server 写入 `pending.json`，然后以 EXIT_UPDATE 退出
#[derive(Deserialize)]
pub struct Pending {
    pub version: Version,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Trial {
    pub version: Version,
    pub backup: String,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Failure {
    pub version: Version,
    pub reason: String,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    /// None 表示使用镜像自带版本
    pub current: Option<Version>,
    /// 上一个版本，current 的文件损坏时改用它
    pub previous: Option<Version>,
    pub seed_seen: Option<Version>,
    pub trial: Option<Trial>,
    /// 最近一次更新失败的原因，由 server 显示给用户
    pub failure: Option<Failure>,
}

impl State {
    pub fn load(path: &Path) -> Self {
        fs::read(path).ok().and_then(|raw| serde_json::from_slice(&raw).ok()).unwrap_or_default()
    }
}

/// 只在 server 停止时调用，直接复制文件是安全的。
pub fn backup_db(paths: &Paths, name: &str) -> Result<()> {
    let (tmp, dir) = (paths.backup("incomplete"), paths.backup(name));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp).context("无法创建备份目录")?;
    for f in [DB].iter().chain(&DB_SIDE_FILES) {
        let from = paths.data.join(f);
        if from.exists() {
            fs::copy(&from, tmp.join(f)).context("备份数据库失败")?;
            fs::File::open(tmp.join(f))?.sync_all()?;
        }
    }
    let _ = fs::remove_dir_all(&dir);
    fs::rename(&tmp, &dir)?;
    Ok(())
}

pub fn restore_db(paths: &Paths, name: &str) -> Result<()> {
    let dir = paths.backup(name);
    anyhow::ensure!(dir.is_dir(), "找不到数据库备份 {}", dir.display());
    // 旧的 WAL 不能套用到恢复后的数据库上，所以先删
    for f in DB_SIDE_FILES.iter().chain(&[DB]) {
        let (from, to) = (dir.join(f), paths.data.join(f));
        let _ = fs::remove_file(&to);
        if from.exists() {
            fs::copy(&from, &to).context("恢复数据库失败")?;
            fs::File::open(&to)?.sync_all()?;
        }
    }
    Ok(())
}

pub fn remove_other_versions(paths: &Paths, keep: &[Version]) {
    for entry in fs::read_dir(paths.versions()).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.parse::<Version>().is_ok_and(|v| !keep.contains(&v)) {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}
