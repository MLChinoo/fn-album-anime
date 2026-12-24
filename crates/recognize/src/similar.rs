//! 相似图片：指纹筛选候选 → 对齐 → 分块核对。不使用模型。
//!
//! 指纹是低频 DCT 系数与中位数比较得到的位串，对缩放和压缩不敏感。
//! 裁剪会改变整图指纹，所以每张图还存 49 个局部窗口的指纹：
//! 裁剪后的整图应当与原图的某个窗口相近，再由对齐步骤找出准确位置。

use std::sync::LazyLock;

use anyhow::{Result, ensure};
use fast_image_resize as fir;
use image::RgbImage;

use crate::resize;

/// 指纹算法改变后加一，已存的指纹会全部重算。
pub const PRINT_VERSION: u32 = 1;
/// [`align`] 或 [`compare`] 的规则改变后加一，全部照片会重新比对一次，指纹不用重算。
pub const COMPARE_VERSION: u32 = 1;

/// 整图 255 位指纹的候选上限
const WHOLE_LIMIT: u32 = 64;
/// 局部 63 位指纹的候选上限
const PART_LIMIT: u32 = 14;
/// 窗口与另一张图的宽高比（取对数）相差超过它，不可能是裁剪关系
const ASPECT_LIMIT: f32 = 0.12;
const SMALL: u32 = 96;
const COARSE: u32 = 32;
const FINE: u32 = 512;
/// 微调位置时大约取多少个点
const SAMPLES: f32 = 4000.0;
/// 粗略对齐后还低于它的，不必继续
const HOPELESS: f32 = 0.65;
/// 对齐后的相关系数低于它，不是同一张图
const ALIGNED: f32 = 0.85;
/// 两张图至少要有这么大比例的画面能对上
const MIN_OVERLAP: f32 = 0.4;
/// 相似度低于它的不保存，所以也是用户能设置的最低值。再低基本都是构图相近的不同图片
pub const MIN_LIKENESS: f32 = 0.6;
/// 重合比例低于它，算裁剪过
const FULL_FRAME: f32 = 0.985;
const TILE: usize = 12;
/// 颜色差值的平滑半径
const COLOR_BLUR: usize = 3;
/// 一块里平均色差（0–255）达到它，算有差别
const TILE_DIFFERS: f32 = 7.0;
/// 裁剪后重新压缩的误差会大一些；再大就是画面本身也有改动
const CROP_DIFFERS: f32 = 15.0;
/// 重压缩本身就会造成的色差，不扣相似度
const TILE_NOISE: f32 = 5.0;
/// 色差达到它，这一块的相似度记为 0
const TILE_ZERO: f32 = 48.0;

const DCT_IN: usize = 32;
const DCT_OUT: usize = 16;

/// 每个方向上的窗口（起点，终点）
const SPANS: [(f32, f32); 7] = [(0.0, 1.0), (0.0, 0.85), (0.075, 0.925), (0.15, 1.0), (0.0, 0.7), (0.15, 0.85), (0.3, 1.0)];
const PARTS: usize = SPANS.len() * SPANS.len();

fn window(i: usize) -> Region {
    let ((x0, x1), (y0, y1)) = (SPANS[i % SPANS.len()], SPANS[i / SPANS.len()]);
    Region { x: x0, y: y0, w: x1 - x0, h: y1 - y0 }
}

/// 一张图在另一张图里占据的范围，以另一张图的宽高为单位；可以略微超出 0–1。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Region {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Region {
    /// 重合面积占两张图合起来的画面的比例
    fn overlap(&self) -> f32 {
        let side = |a: f32, len: f32| ((a + len).min(1.0) - a.max(0.0)).max(0.0);
        let both = side(self.x, self.w) * side(self.y, self.h);
        both / (1.0 + self.w * self.h - both)
    }
}

/// 灰度图，像素值 0–255
#[derive(Debug, Clone, PartialEq)]
struct Plane {
    w: usize,
    h: usize,
    px: Vec<f32>,
}

