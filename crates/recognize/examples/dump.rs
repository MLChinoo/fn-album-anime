//! 对目录里的每张图输出识别结果（JSON Lines），用于和 Python 版对比。
//! 用法：dump <模型目录> <libonnxruntime.so> <图片目录> <输出文件> <线程数> [分片序号 分片总数]

use std::io::Write;
use std::path::Path;
use std::time::Instant;

fn main() -> anyhow::Result<()> {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let (shard, shards) = if a.len() > 6 { (a[5].parse()?, a[6].parse()?) } else { (0, 1) };
    let runtime = recognize::Runtime::load(a[1].as_ref())?;
    let mut models = recognize::Models::load(&runtime, |f| Path::new(&a[0]).join(f), a[4].parse()?)?;
    let mut files: Vec<_> = std::fs::read_dir(&a[2])?.map(|e| e.map(|e| e.path())).collect::<Result<_, _>>()?;
    files.sort();
    let mut out = std::io::BufWriter::new(std::fs::File::create(&a[3])?);
    let (start, mut n) = (Instant::now(), 0);
    for f in files.iter().skip(shard).step_by(shards) {
        let image = recognize::decode(&std::fs::read(f)?)?;
        let line = serde_json::json!({
            "id": f.file_stem().unwrap().to_string_lossy(),
            "anime": models.anime_score(&image)?,
            "people": models.people(&image)?,
        });
        writeln!(out, "{line}")?;
        n += 1;
    }
    let status = std::fs::read_to_string("/proc/self/status")?;
    let peak = status.lines().find(|l| l.starts_with("VmHWM")).unwrap_or_default();
    eprintln!("{n} 张，每张 {:.2}s，{peak}", start.elapsed().as_secs_f32() / n.max(1) as f32);
    Ok(())
}
