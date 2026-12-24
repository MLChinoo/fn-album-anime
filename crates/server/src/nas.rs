//! 当前的飞牛连接。令牌只存在 session.json（0600），不进数据库，因此也不会进备份。

use std::fs;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::RwLock;

use anyhow::Result;
use fnos::{Endpoint, Photos, Session};
use serde::Serialize;

pub struct Nas {
    path: PathBuf,
    state: RwLock<Option<Link>>,
}

struct Link {
    endpoint: Endpoint,
    photos: Photos,
    expired: bool,
}

fn save(path: &Path, session: &Session) -> Result<()> {
    let tmp = path.with_extension("tmp");
    let _ = fs::remove_file(&tmp); // 保证用 0600 新建
    let mut f = fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)?;
    f.write_all(&serde_json::to_vec(session)?)?;
    f.sync_all()?;
    Ok(fs::rename(&tmp, path)?)
}

/// 续期得到的新令牌立即存盘，重启后仍可用
fn link(path: &Path, session: Session) -> fnos::Result<Link> {
    let (endpoint, path) = (session.endpoint.clone(), path.to_owned());
    let photos = Photos::new(session, move |new| {
        if let Err(e) = save(&path, new) {
            println!("[error] 无法保存续期后的飞牛会话：{e:#}");
        }
    })?;
    Ok(Link { endpoint, photos, expired: false })
}

#[derive(Serialize)]
pub struct Status {
    /// none：未连接；ok；expired：需要重新登录
    pub state: &'static str,
    pub url: Option<String>,
    pub cert_sha256: Option<String>,
}

impl Nas {
    pub fn open(path: PathBuf) -> Self {
        let link = fs::read(&path).ok()
            .and_then(|raw| serde_json::from_slice::<Session>(&raw).ok())
            .and_then(|session| link(&path, session).ok());
        Self { path, state: RwLock::new(link) }
    }

    pub fn connect(&self, session: Session) -> Result<()> {
        save(&self.path, &session)?;
        *self.state.write().unwrap() = Some(link(&self.path, session)?);
        Ok(())
    }

    pub fn disconnect(&self) -> Result<()> {
        *self.state.write().unwrap() = None;
        match fs::remove_file(&self.path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        }
    }

    /// 可用的客户端；未连接或会话失效时为 None
    pub fn photos(&self) -> Option<Photos> {
        self.state.read().unwrap().as_ref().filter(|l| !l.expired).map(|l| l.photos.clone())
    }

    /// 飞牛请求的结果都要经过这里：登录失效时记下来，暂停后台任务，由网页提示重新登录
    pub fn check<T>(&self, result: fnos::Result<T>) -> fnos::Result<T> {
        if let Err(fnos::Error::Unauthorized) = &result
            && let Some(l) = self.state.write().unwrap().as_mut()
        {
            l.expired = true;
        }
        result
    }

    pub fn status(&self) -> Status {
        match self.state.read().unwrap().as_ref() {
            None => Status { state: "none", url: None, cert_sha256: None },
            Some(l) => Status {
                state: if l.expired { "expired" } else { "ok" },
                url: Some(l.endpoint.url.clone()),
                cert_sha256: l.endpoint.cert_sha256.clone(),
            },
        }
    }
}