impl Plane {
    fn resized(&self, w: usize, h: usize) -> Result<Self> {
        if (w, h) == (self.w, self.h) {
            return Ok(self.clone());
        }
        let bytes: Vec<u8> = self.px.iter().flat_map(|v| v.to_ne_bytes()).collect();
        let src = fir::images::Image::from_vec_u8(self.w as u32, self.h as u32, bytes, fir::PixelType::F32)?;
        let mut dst = fir::images::Image::new(w as u32, h as u32, fir::PixelType::F32);
        let options = fir::ResizeOptions::new().resize_alg(fir::ResizeAlg::Convolution(fir::FilterType::Bilinear));
        fir::Resizer::new().resize(&src, &mut dst, &options)?;
        let px = dst.buffer().chunks_exact(4).map(|b| f32::from_ne_bytes([b[0], b[1], b[2], b[3]])).collect();
        Ok(Self { w, h, px })
    }

    fn shrunk(&self, edge: u32) -> Result<Self> {
        let (w, h) = fit(self.w as u32, self.h as u32, edge);
        self.resized(w as usize, h as usize)
    }

    /// 双线性取样；坐标以像素中心为整数
    fn at(&self, x: f32, y: f32) -> f32 {
        let (x, y) = (x.clamp(0.0, (self.w - 1) as f32), y.clamp(0.0, (self.h - 1) as f32));
        let (x0, y0) = (x as usize, y as usize);
        let (x1, y1) = ((x0 + 1).min(self.w - 1), (y0 + 1).min(self.h - 1));
        let (fx, fy) = (x - x0 as f32, y - y0 as f32);
        let row = |y: usize| self.px[y * self.w + x0] * (1.0 - fx) + self.px[y * self.w + x1] * fx;
        row(y0) * (1.0 - fy) + row(y1) * fy
    }
}

/// 缩到最长边不超过 `edge`，不放大
fn fit(w: u32, h: u32, edge: u32) -> (u32, u32) {
    let k = (edge as f32 / w.max(h) as f32).min(1.0);
    (((w as f32 * k).round() as u32).max(1), ((h as f32 * k).round() as u32).max(1))
}

fn shrink(image: &RgbImage, edge: u32) -> Result<RgbImage> {
    let (w, h) = fit(image.width(), image.height(), edge);
    if (w, h) == image.dimensions() { Ok(image.clone()) } else { resize(image, w, h, fir::FilterType::Bilinear) }
}

fn gray(image: &RgbImage) -> Plane {
    let px = image.as_raw().chunks_exact(3).map(|p| 0.299 * p[0] as f32 + 0.587 * p[1] as f32 + 0.114 * p[2] as f32).collect();
    Plane { w: image.width() as usize, h: image.height() as usize, px }
}

// ---- 指纹 ----

#[derive(Debug, Clone, PartialEq)]
pub struct Print {
    whole: [u64; 4],
    parts: [u64; PARTS],
    small: Plane,
}

static COS: LazyLock<[[f32; DCT_IN]; DCT_OUT]> = LazyLock::new(|| std::array::from_fn(|k| std::array::from_fn(|i|
    (std::f32::consts::PI * (2 * i + 1) as f32 * k as f32 / (2 * DCT_IN) as f32).cos())));

/// 累加图，可以求任意（含小数边界）矩形的平均值
struct Sums {
    w: usize,
    h: usize,
    s: Vec<f64>,
}

impl Sums {
    fn new(p: &Plane) -> Self {
        let stride = p.w + 1;
        let mut s = vec![0.0; stride * (p.h + 1)];
        for y in 0..p.h {
            let mut row = 0.0;
            for x in 0..p.w {
                row += p.px[y * p.w + x] as f64;
                s[(y + 1) * stride + x + 1] = s[y * stride + x + 1] + row;
            }
        }
        Self { w: p.w, h: p.h, s }
    }

