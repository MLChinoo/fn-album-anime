//! 标定查重：用真实缩略图自动生成改动图，统计找回率和分档。
//! 用法：cargo run --release -p recognize --example similar -- 图片目录 [改动图抽样间隔，0 为不做] [线程数] [最多几张]
use std::collections::BTreeMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::time::Instant;

use image::{ImageEncoder, RgbImage, codecs::jpeg::JpegEncoder, imageops};
use recognize::similar::{Kind, Print, align, compare};

struct Rng(u64);
impl Rng {
    fn f(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 40) as f32 / (1u64 << 24) as f32
    }
}

fn jpeg(i: &RgbImage, q: u8) -> RgbImage {
    let mut out = vec![];
    JpegEncoder::new_with_quality(&mut out, q).write_image(i, i.width(), i.height(), image::ExtendedColorType::Rgb8).unwrap();
    recognize::decode(&out).unwrap()
}

fn scale(i: &RgbImage, k: f32) -> RgbImage {
    imageops::resize(i, (i.width() as f32 * k) as u32, (i.height() as f32 * k) as u32, imageops::FilterType::CatmullRom)
}

fn crop(i: &RgbImage, p: f32, r: &mut Rng) -> RgbImage {
    let (w, h) = (i.width() as f32, i.height() as f32);
    let c = [r.f() * p, r.f() * p, r.f() * p, r.f() * p];
    let (x, y) = ((w * c[0]) as u32, (h * c[1]) as u32);
    imageops::crop_imm(i, x, y, (w * (1.0 - c[2])) as u32 - x, (h * (1.0 - c[3])) as u32 - y).to_image()
}

/// 把一小块换成同图别处的内容，模拟差分图。返回改动处实际的平均色差
fn patch(i: &RgbImage, area: f32, strength: f32, r: &mut Rng) -> Option<RgbImage> {
    let (w, h) = i.dimensions();
    let side = ((w * h) as f32 * area).sqrt() as u32;
    for _ in 0..12 {
        let mut at = || ((r.f() * (w - side) as f32) as u32, (r.f() * (h - side) as f32) as u32);
        let (from, to) = (at(), at());
        let mut out = i.clone();
        let mut change = 0u64;
        for y in 0..side {
            for x in 0..side {
                let p = *i.get_pixel(from.0 + x, from.1 + y);
                let old = i.get_pixel(to.0 + x, to.1 + y);
                change += (0..3).map(|c| p[c].abs_diff(old[c]) as u64).max().unwrap();
                let mix = |c: usize| (p[c] as f32 * strength + old[c] as f32 * (1.0 - strength)) as u8;
                out.put_pixel(to.0 + x, to.1 + y, image::Rgb([mix(0), mix(1), mix(2)]));
            }
        }
        if change / (side * side) as u64 >= 25 {
            return Some(out); // 人眼看得出的改动
        }
    }
    None
}

