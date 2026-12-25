use anyhow::{Result, ensure};
use recognize::similar::MIN_LIKENESS;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};

use crate::db;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// 距离不超过它：高把握，可以整组确认
    pub high: f32,
    /// 距离不超过它：需要逐张确认；更远视为未识别
    pub maybe: f32,
    /// 人物至少占画面多大比例才参与识别
    pub min_area: f32,
    /// 每个角色建参考库时使用的单人图数量
    pub references: u32,
    /// 照片少于这个数的相册，不进入整组确认
    pub small_album: u32,
    pub scan_hours: u32,
    /// 只在这段时间识别，如 ("23:00", "07:00")
    pub window: Option<(String, String)>,
    pub threads: u32,
    /// 跳过 HEIC 和相机 RAW（基本都是实拍照片）
    pub skip_camera: bool,
    /// 只统计和识别这段日期内的照片，如 "2025-01-01"，含首尾；参考图不受限制
    pub since: Option<String>,
    pub until: Option<String>,
    pub paused: bool,
    /// 识别完成后查找重复和相似的照片，范围与扫描相同
    pub find_duplicates: bool,
    /// 相似度低于它的照片不提示
    pub min_similarity: f32,
    /// 删除重复照片前，先让保留的照片加入它所在的相册
    pub inherit_albums: bool,
    /// 每组重复照片至少保留一张
    pub keep_one: bool,
    /// 下载更新用的代理，如 http://10.0.0.2:7890
    pub proxy: String,
    /// GitHub 镜像前缀，拼在完整下载地址之前
    pub mirror: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            high: 0.12, maybe: 0.178, min_area: 0.05, references: 20, small_album: 7, scan_hours: 6,
            window: None, threads: 2, skip_camera: true, since: None, until: None, paused: false,
            find_duplicates: false, min_similarity: 0.8, inherit_albums: true, keep_one: true, proxy: String::new(), mirror: String::new(),
        }
    }
}

impl Settings {
    pub fn load(c: &Connection) -> Result<Self> {
        Ok(db::get(c, "settings")?.unwrap_or_default())
    }

    pub fn save(&self, c: &Connection) -> Result<()> {
        db::set(c, "settings", self)
    }

    /// 上次扫描图库是 `last`，下次应该在什么时候
    pub fn next_scan(&self, last: i64) -> i64 {
        last + i64::from(self.scan_hours) * 3600
    }

    pub fn validate(&self) -> Result<()> {
        ensure!(0.0 < self.high && self.high <= self.maybe && self.maybe <= 0.3, "阈值应满足 0 < 高把握 ≤ 待确认 ≤ 0.3");
        ensure!((0.0..=0.5).contains(&self.min_area), "人物最小面积应在 0–50% 之间");
        ensure!((3..=60).contains(&self.references), "参考图数量应在 3–60 之间");
        ensure!((1..=168).contains(&self.scan_hours), "扫描间隔应在 1–168 小时之间");
        ensure!((1..=8).contains(&self.threads), "线程数应在 1–8 之间");
        ensure!((MIN_LIKENESS..=1.0).contains(&self.min_similarity), "最低相似度应在 {:.0}–100% 之间", MIN_LIKENESS * 100.0);
        if let Some((a, b)) = &self.window {
            ensure!(is_time(a) && is_time(b) && a != b, "识别时段格式应为 23:00，且起止不同");
        }
        ensure!([&self.since, &self.until].into_iter().flatten().all(|d| is_date(d)), "日期格式应为 2025-01-01");
        if let (Some(a), Some(b)) = (&self.since, &self.until) {
            ensure!(a <= b, "开始日期不能晚于结束日期");
        }
        for (name, url) in [("代理", &self.proxy), ("镜像", &self.mirror)] {
            ensure!(url.is_empty() || ["http://", "https://", "socks5://"].iter().any(|p| url.starts_with(p)), "{name}地址无效");
        }
        Ok(())
    }

    /// `now` 是本地时间 HH:MM；时段可以跨过午夜。
    pub fn in_window(&self, now: &str) -> bool {
        match &self.window {
            None => true,
            Some((a, b)) if a < b => a.as_str() <= now && now < b.as_str(),
            Some((a, b)) => a.as_str() <= now || now < b.as_str(),
        }
    }
}

fn is_date(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 10 && b.iter().enumerate().all(|(i, c)| if i == 4 || i == 7 { *c == b'-' } else { c.is_ascii_digit() })
        && ("01"..="12").contains(&&s[5..7]) && ("01"..="31").contains(&&s[8..])
}

fn is_time(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 5 && b[2] == b':' && s[..2].parse::<u8>().is_ok_and(|h| h < 24) && s[3..].parse::<u8>().is_ok_and(|m| m < 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_can_cross_midnight() {
        let at = |a: &str, b: &str, now: &str| Settings { window: Some((a.into(), b.into())), ..Default::default() }.in_window(now);
        assert!(at("23:00", "07:00", "23:00") && at("23:00", "07:00", "02:30") && !at("23:00", "07:00", "07:00"));
        assert!(at("09:00", "18:00", "12:00") && !at("09:00", "18:00", "18:00"));
    }

    #[test]
    fn rejects_nonsense() {
        assert!(Settings::default().validate().is_ok());
        assert!(Settings { high: 0.2, ..Default::default() }.validate().is_err());
        assert!(Settings { high: f32::NAN, ..Default::default() }.validate().is_err());
        let similarity = |v: f32| Settings { min_similarity: v, ..Default::default() }.validate().is_ok();
        assert!(similarity(0.6) && similarity(1.0) && !similarity(0.59) && !similarity(1.01) && !similarity(f32::NAN));
        assert!(Settings { window: Some(("24:00".into(), "07:00".into())), ..Default::default() }.validate().is_err());
        let range = |a: &str, b: &str| Settings { since: Some(a.into()), until: Some(b.into()), ..Default::default() }.validate().is_ok();
        assert!(range("2025-01-01", "2025-01-01") && !range("2025-01-02", "2025-01-01"));
        for bad in ["2025-13-01", "2025-00-10", "2025-01-32", "2025:01:01", "2025-1-1", "' OR 1=1--", "２０25-1", ""] {
            assert!(!range(bad, "2030-01-01"), "{bad}");
        }
        assert!(Settings { window: Some(("é:00".into(), "07:00".into())), ..Default::default() }.validate().is_err());
    }
}