    fn at(&self, x: f64, y: f64) -> f64 {
        let (x0, y0) = ((x as usize).min(self.w - 1), (y as usize).min(self.h - 1));
        let (fx, fy) = (x - x0 as f64, y - y0 as f64);
        let v = |x: usize, y: usize| self.s[y * (self.w + 1) + x];
        (v(x0, y0) * (1.0 - fx) + v(x0 + 1, y0) * fx) * (1.0 - fy) + (v(x0, y0 + 1) * (1.0 - fx) + v(x0 + 1, y0 + 1) * fx) * fy
    }

    /// 把范围内的画面缩成 32×32，再取低频系数
    fn dct(&self, r: &Region) -> [[f32; DCT_OUT]; DCT_OUT] {
        let edge = |start: f32, len: f32, size: usize, i: usize| ((start + len * i as f32 / DCT_IN as f32) as f64 * size as f64).clamp(0.0, size as f64);
        let xs: [f64; DCT_IN + 1] = std::array::from_fn(|i| edge(r.x, r.w, self.w, i));
        let mut half = [[0f32; DCT_IN]; DCT_OUT]; // 先对纵向变换
        let mut above: [f64; DCT_IN + 1] = std::array::from_fn(|i| self.at(xs[i], edge(r.y, r.h, self.h, 0)));
        for y in 0..DCT_IN {
            let below: [f64; DCT_IN + 1] = std::array::from_fn(|i| self.at(xs[i], edge(r.y, r.h, self.h, y + 1)));
            for x in 0..DCT_IN {
                let v = (below[x + 1] - below[x] - above[x + 1] + above[x]) as f32;
                for k in 0..DCT_OUT {
                    half[k][x] += COS[k][y] * v;
                }
            }
            above = below;
        }
        std::array::from_fn(|v| std::array::from_fn(|u| (0..DCT_IN).map(|x| half[v][x] * COS[u][x]).sum()))
    }
}

/// 与中位数比较，得到位串。第一个系数是平均亮度，不用
fn bits<const N: usize>(values: &[f32]) -> [u64; N] {
    let values = &values[1..];
    let mut sorted = values.to_vec();
    sorted.sort_by(f32::total_cmp);
    let median = sorted[sorted.len() / 2];
    let mut out = [0; N];
    for (i, v) in values.iter().enumerate() {
        out[i / 64] |= u64::from(*v > median) << (i % 64);
    }
    out
}

impl Print {
    pub fn new(image: &RgbImage) -> Result<Self> {
        ensure!(image.width() > 0 && image.height() > 0, "空图片");
        let base = gray(&shrink(image, 256)?);
        let sums = Sums::new(&base);
        let all = sums.dct(&window(0));
        let part = |d: &[[f32; DCT_OUT]; DCT_OUT]| bits::<1>(&d[..8].iter().flat_map(|r| r[..8].iter().copied()).collect::<Vec<_>>())[0];
        let mut small = base.shrunk(SMALL)?;
        small.px.iter_mut().for_each(|v| *v = v.round().clamp(0.0, 255.0)); // 与存取后的内容一致
        Ok(Self {
            whole: bits(&all.concat()),
            parts: std::array::from_fn(|i| if i == 0 { part(&all) } else { part(&sums.dct(&window(i))) }),
            small,
        })
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out: Vec<u8> = self.whole.iter().chain(&self.parts).flat_map(|v| v.to_le_bytes()).collect();
        out.extend([self.small.w as u8, self.small.h as u8]);
        out.extend(self.small.px.iter().map(|v| *v as u8));
        out
    }

    pub fn from_bytes(b: &[u8]) -> Option<Self> {
        let key = Key::from_bytes(b)?;
        let (size, px) = b.get(KEY_BYTES..)?.split_at_checked(2)?;
        let (w, h) = (size[0] as usize, size[1] as usize);
        (w * h > 0 && px.len() == w * h).then(|| Self { whole: key.whole, parts: key.parts, small: Plane { w, h, px: px.iter().map(|v| *v as f32).collect() } })
    }

