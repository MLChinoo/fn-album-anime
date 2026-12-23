use std::collections::BTreeMap;

/// 取最近几张参考图的平均距离，避免单张错图或巧合决定结果
const NEAREST: usize = 3;

pub struct Reference<'a> {
    pub album: i64,
    pub feature: &'a [f32],
}

/// CCIP 距离：0 相同，越大越不像。输入须为单位长度。
/// 与官方 model_metrics.onnx 的误差约 3e-7，但不需要加载模型，内存也不随参考图数量平方增长。
pub fn distance(a: &[f32], b: &[f32]) -> f32 {
    // 分段累加让编译器能用上 SIMD
    let mut lanes = [0f32; 16];
    for (x, y) in a.chunks_exact(16).zip(b.chunks_exact(16)) {
        for i in 0..16 {
            lanes[i] += x[i] * y[i];
        }
    }
    ((1.0 - lanes.iter().sum::<f32>()) / 2.0).max(0.0)
}

/// 每个相册的距离，由近到远。
pub fn rank(query: &[f32], references: &[Reference]) -> Vec<(i64, f32)> {
    let mut nearest: BTreeMap<i64, Vec<f32>> = BTreeMap::new();
    for r in references {
        let d = distance(query, r.feature);
        let best = nearest.entry(r.album).or_default();
        let at = best.partition_point(|&x| x <= d);
        if at < NEAREST {
            best.insert(at, d);
            best.truncate(NEAREST);
        }
    }
    let mut out: Vec<_> = nearest.into_iter().map(|(a, d)| (a, d.iter().sum::<f32>() / d.len() as f32)).collect();
    out.sort_by(|a, b| a.1.total_cmp(&b.1));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unit(angle: f32) -> Vec<f32> {
        let mut v = vec![0.0; 32];
        (v[0], v[17]) = (angle.cos(), angle.sin());
        v
    }

    #[test]
    fn distance_range() {
        assert!(distance(&unit(0.3), &unit(0.3)) < 1e-6);
        assert!((distance(&unit(0.0), &unit(std::f32::consts::PI)) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn uses_mean_of_three_nearest() {
        // 相册 1 有一张极近的错图，但整体不如相册 2
        let f: Vec<_> = [0.0, 1.5, 1.5, 1.5, 0.3, 0.3, 0.3, 3.0].map(unit).into();
        let refs: Vec<_> = f.iter().enumerate()
            .map(|(i, f)| Reference { album: if i < 4 { 1 } else { 2 }, feature: f }).collect();
        let got = rank(&unit(0.0), &refs);
        assert_eq!(got.iter().map(|x| x.0).collect::<Vec<_>>(), [2, 1]);
        assert!((got[0].1 - (1.0 - 0.3f32.cos()) / 2.0).abs() < 1e-6);
    }
}
