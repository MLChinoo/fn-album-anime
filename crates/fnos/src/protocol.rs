//! 协议里的纯计算部分：相册请求签名、登录帧加解密。不访问网络。

use aes::Aes256;
use aes::cipher::{BlockModeDecrypt, BlockModeEncrypt, KeyIvInit, block_padding::Pkcs7};
use base64::{Engine, engine::general_purpose::STANDARD as B64};
use hmac::{Hmac, KeyInit, Mac};
use md5::{Digest, Md5};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};
use rand::Rng;
use rsa::pkcs8::DecodePublicKey;
use rsa::{Pkcs1v15Encrypt, PublicKey};
use serde_json::{Value, json};
use sha2::Sha256;

use crate::{Error, Result, tls::hex};

// 相册网页前端内置的公开常量，所有设备相同，不是用户凭据
const AUTHX_KEY: &str = "NDzZTVxnRKP8Z0jXg1VAMonaG8akvh";
const AUTHX_UUID: &str = "EAECCF25-80A6-4666-A7C2-A76904A74AB6";

/// 与 JavaScript 的 encodeURIComponent 一致
const URI_COMPONENT: &AsciiSet =
    &NON_ALPHANUMERIC.remove(b'-').remove(b'_').remove(b'.').remove(b'!').remove(b'~').remove(b'*').remove(b'\'').remove(b'(').remove(b')');

fn md5_hex(s: &str) -> String {
    hex(&Md5::digest(s.as_bytes()))
}

pub fn sorted_query(params: &[(&str, String)]) -> String {
    let mut sorted: Vec<_> = params.iter().collect();
    sorted.sort_by_key(|(k, _)| *k);
    let enc = |s: &str| utf8_percent_encode(s, URI_COMPONENT).to_string();
    sorted.iter().map(|(k, v)| format!("{}={}", enc(k), enc(v))).collect::<Vec<_>>().join("&")
}

fn sign(path: &str, payload: &str, nonce: u32, ts: u128) -> String {
    let sign = md5_hex(&format!("{AUTHX_KEY}_{path}_{nonce}_{ts}_{}_{AUTHX_UUID}", md5_hex(payload)));
    format!("nonce={nonce}&timestamp={ts}&sign={sign}")
}

fn now_ms() -> u128 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_millis()
}

/// POST：对实际发送的 JSON 原文签名
pub fn authx_post(path: &str, body: &str) -> String {
    sign(path, body, rand::random_range(100_000..1_000_000), now_ms())
}

/// GET：对解码后的 query 签名
pub fn authx_get(path: &str, query: &str) -> String {
    authx_post(path, &percent_decode_str(query).decode_utf8_lossy())
}

/// 一次登录用一组随机 AES key/iv：RSA 加密 key，AES-CBC 加密登录内容。
pub struct LoginCipher {
    public: PublicKey,
    key: [u8; 32],
    iv: [u8; 16],
}

impl LoginCipher {
    pub fn new(public_pem: &str) -> Result<Self> {
        let public = PublicKey::from_public_key_pem(public_pem.trim())
            .map_err(|e| Error::Protocol(format!("公钥无法解析：{e}")))?;
        let (mut key, mut iv) = ([0; 32], [0; 16]);
        rand::rng().fill_bytes(&mut key);
        rand::rng().fill_bytes(&mut iv);
        Ok(Self { public, key, iv })
    }

    pub fn encrypt(&self, payload: &Value) -> Result<String> {
        let aes = cbc::Encryptor::<Aes256>::new(&self.key.into(), &self.iv.into())
            .encrypt_padded_vec::<Pkcs7>(payload.to_string().as_bytes());
        let rsa = self.public.encrypt(&mut rand::rng(), Pkcs1v15Encrypt, &self.key)
            .map_err(|e| Error::Protocol(format!("加密失败：{e}")))?;
        Ok(json!({"req": "encrypted", "iv": B64.encode(self.iv), "rsa": B64.encode(rsa), "aes": B64.encode(aes)})
            .to_string())
    }

    pub fn decrypt_secret(&self, secret: &str) -> Result<Vec<u8>> {
        let raw = B64.decode(secret).map_err(|_| Error::Protocol("secret 不是 base64".into()))?;
        cbc::Decryptor::<Aes256>::new(&self.key.into(), &self.iv.into())
            .decrypt_padded_vec::<Pkcs7>(&raw)
            .map_err(|_| Error::Protocol("secret 解密失败".into()))
    }
}

/// HMAC 前缀 + JSON
pub fn signed_frame(key: &[u8], payload: &Value) -> String {
    let body = payload.to_string();
    let mut mac = Hmac::<Sha256>::new_from_slice(key).expect("HMAC 接受任意长度的 key");
    mac.update(body.as_bytes());
    B64.encode(mac.finalize().into_bytes()) + &body
}

pub(crate) fn request_id(seq: u32) -> String {
    format!("{:08x}{}{seq:04x}", now_ms(), "0".repeat(16))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_encoding_matches_js() {
        let q = sorted_query(&[("b", "角 色".into()), ("a", "1".into()), ("t", "2026:01:01 00:00:00".into())]);
        assert_eq!(q, "a=1&b=%E8%A7%92%20%E8%89%B2&t=2026%3A01%3A01%2000%3A00%3A00");
    }

    /// 期望值由已在真实 NAS 上验证过的 Python 版 poc/protocol.py 生成
    #[test]
    fn signature_matches_python() {
        assert_eq!(sign("/p/api/v1/album/list", "a=1&b=角 色", 123456, 1700000000000), include_str!("../tests/authx.txt").trim());
    }

    #[test]
    fn frame_is_hmac_then_json() {
        // printf '{"req":"x"}' | openssl dgst -sha256 -hmac k -binary | base64
        let f = signed_frame(b"k", &json!({"req": "x"}));
        assert_eq!(&f[44..], r#"{"req":"x"}"#);
        assert_eq!(&f[..44], include_str!("../tests/hmac.txt").trim());
    }
}