    pub fn key(&self) -> Key {
        Key { whole: self.whole, parts: self.parts, aspect: aspect(self.small.w, self.small.h) }
    }
}

const KEY_BYTES: usize = (4 + PARTS) * 8;

fn aspect(w: usize, h: usize) -> f32 {
    (w as f32 / h as f32).ln()
}

/// 筛选候选只需要的部分（约 400 字节），可以全部留在内存里。
#[derive(Debug, Clone, PartialEq)]
pub struct Key {
    whole: [u64; 4],
    parts: [u64; PARTS],
    aspect: f32,
}

impl Key {
    /// `b` 是 [`Print::to_bytes`] 的开头部分，至少 [`Key::BYTES`] 字节
    pub fn from_bytes(b: &[u8]) -> Option<Self> {
        let (words, rest) = b.split_at_checked(KEY_BYTES)?;
        let word = |i: usize| u64::from_le_bytes(words[i * 8..i * 8 + 8].try_into().expect("8 字节"));
        let (w, h) = (*rest.first()? as usize, *rest.get(1)? as usize);
        (w * h > 0).then(|| Self { whole: std::array::from_fn(word), parts: std::array::from_fn(|i| word(4 + i)), aspect: aspect(w, h) })
    }

    pub const BYTES: usize = KEY_BYTES + 2;

    /// 可能是同一张图时，返回 `other` 大概位于自己的哪个范围
    fn holds(&self, other: &Key) -> Option<Region> {
        let gap = self.aspect - other.aspect;
        let whole: u32 = self.whole.iter().zip(&other.whole).map(|(a, b)| (a ^ b).count_ones()).sum();
        if whole <= WHOLE_LIMIT && gap.abs() <= ASPECT_LIMIT {
            return Some(window(0));
        }
        (0..PARTS).filter(|&i| (gap + SHAPES[i]).abs() <= ASPECT_LIMIT)
            .map(|i| ((self.parts[i] ^ other.parts[0]).count_ones(), i)).min().filter(|(d, _)| *d <= PART_LIMIT).map(|(_, i)| window(i))
    }

    pub fn may_match(&self, other: &Key) -> bool {
        self.holds(other).is_some() || other.holds(self).is_some()
    }
}

/// 各窗口的宽高比（取对数），以整图为 0
static SHAPES: LazyLock<[f32; PARTS]> = LazyLock::new(|| std::array::from_fn(|i| { let r = window(i); (r.w / r.h).ln() }));

// ---- 对齐 ----

/// `b` 放在 `a` 的 `r` 处时的相关系数。`b` 已缩放到与 `a` 相同的比例。每隔 `stride` 个像素取一点。
fn correlation(a: &Plane, b: &Plane, r: &Region, stride: usize) -> f32 {
    let (sx, sy) = (r.w * a.w as f32 / b.w as f32, r.h * a.h as f32 / b.h as f32);
    let (ox, oy) = (r.x * a.w as f32 + sx * 0.5 - 0.5, r.y * a.h as f32 + sy * 0.5 - 0.5);
    let (mut n, mut sa, mut sb, mut aa, mut bb, mut ab) = (0u32, 0f64, 0f64, 0f64, 0f64, 0f64);
    for y in (stride / 2..b.h).step_by(stride) {
        let ay = oy + sy * y as f32;
        if ay < -0.5 || ay > a.h as f32 - 0.5 {
            continue;
        }
        for x in (stride / 2..b.w).step_by(stride) {
            let ax = ox + sx * x as f32;
            if ax < -0.5 || ax > a.w as f32 - 0.5 {
                continue;
            }
            let (p, q) = (a.at(ax, ay) as f64, b.px[y * b.w + x] as f64);
            n += 1;
            (sa, sb, aa, bb, ab) = (sa + p, sb + q, aa + p * p, bb + q * q, ab + p * q);
        }
    }
    let n = n as f64;
    if n < 0.5 * (b.w * b.h) as f64 / (stride * stride) as f64 {
        return -1.0;
    }
    let (va, vb) = (aa / n - (sa / n).powi(2), bb / n - (sb / n).powi(2));
    // 加上噪声项：几乎纯色的画面不足以说明是同一张图
    ((ab / n - sa * sb / n / n) / ((va + 4.0) * (vb + 4.0)).sqrt()) as f32
}

