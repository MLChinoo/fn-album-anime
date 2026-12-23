//! 网页访问密码与登录会话。

use anyhow::{Result, anyhow, ensure};
use argon2::Argon2;
use argon2::password_hash::{PasswordHasher, PasswordVerifier, phc::PasswordHash};
use axum::http::{HeaderMap, Method, header};
use rusqlite::{Connection, params};
use sha2::{Digest, Sha256};

use crate::db;

const COOKIE: &str = "fnaa_session";
const DAYS: i64 = 30;

/// 所有来源共用一个计数：在 Docker 里通常看不到真实来源地址。
#[derive(Default)]
pub struct Limiter {
    failures: u32,
    locked_until: i64,
}

impl Limiter {
    /// 还要等多少秒才能再试；0 表示可以
    pub fn wait(&self, now: i64) -> i64 {
        (self.locked_until - now).max(0)
    }

    pub fn record(&mut self, ok: bool, now: i64) {
        if ok {
            *self = Self::default();
            return;
        }
        self.failures += 1;
        if self.failures >= 5 {
            self.locked_until = now + (30i64 << (self.failures - 5).min(5)).min(900);
        }
    }
}

/// 较慢且占内存，须在阻塞线程里调用
pub fn hash_password(password: &str) -> Result<String> {
    ensure!((8..=200).contains(&password.chars().count()), "密码长度应为 8–200 个字符");
    Ok(Argon2::default().hash_password(password.as_bytes()).map_err(|e| anyhow!("{e}"))?.to_string())
}

pub fn check_password(password: &str, hash: &str) -> bool {
    PasswordHash::new(hash).is_ok_and(|h| Argon2::default().verify_password(password.as_bytes(), &h).is_ok())
}

fn digest(token: &str) -> String {
    bundle::hex(&Sha256::digest(token))
}

/// 新建登录会话，返回 Set-Cookie 的值。库里只存摘要。
pub fn start(c: &Connection) -> Result<String> {
    let token = bundle::hex(&rand::random::<[u8; 32]>());
    c.execute("INSERT INTO logins VALUES (?,?)", params![digest(&token), db::now() + DAYS * 86400])?;
    Ok(format!("{COOKIE}={token}; Path=/; HttpOnly; SameSite=Strict; Max-Age={}", DAYS * 86400))
}

pub fn token(headers: &HeaderMap) -> Option<String> {
    headers.get_all(header::COOKIE).iter().filter_map(|v| v.to_str().ok()).flat_map(|v| v.split(';'))
        .find_map(|kv| kv.trim().strip_prefix(COOKIE)?.strip_prefix('=').map(str::to_owned))
}

pub fn valid(c: &Connection, token: &str) -> Result<bool> {
    Ok(c.prepare_cached("SELECT 1 FROM logins WHERE token_hash=? AND expires_at>?")?.exists(params![digest(token), db::now()])?)
}

pub fn end(c: &Connection, token: &str) -> Result<()> {
    c.execute("DELETE FROM logins WHERE token_hash=?", [digest(token)])?;
    Ok(())
}

pub const CLEAR_COOKIE: &str = "fnaa_session=; Path=/; HttpOnly; SameSite=Strict; Max-Age=0";

/// 防止其他网页冒用登录状态。同一台 NAS 上不同端口的应用算“同站”，SameSite 挡不住，所以要核对 Origin。
pub fn same_origin(method: &Method, headers: &HeaderMap) -> bool {
    if matches!(*method, Method::GET | Method::HEAD) {
        return true;
    }
    let text = |h| headers.get(h).and_then(|v: &header::HeaderValue| v.to_str().ok());
    match text(header::ORIGIN) {
        None => true, // 浏览器发出的跨源写请求一定带 Origin
        Some(origin) => origin.split_once("://").map(|x| x.1) == text(header::HOST),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn password_round_trip() {
        let h = hash_password("correct horse").unwrap();
        assert!(h.starts_with("$argon2id$") && check_password("correct horse", &h) && !check_password("wrong horse", &h));
        assert!(hash_password("short").is_err() && !check_password("x", "not a hash"));
    }

    #[test]
    fn limiter_locks_after_five_failures() {
        let mut l = Limiter::default();
        for _ in 0..4 {
            l.record(false, 100);
        }
        assert_eq!(l.wait(100), 0);
        l.record(false, 100);
        assert_eq!((l.wait(100), l.wait(130)), (30, 0));
        for _ in 0..50 {
            l.record(false, 100);
        }
        assert_eq!(l.wait(100), 900);
        l.record(true, 100);
        assert_eq!(l.wait(100), 0);
    }

    #[test]
    fn sessions_and_origin() {
        let c = db::memory();
        let cookie = start(&c).unwrap();
        let mut h = HeaderMap::new();
        h.insert(header::COOKIE, format!("a=b; {}", cookie.split(';').next().unwrap()).parse().unwrap());
        let t = token(&h).unwrap();
        assert!(valid(&c, &t).unwrap() && !valid(&c, "x").unwrap());
        end(&c, &t).unwrap();
        assert!(!valid(&c, &t).unwrap());

        h.insert(header::HOST, "nas:8787".parse().unwrap());
        for (origin, ok) in [("http://nas:8787", true), ("http://nas:5666", false), ("null", false)] {
            h.insert(header::ORIGIN, origin.parse().unwrap());
            assert_eq!(same_origin(&Method::POST, &h), ok, "{origin}");
        }
    }
}
