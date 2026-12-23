//! YOLO 人物检测的后处理。

use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

pub(crate) const SIZE: u32 = 640;
const MIN_SCORE: f32 = 0.3;
const MAX_IOU: f32 = 0.5;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct BBox {
    pub x0: u32,
    pub y0: u32,
    pub x1: u32,
    pub y1: u32,
}

impl BBox {
    pub fn width(&self) -> u32 {
        self.x1 - self.x0
    }
    pub fn height(&self) -> u32 {
        self.y1 - self.y0
    }
    pub fn area(&self) -> f32 {
        self.width() as f32 * self.height() as f32
    }
}

/// 输出布局是 5 × N：中心 x、中心 y、宽、高、置信度。返回按置信度从高到低的框。
pub(crate) fn parse(out: &[f32], width: u32, height: u32) -> Result<Vec<(BBox, f32)>> {
    ensure!(!out.is_empty() && out.len().is_multiple_of(5), "检测模型输出形状不符");
    let n = out.len() / 5;
    let mut boxes: Vec<([f32; 4], f32)> = (0..n)
        .filter(|i| out[4 * n + i] > MIN_SCORE)
        .map(|i| {
            let [cx, cy, w, h] = [out[i], out[n + i], out[2 * n + i], out[3 * n + i]];
            ([cx - w / 2.0, cy - h / 2.0, cx + w / 2.0, cy + h / 2.0], out[4 * n + i])
        })
        .collect();
    boxes.sort_by(|a, b| b.1.total_cmp(&a.1));

    let mut kept: Vec<([f32; 4], f32)> = Vec::new();
    for b in boxes {
        if kept.iter().all(|k| iou(&k.0, &b.0) <= MAX_IOU) {
            kept.push(b);
        }
    }
    let scale = |v: f32, full: u32| (v / SIZE as f32 * full as f32).clamp(0.0, full as f32).round_ties_even() as u32;
    Ok(kept.into_iter()
        .map(|(b, s)| (BBox { x0: scale(b[0], width), y0: scale(b[1], height), x1: scale(b[2], width), y1: scale(b[3], height) }, s))
        .filter(|(b, _)| b.x1 > b.x0 && b.y1 > b.y0)
        .collect())
}

/// 与 imgutils 一致，边长按像素数 +1 计算
fn iou(a: &[f32; 4], b: &[f32; 4]) -> f32 {
    let area = |r: &[f32; 4]| (r[2] - r[0] + 1.0) * (r[3] - r[1] + 1.0);
    let w = (a[2].min(b[2]) - a[0].max(b[0]) + 1.0).max(0.0);
    let h = (a[3].min(b[3]) - a[1].max(b[1]) + 1.0).max(0.0);
    let inter = w * h;
    inter / (area(a) + area(b) - inter)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suppresses_overlaps_and_scales_back() {
        // 三个框：两个几乎重合，一个独立；另有一个低分框
        let rows = [
            [100.0, 102.0, 400.0, 10.0],
            [100.0, 100.0, 400.0, 10.0],
            [100.0, 100.0, 80.0, 10.0],
            [200.0, 200.0, 80.0, 10.0],
            [0.8, 0.9, 0.5, 0.1],
        ];
        let got = parse(&rows.concat(), 1280, 640).unwrap();
        assert_eq!(got, [
            (BBox { x0: 104, y0: 0, x1: 304, y1: 200 }, 0.9),
            (BBox { x0: 720, y0: 360, x1: 880, y1: 440 }, 0.5),
        ]);
    }

    #[test]
    fn rejects_unexpected_shape() {
        assert!(parse(&[0.0; 7], 1, 1).is_err());
    }
}