/// 从大致位置开始逐步微调。`step` 是第一轮移动的像素数，每轮减半。
fn refine(a: &Plane, b: &Plane, start: Region, step: f32, rounds: u32) -> Result<(Region, f32)> {
    let size = |part: f32, whole: usize| ((part * whole as f32).round() as usize).max(8);
    let b = b.resized(size(start.w, a.w), size(start.h, a.h))?;
    let stride = (((b.w * b.h) as f32 / SAMPLES).sqrt() as usize).max(1);
    let (mut best, mut score, mut step) = (start, correlation(a, &b, &start, stride), step);
    for _ in 0..rounds {
        let (dx, dy) = (step / a.w as f32, step / a.h as f32);
        for _ in 0..8 {
            let r = best;
            let at = |x: f32, y: f32, w: f32, h: f32| Region { x: r.x + x * dx, y: r.y + y * dy, w: r.w + w * dx, h: r.h + h * dy };
            // 平移、等比缩放、单边移动
            let moves = [
                at(1.0, 0.0, 0.0, 0.0), at(-1.0, 0.0, 0.0, 0.0), at(0.0, 1.0, 0.0, 0.0), at(0.0, -1.0, 0.0, 0.0),
                Region { x: r.x - dx, w: r.w + 2.0 * dx, y: r.y - r.h * dx / r.w, h: r.h * (1.0 + 2.0 * dx / r.w) },
                Region { x: r.x + dx, w: r.w - 2.0 * dx, y: r.y + r.h * dx / r.w, h: r.h * (1.0 - 2.0 * dx / r.w) },
                at(1.0, 0.0, -1.0, 0.0), at(-1.0, 0.0, 1.0, 0.0), at(0.0, 0.0, 1.0, 0.0), at(0.0, 0.0, -1.0, 0.0),
                at(0.0, 1.0, 0.0, -1.0), at(0.0, -1.0, 0.0, 1.0), at(0.0, 0.0, 0.0, 1.0), at(0.0, 0.0, 0.0, -1.0),
            ];
            let mut moved = false;
            for m in moves.into_iter().filter(|m| m.w > 0.3 && m.h > 0.3) {
                let s = correlation(a, &b, &m, stride);
                if s > score + 1e-5 {
                    (best, score, moved) = (m, s, true);
                }
            }
            if !moved {
                break;
            }
        }
        step *= 0.5;
    }
    Ok((best, score))
}

/// 大致确认两张图画面能对上。返回（外层是否为 `a`，内层所在范围）。
pub fn align(a: &Print, b: &Print) -> Result<Option<(bool, Region)>> {
    let (ka, kb) = (a.key(), b.key());
    let mut best: Option<(bool, Region, f32)> = None;
    for (first, outer, inner, start) in [(true, a, b, ka.holds(&kb)), (false, b, a, kb.holds(&ka))] {
        let Some(start) = start else { continue };
        let (r, rough) = refine(&outer.small.shrunk(COARSE)?, &inner.small, start, 2.0, 2)?;
        if rough < HOPELESS {
            continue;
        }
        let (r, score) = refine(&outer.small, &inner.small, r, 1.5, 3)?;
        if score >= ALIGNED && best.is_none_or(|b| score > b.2) {
            best = Some((first, r, score));
        }
    }
    Ok(best.map(|(first, r, _)| (first, r)))
}