/// 只改颜色、不改亮度的一小块，例如差分图里瞳色不同
fn recolor(i: &RgbImage, area: f32, r: &mut Rng) -> RgbImage {
    let (w, h) = i.dimensions();
    let side = ((w * h) as f32 * area).sqrt() as u32;
    let (x0, y0) = ((r.f() * (w - side) as f32) as u32, (r.f() * (h - side) as f32) as u32);
    let mut out = i.clone();
    for (x, y) in (y0..y0 + side).flat_map(|y| (x0..x0 + side).map(move |x| (x, y))) {
        let p = i.get_pixel(x, y).0.map(|v| v as f32);
        // 红绿反向变化，亮度基本不变
        out.put_pixel(x, y, image::Rgb([(p[0] + 40.0) as u8, (p[1] - 20.4).max(0.0) as u8, p[2] as u8]));
    }
    out
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let every: usize = args.get(2).map_or(20, |v| v.parse().unwrap());
    let threads: usize = args.get(3).map_or(4, |v| v.parse().unwrap());
    let mut files: Vec<_> = std::fs::read_dir(&args[1]).unwrap().flatten().map(|e| e.path()).collect();
    files.sort();
    files.truncate(args.get(4).map_or(usize::MAX, |v| v.parse().unwrap()));
    if every > 0 { files = files.into_iter().step_by(every).collect(); }
    let next = AtomicUsize::new(0);
    let prints = Mutex::new(BTreeMap::new());
    let rows = Mutex::new(Vec::<(String, bool, Option<recognize::similar::Likeness>)>::new());
    let start = Instant::now();
    let took = Mutex::new((0f32, 0f32, 0usize, 0f32, 0usize));
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| loop {
                let n = next.fetch_add(1, Relaxed);
                let Some(f) = files.get(n) else { break };
                let bytes = std::fs::read(f).unwrap();
                let t = Instant::now();
                let Ok(img) = recognize::decode(&bytes) else { continue };
                let decoded = t.elapsed().as_secs_f32();
                let print = Print::new(&img).unwrap();
                assert_eq!(Print::from_bytes(&print.to_bytes()).unwrap(), print);
                { let mut k = took.lock().unwrap(); k.0 += decoded; k.1 += t.elapsed().as_secs_f32() - decoded; k.2 += 1; }
                if every > 0 {
                    let mut r = Rng(n as u64 * 7919 + 1);
                    let mut list: Vec<(String, Option<RgbImage>)> = vec![
                        ("缩小50%".into(), Some(jpeg(&scale(&img, 0.5), 90))), ("缩小25%".into(), Some(jpeg(&scale(&img, 0.25), 85))),
                        ("压缩q30".into(), Some(jpeg(&img, 30))), ("缩小70%再q50".into(), Some(jpeg(&scale(&img, 0.7), 50))),
                    ];
                    for p in [0.05, 0.1, 0.2, 0.3] { list.push((format!("裁剪{p}"), Some(jpeg(&crop(&img, p, &mut r), 88)))); }
                    for p in [0.001, 0.003, 0.01] { list.push((format!("淡改动{p}"), patch(&img, p, 0.4, &mut r).map(|i| jpeg(&i, 88)))); }
                    for p in [0.001, 0.01, 0.03, 0.1] { list.push((format!("局部改动{p}"), patch(&img, p, 1.0, &mut r).map(|i| jpeg(&i, 88)))); }
                    for p in [0.001, 0.003, 0.01] { list.push((format!("只改颜色{p}"), Some(jpeg(&recolor(&img, p, &mut r), 88)))); }
                    for p in [0.003, 0.01] { list.push((format!("局部改动{p}+缩小50%"), patch(&img, p, 1.0, &mut r).map(|i| jpeg(&scale(&i, 0.5), 80)))); }
                    for (name, v) in list {
                        let Some(v) = v else { continue };
                        let p = Print::new(&v).unwrap();
                        let t = Instant::now();
                        let m = align(&print, &p).unwrap();
                        let l = m.and_then(|(first, r)| if first { compare(&img, &v, r) } else { compare(&v, &img, r) }.unwrap());
                        { let mut k = took.lock().unwrap(); k.3 += t.elapsed().as_secs_f32(); k.4 += 1; }
                        rows.lock().unwrap().push((name, m.is_some(), l));
                    }
                }
                prints.lock().unwrap().insert(n, print);
            });
        }
    });
    let k = took.into_inner().unwrap();
    println!("{} 张，{:.0} 秒；每张解码 {:.1} ms，指纹 {:.1} ms；对齐+核对 {:.1} ms", k.2, start.elapsed().as_secs_f32(), 1e3 * k.0 / k.2 as f32, 1e3 * k.1 / k.2 as f32, 1e3 * k.3 / k.4.max(1) as f32);
    let mut by: BTreeMap<String, Vec<_>> = BTreeMap::new();
    for (n, a, l) in rows.into_inner().unwrap() { by.entry(n).or_default().push((a, l)); }
    for (name, v) in &by {
        let n = v.len() as f32;
        let pct = |f: &dyn Fn(&(bool, Option<recognize::similar::Likeness>)) -> bool| 100.0 * v.iter().filter(|x| f(x)).count() as f32 / n;
        let kind = |k: Kind| pct(&|x| x.1.is_some_and(|l| l.kind == k));
        let mut worst: Vec<f32> = v.iter().filter_map(|x| x.1.map(|l| l.worst)).collect();
        worst.sort_by(f32::total_cmp);
        let mut score: Vec<f32> = v.iter().filter_map(|x| x.1.map(|l| l.score)).collect();
        score.sort_by(f32::total_cmp);
        let q = |v: &[f32], p: f32| v.get(((v.len().max(1) - 1) as f32 * p) as usize).copied().unwrap_or(f32::NAN);
        println!("{name:<22} n={n:<4} 对齐 {:5.1}% 找回 {:5.1}% 相同 {:5.1}% 裁剪 {:5.1}% 局部 {:5.1}% | 最差块 {:.1}/{:.1}/{:.1}/{:.1}/{:.1} | 相似度 {:.3}/{:.3}",
            pct(&|x| x.0), pct(&|x| x.1.is_some()), kind(Kind::Same), kind(Kind::Cropped), kind(Kind::Different),
            q(&worst, 0.0), q(&worst, 0.05), q(&worst, 0.5), q(&worst, 0.95), q(&worst, 1.0), q(&score, 0.0), q(&score, 0.5));
    }
    // 真实图片两两比较
    let prints: Vec<_> = prints.into_inner().unwrap().into_iter().collect();
    let keys: Vec<_> = prints.iter().map(|p| p.1.key()).collect();
    let t = Instant::now();
    let mut pairs = vec![];
    for i in 0..keys.len() { for j in 0..i { if keys[i].may_match(&keys[j]) { pairs.push((i, j)); } } }
    println!("{} 对，单线程筛选 {:.1} 秒，候选 {} 对", keys.len() * (keys.len() - 1) / 2, t.elapsed().as_secs_f32(), pairs.len());
    let t = Instant::now();
    let hits: Vec<_> = pairs.iter().filter_map(|&(i, j)| align(&prints[i].1, &prints[j].1).unwrap().map(|m| (i, j, m))).collect();
    println!("单线程对齐 {:.1} 秒，留下 {} 对", t.elapsed().as_secs_f32(), hits.len());
    // 只看文件名含 ONLY 的配对，用来核对自备的改动图
    let only = std::env::var("ONLY").unwrap_or_default();
    let named = |n: usize| files[prints[n].0].to_string_lossy().contains(&only);
    for (i, j, (first, r)) in hits.into_iter().filter(|h| named(h.0) || named(h.1)).take(300) {
        let open = |n: usize| recognize::decode(&std::fs::read(&files[prints[n].0]).unwrap()).unwrap();
        let (a, b) = if first { (open(i), open(j)) } else { (open(j), open(i)) };
        println!("{:?} {:?} {:?}", files[prints[i].0].file_stem().unwrap(), files[prints[j].0].file_stem().unwrap(), compare(&a, &b, r).unwrap());
    }
}
