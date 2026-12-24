//! 用已保存的会话对真实 NAS 做只读检查。用法：check <会话文件>

use fnos::{Error, Photos, Session, fetch_fingerprint};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let good: Session = serde_json::from_slice(&std::fs::read(std::env::args().nth(1).ok_or("缺少会话文件")?)?)?;
    println!("证书指纹 {}", fetch_fingerprint(&good.endpoint.url).await?);
    let mut wrong = good.clone();
    wrong.endpoint.cert_sha256 = Some("0".repeat(64));
    let wrong = Photos::new(wrong, |_| ())?.albums().await;
    println!("指纹不符时拒绝连接：{}", matches!(wrong, Err(Error::Certificate)));

    let api = Photos::new(good, |_| ())?;
    let albums = api.albums().await?;
    println!("相册 {} 个", albums.len());
    let t = std::time::Instant::now();
    let gallery = api.gallery().await?;
    println!("图库 {} 项，{:.1}s", gallery.len(), t.elapsed().as_secs_f32());
    println!("缺少缩略图或 UUID 的照片：{}", gallery.iter()
        .filter(|p| p.category == "photo" && (p.medium_url().is_none() || p.small_url().is_none() || p.uuid.is_empty())).count());
    let photos = api.album_photos(albums[0].album_id).await?;
    println!("第一个相册：列表 {} 张，标称 {} 张", photos.len(), albums[0].photo_count);
    let (bytes, kind) = api.image(gallery.iter().find_map(|p| p.medium_url()).ok_or("没有缩略图")?).await?;
    println!("缩略图 {} 字节，{kind}", bytes.len());
    Ok(())
}