// ---- 精细核对 ----

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// 只有尺寸、格式或压缩不同
    Same,
    /// 一张是另一张的一部分
    Cropped,
    /// 画面有局部不同：水印、文字、差分图
    Different,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Likeness {
    pub kind: Kind,
    /// 重合部分的平均相似度，0–1，不低于 [`MIN_LIKENESS`]
    pub score: f32,
    /// 重合面积占两张图合起来的画面的比例
    pub overlap: f32,
    /// 差别最大的一块的平均色差，0–255
    pub worst: f32,
}

/// 用清晰的图逐块核对。`inner` 位于 `outer` 的 `start` 附近。不是同一张图时返回 None。
pub fn compare(outer: &RgbImage, inner: &RgbImage, start: Region) -> Result<Option<Likeness>> {
    let (original, inner) = (outer, shrink(inner, FINE)?);
    let (start, _) = refine(&gray(&shrink(original, 256)?), &gray(&inner), start, 1.5, 2)?;
    // 按两者中较低的清晰度比较，否则小图缺少的细节会被当成改动
    let longest = original.width().max(original.height()) as f32;
    let scale = (inner.width() as f32 / (start.w * original.width() as f32)).min(inner.height() as f32 / (start.h * original.height() as f32));
    let outer = shrink(original, FINE.min((longest * scale) as u32).max(64))?;
    let (a, b) = (gray(&outer), gray(&inner));
    let (r, aligned) = refine(&a, &b, start, 1.5, 4)?;
    let overlap = r.overlap();
    if aligned < MIN_LIKENESS || overlap < MIN_OVERLAP {
        return Ok(None);
    }
    let size = |part: f32, whole: usize| ((part * whole as f32).round() as usize).max(8);
    let (w, h) = (size(r.w, a.w), size(r.h, a.h));
    let mut inside = vec![false; w * h];
    let mut channels = vec![];
    for c in 0..3 {
        let channel = |i: &RgbImage| Plane { w: i.width() as usize, h: i.height() as usize, px: i.as_raw()[c..].iter().step_by(3).map(|v| *v as f32).collect() };
        let (a, b) = (channel(&outer), channel(&inner).resized(w, h)?);
        let (sx, sy) = (r.w * a.w as f32 / w as f32, r.h * a.h as f32 / h as f32);
        let mut d = vec![0f32; w * h];
        for y in 0..h {
            for x in 0..w {
                let (ax, ay) = (r.x * a.w as f32 + sx * (x as f32 + 0.5) - 0.5, r.y * a.h as f32 + sy * (y as f32 + 0.5) - 0.5);
                if ax >= -0.5 && ay >= -0.5 && ax <= a.w as f32 - 0.5 && ay <= a.h as f32 - 0.5 {
                    d[y * w + x] = a.at(ax, ay) - b.px[y * w + x];
                    inside[y * w + x] = true;
                }
            }
        }
        channels.push(d);
    }
    // 差值先平滑再取绝对值：清晰度不同造成的边缘误差正负相抵，真正的改动会留下。
    // 常见的 JPEG 只存一半分辨率的颜色，所以颜色要在更大的范围内平滑
    let luma: Vec<f32> = (0..w * h).map(|i| 0.299 * channels[0][i] + 0.587 * channels[1][i] + 0.114 * channels[2][i]).collect();
    let fine = blur(&luma, w, h, 1);
    let mut diff = vec![0f32; w * h];
    for mut c in channels {
        c.iter_mut().zip(&luma).for_each(|(c, l)| *c -= l);
        let c = blur(&c, w, h, COLOR_BLUR);
        diff.iter_mut().zip(c.iter().zip(&fine)).for_each(|(m, (c, l))| *m = m.max((c + l).abs()));
    }
    let (mut worst, mut sum, mut count) = (0f32, 0f32, 0u32);
    for y in (0..h).step_by(TILE / 2) {
        for x in (0..w).step_by(TILE / 2) {
            let (mut total, mut n) = (0f32, 0u32);
            for i in (y..(y + TILE).min(h)).flat_map(|y| (x..(x + TILE).min(w)).map(move |x| y * w + x)).filter(|&i| inside[i]) {
                total += diff[i];
                n += 1;
            }
            if n as usize >= TILE * TILE / 3 {
                let mean = total / n as f32;
                worst = worst.max(mean);
                sum += 1.0 - ((mean - TILE_NOISE) / (TILE_ZERO - TILE_NOISE)).clamp(0.0, 1.0);
                count += 1;
            }
        }
    }
    let mut score = if count == 0 { 0.0 } else { sum / count as f32 };
    let mut kind = match overlap >= FULL_FRAME {
        true if worst < TILE_DIFFERS => Kind::Same,
        false if worst < CROP_DIFFERS => Kind::Cropped,
        _ => Kind::Different,
    };
    // 小图对得上、放大后对不上的，不能算同一张图；大片留白会让平均值虚高，所以相似度不超过相关系数
    if aligned < ALIGNED {
        (score, kind) = (score.min(aligned), Kind::Different);
    }
    Ok((score >= MIN_LIKENESS).then_some(Likeness { kind, score, overlap, worst }))
}

