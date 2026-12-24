//! 识别流程：动漫/实拍分类 → 人物检测 → CCIP 特征 → 与参考图比距离。
//!
//! 预处理与 Python 版（scripts/recognize.py，基于 imgutils）逐项对应；改动后必须重跑对比，
//! 因为缩放方式的细微差别都会让特征偏移、阈值失效。

mod detect;
mod rank;
pub mod similar;

pub use detect::BBox;
pub use rank::{Reference, distance, rank};

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, ensure};
use fast_image_resize as fir;
use image::{RgbImage, imageops};
use ort::environment::Environment;
use ort::session::{Session, builder::GraphOptimizationLevel};
use ort::value::TensorRef;
use serde::{Deserialize, Serialize};

pub const FEATURE_LEN: usize = 768;

pub const MODEL_FEATURE: &str = "ccip_feat.onnx";
pub const MODEL_PERSON: &str = "person_s.onnx";
pub const MODEL_REAL: &str = "anime_real.onnx";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Person {
    pub bbox: BBox,
    /// 占整张图的面积比例
    pub area: f32,
    pub score: f32,
    /// 单位长度的特征
    pub feature: Vec<f32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Analysis {
    /// 是动漫图的概率，低于 0.5 可能是实拍。会误判，所以仍然检测人物，由调用方决定怎么用
    pub anime: f32,
    /// 没检测到人物时，用整张图作为唯一一项（score = 0）
    pub people: Vec<Person>,
}

pub struct Models {
    feature: Session,
    person: Session,
    real: Session,
}

fn ort_err<E: std::fmt::Display>(e: E) -> anyhow::Error {
    anyhow!("ONNX Runtime：{e}")
}

/// 已加载的 ONNX Runtime 动态库，整个进程只需一个。
pub struct Runtime(Environment);

impl Runtime {
    pub fn load(library: &Path) -> Result<Self> {
        let builder = ort::init_from(library).map_err(ort_err)?.with_telemetry(false);
        Ok(Self(builder.build().map_err(ort_err)?))
    }
}

impl Models {
    /// `locate` 把模型文件名转换为实际路径
    pub fn load(runtime: &Runtime, locate: impl Fn(&str) -> PathBuf, threads: usize) -> Result<Self> {
        let open = |name: &str| -> Result<Session> {
            Session::builder(&runtime.0).map_err(ort_err)?
                .with_optimization_level(GraphOptimizationLevel::All).map_err(ort_err)?
                .with_intra_threads(threads).map_err(ort_err)?
                // 三个模型各有一组线程、轮流工作，默认会空转等待。在 N100 上空转特别久，会拖慢一倍
                .with_intra_op_spinning(false).map_err(ort_err)?
                // 默认会一直占着用过的最大内存，三个模型合计多占 100 多 MB；关掉后速度和结果都不变
                .with_execution_providers([ort::ep::CPU::default().with_arena_allocator(false).build()]).map_err(ort_err)?
                .with_memory_pattern(false).map_err(ort_err)?
                .commit_from_file(locate(name)).map_err(ort_err)
                .with_context(|| format!("无法加载模型 {name}"))
        };
        Ok(Self { feature: open(MODEL_FEATURE)?, person: open(MODEL_PERSON)?, real: open(MODEL_REAL)? })
    }

    pub fn analyze(&mut self, image: &RgbImage) -> Result<Analysis> {
        Ok(Analysis { anime: self.anime_score(image)?, people: self.people(image)? })
    }

    pub fn anime_score(&mut self, image: &RgbImage) -> Result<f32> {
        let x = tensor(&resize(image, 384, 384, fir::FilterType::Bilinear)?, [0.5; 3], [0.5; 3]);
        Ok(run(&mut self.real, "input", 384, &x)?[0])
    }

    pub fn people(&mut self, image: &RgbImage) -> Result<Vec<Person>> {
        let (w, h) = image.dimensions();
        let x = tensor(&resize(image, detect::SIZE, detect::SIZE, fir::FilterType::CatmullRom)?, [0.0; 3], [1.0; 3]);
        let mut found = detect::parse(&run(&mut self.person, "images", detect::SIZE, &x)?, w, h)?;
        if found.is_empty() {
            found.push((BBox { x0: 0, y0: 0, x1: w, y1: h }, 0.0));
        }
        found.into_iter().map(|(bbox, score)| {
            let crop = imageops::crop_imm(image, bbox.x0, bbox.y0, bbox.width(), bbox.height()).to_image();
            Ok(Person { bbox, score, area: bbox.area() / (w as f32 * h as f32), feature: self.feature(&crop)? })
        }).collect()
    }

    pub fn feature(&mut self, crop: &RgbImage) -> Result<Vec<f32>> {
        const MEAN: [f32; 3] = [0.48145466, 0.4578275, 0.40821073];
        const STD: [f32; 3] = [0.26862954, 0.261_302_6, 0.275_777_1];
        let x = tensor(&resize(crop, 384, 384, fir::FilterType::Bilinear)?, MEAN, STD);
        let mut v = run(&mut self.feature, "input", 384, &x)?;
        let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt();
        ensure!(v.len() == FEATURE_LEN && norm.is_normal(), "特征无效");
        v.iter_mut().for_each(|x| *x /= norm);
        Ok(v)
    }
}

fn run(session: &mut Session, input: &str, size: u32, data: &[f32]) -> Result<Vec<f32>> {
    let shape = [1, 3, size as usize, size as usize];
    let value = TensorRef::from_array_view((shape, data)).map_err(ort_err)?;
    let out = session.run(ort::inputs![input => value]).map_err(ort_err)?;
    let (_, values) = out[0].try_extract_tensor::<f32>().map_err(ort_err)?;
    Ok(values.to_vec())
}

/// 解码成 RGB；透明部分铺白底。
pub fn decode(encoded: &[u8]) -> Result<RgbImage> {
    let image = image::load_from_memory(encoded).context("图片无法解码")?;
    if !image.color().has_alpha() {
        return Ok(image.into_rgb8());
    }
    let rgba = image.into_rgba8();
    Ok(RgbImage::from_fn(rgba.width(), rgba.height(), |x, y| {
        let [r, g, b, a] = rgba.get_pixel(x, y).0;
        let over = |c: u8| ((c as u32 * a as u32 + 255 * (255 - a as u32) + 127) / 255) as u8;
        image::Rgb([over(r), over(g), over(b)])
    }))
}

/// 缩小时带抗锯齿，与 Pillow 的 resize 算法相同。
fn resize(image: &RgbImage, w: u32, h: u32, filter: fir::FilterType) -> Result<RgbImage> {
    let src = fir::images::ImageRef::new(image.width(), image.height(), image.as_raw(), fir::PixelType::U8x3)?;
    let mut dst = fir::images::Image::new(w, h, fir::PixelType::U8x3);
    let options = fir::ResizeOptions::new().resize_alg(fir::ResizeAlg::Convolution(filter));
    fir::Resizer::new().resize(&src, &mut dst, &options)?;
    RgbImage::from_raw(w, h, dst.into_vec()).context("缩放结果尺寸不符")
}

/// HWC u8 → CHW f32，并归一化
fn tensor(image: &RgbImage, mean: [f32; 3], std: [f32; 3]) -> Vec<f32> {
    let raw = image.as_raw();
    (0..3).flat_map(|c| raw[c..].iter().step_by(3).map(move |&v| (v as f32 / 255.0 - mean[c]) / std[c])).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tensor_is_planar() {
        let img = RgbImage::from_raw(2, 1, vec![0, 51, 255, 255, 0, 51]).unwrap();
        assert_eq!(tensor(&img, [0.0; 3], [1.0; 3]), [0.0, 1.0, 0.2, 0.0, 1.0, 0.2]);
    }

    #[test]
    fn transparent_becomes_white() {
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbaImage::from_raw(2, 1, vec![9, 9, 9, 0, 9, 9, 9, 255]).unwrap()
            .write_to(&mut png, image::ImageFormat::Png).unwrap();
        assert_eq!(decode(png.get_ref()).unwrap().into_raw(), [255, 255, 255, 9, 9, 9]);
    }

    #[test]
    fn garbage_is_an_error() {
        assert!(decode(b"not an image").is_err());
    }
}
