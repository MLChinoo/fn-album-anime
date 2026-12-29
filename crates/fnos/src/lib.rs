//! 飞牛相册客户端：登录、读取相册与图库、把照片加入相册。

mod client;
mod login;
pub mod protocol;
mod tls;

pub use client::{Album, Date, Photo, Photos, ThumbnailStatus};
pub use login::{LoginOutcome, login, verify_code};
pub use tls::fetch_fingerprint;

use serde::{Deserialize, Serialize};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("飞牛会话已失效，请重新登录")]
    Unauthorized,
    #[error("登录失败：{0}")]
    Login(String),
    /// 飞牛明确拒绝了请求，重试没有意义。
    #[error("飞牛返回错误 {code}：{msg}")]
    Api { code: i64, msg: String },
    /// 响应和预期不符，可能是飞牛升级后接口变了。
    #[error("飞牛接口响应异常：{0}")]
    Protocol(String),
    #[error("NAS 证书与已信任的不一致")]
    Certificate,
    #[error("无法连接 NAS：{0}")]
    Network(String),
}

impl Error {
    /// 连不上 NAS，或需要重新登录：与具体的照片、相册无关，恢复后重试即可
    pub fn is_outage(&self) -> bool {
        matches!(self, Error::Unauthorized | Error::Network(_) | Error::Certificate)
    }
}

pub type Result<T> = std::result::Result<T, Error>;

/// 要连接的 NAS。`https` 地址必须带上已确认的证书指纹。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Endpoint {
    /// 形如 `https://10.0.0.2:443`，结尾没有斜杠
    pub url: String,
    /// 证书的 SHA-256（小写十六进制）
    pub cert_sha256: Option<String>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Session {
    pub endpoint: Endpoint,
    pub token: String,
    /// 令牌约两小时内就会失效，用它换新的
    #[serde(default)]
    pub long_token: String,
    /// 续期请求的签名密钥（base64）
    #[serde(default)]
    pub secret: String,
    /// 登录时使用的设备标识，续期时必须一致
    #[serde(default)]
    pub device_id: String,
}

// 令牌不能出现在日志里
impl std::fmt::Debug for Session {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Session").field("endpoint", &self.endpoint).finish_non_exhaustive()
    }
}

impl From<reqwest::Error> for Error {
    fn from(e: reqwest::Error) -> Self {
        if tls::is_pin_mismatch(&e) { Error::Certificate } else { Error::Network(tls::root_cause(&e)) }
    }
}