/// 边长 2r+1 的方框平均，边缘只算图内的部分。横竖各做一次
fn blur(p: &[f32], w: usize, h: usize, r: usize) -> Vec<f32> {
    let mut rows = vec![0f32; w * h];
    for (out, line) in rows.chunks_exact_mut(w).zip(p.chunks_exact(w)) {
        for (x, o) in out.iter_mut().enumerate() {
            let part = &line[x.saturating_sub(r)..(x + r + 1).min(w)];
            *o = part.iter().sum::<f32>() / part.len() as f32;
        }
    }
    let mut out = vec![0f32; w * h];
    for (y, line) in out.chunks_exact_mut(w).enumerate() {
        let (from, to) = (y.saturating_sub(r), (y + r + 1).min(h));
        for row in rows[from * w..to * w].chunks_exact(w) {
            line.iter_mut().zip(row).for_each(|(o, v)| *o += v / (to - from) as f32);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgb, imageops};

    /// 由正弦波叠加出的“照片”，不同编号画面不同
    fn picture(seed: u32, w: u32, h: u32) -> RgbImage {
        let f = |i: u32| 1.0 + ((seed * 31 + i * 17) % 7) as f32;
        RgbImage::from_fn(w, h, |x, y| {
            let (u, v) = (x as f32 / w as f32 * 6.0, y as f32 / h as f32 * 6.0);
            let wave = |i: u32| ((u * f(i) * 0.4 + v * f(i + 3) * 0.3 + (seed + i) as f32).sin() + (v * f(i + 5) * 0.5 - u * 0.7).cos()) * 60.0 + 127.0;
            Rgb([wave(0) as u8, wave(1) as u8, wave(2) as u8])
        })
    }

    fn check(a: &RgbImage, b: &RgbImage) -> Option<Likeness> {
        let (pa, pb) = (Print::new(a).unwrap(), Print::new(b).unwrap());
        assert_eq!(pa.key().may_match(&pb.key()), pb.key().may_match(&pa.key()));
        let (first, r) = align(&pa, &pb).unwrap()?;
        if first { compare(a, b, r) } else { compare(b, a, r) }.unwrap()
    }

    #[test]
    fn scaled_copy_is_the_same() {
        let a = picture(1, 900, 1200);
        for (w, h) in [(450, 600), (225, 300), (900, 1200)] {
            let m = check(&a, &imageops::resize(&a, w, h, imageops::FilterType::Triangle)).unwrap();
            assert!(m.kind == Kind::Same && m.score > 0.99, "{m:?}");
        }
    }

    #[test]
    fn crop_is_found_from_either_side() {
        let a = picture(2, 900, 1200);
        let b = imageops::crop_imm(&a, 80, 60, 760, 1000).to_image();
        for m in [check(&a, &b), check(&b, &a)] {
            let m = m.unwrap();
            assert!(m.kind == Kind::Cropped && (m.overlap - 760.0 * 1000.0 / (900.0 * 1200.0)).abs() < 0.03, "{m:?}");
        }
    }

    #[test]
    fn small_change_is_not_the_same() {
        let a = picture(3, 900, 1200);
        let mut b = a.clone();
        for (x, y) in (300..340).flat_map(|x| (500..540).map(move |y| (x, y))) {
            let p = b.get_pixel_mut(x, y);
            p.0 = p.0.map(|v| v.wrapping_add(60));
        }
        let m = check(&a, &b).unwrap();
        assert!(m.kind == Kind::Different && m.score > 0.99, "{m:?}");
    }

    /// 同一张图整体调亮：相似度降低，但仍然找得到
    #[test]
    fn toned_copy_scores_lower() {
        let a = picture(3, 900, 1200);
        let tone = |k: f32| RgbImage::from_fn(900, 1200, |x, y| Rgb(a.get_pixel(x, y).0.map(|v| (v as f32 * (1.0 - k) + 255.0 * k) as u8)));
        let scores: Vec<_> = [0.03, 0.06, 0.09].map(|k| check(&a, &tone(k)).unwrap()).into_iter().inspect(|m| assert_eq!(m.kind, Kind::Different)).map(|m| m.score).collect();
        assert!(scores.is_sorted_by(|a, b| a > b) && scores[0] > 0.9 && (MIN_LIKENESS..0.8).contains(&scores[2]), "{scores:?}");
        assert_eq!(check(&a, &tone(0.2)), None);
    }

    /// 差别很淡、但对不齐的两张图，绝不能算几乎相同，否则会被批量删除
    #[test]
    fn misaligned_pictures_are_never_the_same() {
        let faint = |extra: f32| RgbImage::from_fn(400, 400, |x, y| {
            let (x, y) = (x as f32, y as f32);
            Rgb([(200.0 + 5.0 * ((x * 0.05).sin() + (y * 0.05).sin()) + extra * (x * 0.11 + y * 0.13).sin()) as u8; 3])
        });
        let m = compare(&faint(0.0), &faint(4.0), window(0)).unwrap().unwrap();
        assert!(m.worst < TILE_DIFFERS && m.overlap > FULL_FRAME, "{m:?}");
        assert!(m.kind == Kind::Different && m.score < ALIGNED, "{m:?}");
    }

    #[test]
    fn different_and_blank_pictures_never_match() {
        let a = picture(4, 800, 800);
        // 编号相差 7 的只是互相错开，不算不同的画面
        for seed in 5..11 {
            assert_eq!(check(&a, &picture(seed, 800, 800)), None, "{seed}");
        }
        let blank = |v| RgbImage::from_pixel(300, 300, Rgb([v; 3]));
        assert_eq!(check(&blank(255), &blank(255)), None);
        assert_eq!(check(&blank(0), &a), None);
    }

    #[test]
    fn odd_sizes_do_not_panic() {
        let shapes = [(1, 1), (1, 3000), (4000, 2), (13, 7), (3000, 90)];
        for (w, h) in shapes {
            for (x, y) in shapes {
                check(&picture(1, w, h), &picture(1, x, y));
            }
        }
    }

    #[test]
    fn stored_form_round_trips() {
        let p = Print::new(&picture(1, 640, 333)).unwrap();
        let b = p.to_bytes();
        assert_eq!(Print::from_bytes(&b).unwrap(), p);
        assert_eq!(Key::from_bytes(&b[..Key::BYTES]).unwrap(), p.key());
        assert!(Print::from_bytes(&b[..b.len() - 1]).is_none() && Key::from_bytes(&b[..10]).is_none() && Print::from_bytes(&[]).is_none());
    }
}
