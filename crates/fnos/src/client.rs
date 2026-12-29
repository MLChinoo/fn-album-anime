use std::collections::{BTreeMap, HashSet};
use std::sync::{Arc, RwLock};
use std::time::Duration;

use reqwest::{RequestBuilder, Response, StatusCode, Url, header};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::value::RawValue;
use serde_json::{Value, json};

use crate::protocol::{authx_get, authx_post, sorted_query};
use crate::{Error, Result, Session, login, tls};

const API: &str = "/p/api/v1";
/// 每页读多少张照片
const PAGE: usize = 500;

/// 年、月、日
pub type Date = (i32, u32, u32);

/// 和上次读到的不完全相同，就说明相册有变化
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Album {
    #[serde(alias = "id")]
    pub album_id: i64,
    #[serde(alias = "name")]
    pub album_name: String,
    #[serde(default)]
    pub photo_count: i64,
    #[serde(default, deserialize_with = "number")]
    pub video_count: i64,
    /// 里面的照片最近一次增减的时间
    #[serde(default, deserialize_with = "number")]
    pub mod_time: i64,
    /// 封面图片的地址，和照片的小缩略图一样是 /p/api/v1/stream/p/t/{编号}/s/{uuid}。没有封面时为空
    #[serde(default, deserialize_with = "text")]
    pub poster_url: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Photo {
    #[serde(alias = "photoId")]
    pub id: i64,
    #[serde(default, rename = "photoUUID")]
    pub uuid: String,
    /// `photo` 或 `video`
    #[serde(default)]
    pub category: String,
    #[serde(default)]
    pub file_type: String,
    #[serde(default)]
    pub file_name: String,
    /// `YYYY:MM:DD HH:mm:ss`
    #[serde(default)]
    pub date_time: String,
    /// 原图的宽、高和字节数；飞牛没有给出时为 0
    #[serde(default, deserialize_with = "number")]
    pub width: i64,
    #[serde(default, deserialize_with = "number")]
    pub height: i64,
    #[serde(default, deserialize_with = "number")]
    pub file_size: i64,
    /// 非 0 表示动态照片，删除时会连同动态部分一起删掉
    #[serde(default, deserialize_with = "number")]
    pub is_live: i64,
    #[serde(default, rename = "thumbnailStatus")]
    pub thumbnail: ThumbnailStatus,
    #[serde(default)]
    additional: Additional,
}

/// 飞牛有没有生成好缩略图
#[derive(Debug, Clone, Copy, Default, PartialEq, Deserialize)]
#[serde(from = "Value")]
pub enum ThumbnailStatus {
    /// 已生成；飞牛没说明时也当作已生成
    #[default]
    Ready,
    /// 还没有生成，或者正在生成
    Pending,
    Failed,
    /// 飞牛不支持这种格式
    Unsupported,
}

impl From<Value> for ThumbnailStatus {
    fn from(v: Value) -> Self {
        match v.as_i64() {
            Some(-1 | 2) => Self::Pending,
            Some(3) => Self::Failed,
            Some(0) => Self::Unsupported,
            _ => Self::Ready,
        }
    }
}

/// 只用于显示的文字：格式不符时当作没有，不影响同步
fn text<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<String, D::Error> {
    Ok(Value::deserialize(d)?.as_str().unwrap_or_default().to_owned())
}

/// 只用于显示和排序的数字：格式不符时当作没有，不影响同步
fn number<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<i64, D::Error> {
    let v = Value::deserialize(d)?;
    Ok(v.as_i64().or_else(|| v.as_bool().map(i64::from)).or_else(|| v.as_str()?.parse().ok()).unwrap_or(0).max(0))
}

#[derive(Debug, Clone, Default, Deserialize)]
struct Additional {
    #[serde(default)]
    thumbnail: Thumbnail,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Thumbnail {
    m_url: Option<String>,
    s_url: Option<String>,
}

impl Photo {
    /// 识别用的中等尺寸缩略图（相对地址）。没生成好时没有
    pub fn medium_url(&self) -> Option<&str> {
        self.usable(&self.additional.thumbnail.m_url)
    }

    /// 没生成好时，飞牛也可能给出地址，但读不出图
    fn usable<'a>(&self, url: &'a Option<String>) -> Option<&'a str> {
        url.as_deref().filter(|s| !s.is_empty() && !matches!(self.thumbnail, ThumbnailStatus::Pending | ThumbnailStatus::Failed))
    }

    /// 由缩略图地址得到原图地址
    pub fn original_url(medium_url: &str) -> Option<String> {
        let (head, uuid) = medium_url.rsplit_once("/m/")?;
        (!uuid.contains('/')).then(|| format!("{head}/o/{uuid}"))
    }

    pub fn small_url(&self) -> Option<&str> {
        self.usable(&self.additional.thumbnail.s_url)
    }
}

/// 只需要照片编号时用
#[derive(Deserialize)]
struct Id {
    #[serde(alias = "photoId")]
    id: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TimelineDay {
    year: i32,
    #[serde(default)]
    month: u32,
    #[serde(default)]
    day: u32,
    item_count: usize,
}

/// 令牌失效时会自动续期并重试一次，调用方只在续期也失败时收到 [`Error::Unauthorized`]。
#[derive(Clone)]
pub struct Photos(Arc<Inner>);

struct Inner {
    http: reqwest::Client,
    base: Url,
    session: RwLock<Session>,
    renewing: tokio::sync::Mutex<()>,
    on_renew: Box<dyn Fn(&Session) + Send + Sync>,
}

impl Photos {
    /// `on_renew` 在换到新令牌后调用，用来保存新会话。
    pub fn new(session: Session, on_renew: impl Fn(&Session) + Send + Sync + 'static) -> Result<Self> {
        let url = &session.endpoint.url;
        let base = Url::parse(url).map_err(|e| Error::Network(format!("地址无效：{e}")))?;
        let mut headers = header::HeaderMap::new();
        for (k, v) in [("origin", url.clone()), ("referer", format!("{url}/p/"))] {
            headers.insert(k, header_value(&v)?);
        }
        let http = reqwest::Client::builder()
            .tls_backend_preconfigured(tls::client_config(&session.endpoint)?)
            .default_headers(headers)
            .user_agent("Mozilla/5.0 fn-album-anime")
            .redirect(reqwest::redirect::Policy::none()) // 不把令牌带去别处
            .no_proxy()
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(60))
            .build()?;
        Ok(Self(Arc::new(Inner { http, base, session: RwLock::new(session), renewing: Default::default(), on_renew: Box::new(on_renew) })))
    }

    async fn send(&self, request: RequestBuilder) -> Result<Response> {
        let retry = request.try_clone();
        let session = self.0.session.read().unwrap().clone();
        let r = authorize(request, &session)?.send().await?;
        if r.status() != StatusCode::UNAUTHORIZED {
            return Ok(r);
        }
        self.renew(&session.token).await?;
        let session = self.0.session.read().unwrap().clone();
        Ok(authorize(retry.ok_or(Error::Unauthorized)?, &session)?.send().await?)
    }

    /// 同时有多个请求失效时，只续期一次。
    async fn renew(&self, rejected_token: &str) -> Result<()> {
        let _one = self.0.renewing.lock().await;
        let old = self.0.session.read().unwrap().clone();
        if old.token == rejected_token {
            let new = login::renew(&old).await?;
            (self.0.on_renew)(&new);
            *self.0.session.write().unwrap() = new;
        }
        Ok(())
    }

    /// 是不是同一次登录。重新登录、换了 NAS 都不是
    pub fn same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    fn url(&self, path: &str) -> Result<Url> {
        let url = self.0.base.join(path).map_err(|e| Error::Protocol(e.to_string()))?;
        if url.origin() != self.0.base.origin() {
            return Err(Error::Protocol("地址不在 NAS 上，拒绝访问".into()));
        }
        Ok(url)
    }

    /// 读取一个列表
    async fn get<T: DeserializeOwned>(&self, path: &str, params: &[(&str, String)]) -> Result<Vec<T>> {
        let query = sorted_query(params);
        let mut url = self.url(path)?;
        url.set_query((!query.is_empty()).then_some(&query));
        items(data(path, &read(self.send(self.0.http.get(url).header("authx", authx_get(path, &query))).await?).await?)?)
    }

    /// 翻页直到不足一页；按 id 去重，也防止服务端忽略 offset 时死循环。
    async fn pages<T: DeserializeOwned>(&self, path: &str, params: &[(&str, String)], id: fn(&T) -> i64) -> Result<Vec<T>> {
        let (mut out, mut seen, mut offset) = (Vec::new(), HashSet::new(), 0);
        loop {
            let mut query = params.to_vec();
            query.extend([("offset", offset.to_string()), ("limit", PAGE.to_string())]);
            let batch: Vec<T> = self.get(path, &query).await?;
            let (got, before) = (batch.len(), out.len());
            offset += got;
            out.extend(batch.into_iter().filter(|p| seen.insert(id(p))));
            if got < PAGE || out.len() == before {
                return Ok(out);
            }
        }
    }

    pub async fn albums(&self) -> Result<Vec<Album>> {
        self.get(&format!("{API}/album/list"), &[
            ("sort_direction", "desc".into()), ("sort_by", "date_time".into()),
            ("offset", "0".into()), ("limit", "1000".into()),
        ]).await
    }

    /// 相册里的照片编号
    pub async fn album_photos(&self, album_id: i64) -> Result<HashSet<i64>> {
        let photos = self.pages(&format!("{API}/album/photos"), &[
            ("album_id", album_id.to_string()), ("sort_by", "date_time".into()), ("sort_direction", "desc".into()),
        ], |p: &Id| p.id).await?;
        Ok(photos.into_iter().map(|p| p.id).collect())
    }

    /// 图库里每天有多少项（含视频）。飞牛按北京时间分天，在别的时区拍的照片可能算在前后一天
    pub async fn timeline(&self) -> Result<BTreeMap<Date, usize>> {
        let mut out = BTreeMap::new();
        for d in self.get::<TimelineDay>(&format!("{API}/gallery/timeline"), &[]).await? {
            *out.entry((d.year, d.month, d.day)).or_default() += d.item_count;
        }
        Ok(out)
    }

    /// 图库里某一天的照片和视频，分天的方式和 [`Self::timeline`] 一样
    pub async fn day(&self, day: Date) -> Result<Vec<Photo>> {
        self.between(day, day, |p: &Photo| p.id).await
    }

    async fn between<T: DeserializeOwned>(&self, first: Date, last: Date, id: fn(&T) -> i64) -> Result<Vec<T>> {
        let text = |(y, m, d): Date, time: &str| format!("{y:04}:{m:02}:{d:02} {time}");
        self.pages(&format!("{API}/gallery/getList"), &[
            ("start_time", text(first, "00:00:00")), ("end_time", text(last, "23:59:59")), ("mode", "index".into()),
        ], id).await
    }

    /// 整个图库（含视频）
    pub async fn gallery(&self) -> Result<Vec<Photo>> {
        self.everything(|p: &Photo| p.id).await
    }

    /// 整个图库的编号（含视频）
    pub async fn gallery_ids(&self) -> Result<HashSet<i64>> {
        Ok(self.everything(|p: &Id| p.id).await?.into_iter().map(|p| p.id).collect())
    }

    /// 数量与时间线不符时报错，避免把读漏的照片误当成已删除。
    async fn everything<T: DeserializeOwned>(&self, id: fn(&T) -> i64) -> Result<Vec<T>> {
        let days = self.timeline().await?;
        let total: usize = days.values().sum();
        let (Some((first, _)), Some((last, _))) = (days.first_key_value(), days.last_key_value()) else { return Ok(vec![]) };
        let photos = self.between((first.0, 1, 1), (last.0, 12, 31), id).await?;
        // 读取期间可能有新照片入库，允许少量出入
        if photos.len() + total / 100 + 20 < total {
            return Err(Error::Protocol(format!("图库应有 {total} 项，只读到 {} 项", photos.len())));
        }
        Ok(photos)
    }

    /// 下载缩略图，返回（内容，类型）
    pub async fn image(&self, relative_url: &str) -> Result<(Vec<u8>, String)> {
        let url = self.url(relative_url)?;
        let authx = authx_get(url.path(), url.query().unwrap_or_default());
        let r = self.send(self.0.http.get(url).header("authx", authx)).await?;
        check_status(&r)?;
        let kind = r.headers().get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or_default().to_owned();
        if !kind.starts_with("image/") {
            return Err(Error::Protocol("缩略图不是图片".into()));
        }
        Ok((r.bytes().await?.to_vec(), kind))
    }

    /// 读取原图。可能有几十 MB，所以边读边转交，不整个放进内存。
    pub async fn original(&self, relative_url: &str) -> Result<Response> {
        let url = self.url(relative_url)?;
        let authx = authx_get(url.path(), url.query().unwrap_or_default());
        let r = self.send(self.0.http.get(url).header("authx", authx)).await?;
        check_status(&r)?;
        Ok(r)
    }

    /// 新建普通相册并放入照片。重名会被飞牛拒绝。只能在用户确认之后调用。
    pub async fn create_album(&self, name: &str, photo_ids: &[i64]) -> Result<()> {
        self.post("album/create", json!({"album_name": name, "ids": photo_ids, "displayType": 1, "category": 0})).await
    }

    /// 写入操作：只能在用户确认之后调用。
    pub async fn add_to_album(&self, album: &Album, photo_ids: &[i64]) -> Result<()> {
        // id 必须是数字，传字符串会被拒绝
        self.post("gallery/addTo/album", json!({"ids": photo_ids, "album_id": album.album_id, "album_name": album.album_name})).await
    }

    /// 移到飞牛相册自带的回收站：文件仍在原处，30 天后由飞牛连同文件彻底删除。只能在用户确认之后调用。
    pub async fn recycle(&self, photo_ids: &[i64]) -> Result<()> {
        self.post("recycle-bin/add", json!({"ids": photo_ids})).await
    }

    /// 从回收站还原
    pub async fn restore(&self, photo_ids: &[i64]) -> Result<()> {
        self.post("recycle-bin/restore", json!({"ids": photo_ids})).await
    }

    async fn post(&self, path: &str, body: Value) -> Result<()> {
        let (path, body) = (format!("{API}/{path}"), body.to_string());
        let r = self.send(self.0.http.post(self.url(&path)?)
            .header("authx", authx_post(&path, &body))
            .header(header::CONTENT_TYPE, "application/json")
            .body(body)).await?;
        data(&path, &read(r).await?).map(drop)
    }
}

fn header_value(v: &str) -> Result<header::HeaderValue> {
    header::HeaderValue::from_str(v).map_err(|_| Error::Protocol("请求头内容无效".into()))
}

fn authorize(request: RequestBuilder, s: &Session) -> Result<RequestBuilder> {
    let mut cookie = format!("fnos-token={0}; language=zh-CN; Trim-MC-token={0}", s.token);
    if !s.long_token.is_empty() {
        cookie += &format!("; fnos-long-token={}", s.long_token);
    }
    let secret = |v: &str| header_value(v).map(|mut v| { v.set_sensitive(true); v });
    Ok(request.header(header::COOKIE, secret(&cookie)?).header("accesstoken", secret(&s.token)?))
}

fn check_status(r: &Response) -> Result<()> {
    match r.status() {
        StatusCode::OK => Ok(()),
        StatusCode::UNAUTHORIZED => Err(Error::Unauthorized),
        s if s.is_server_error() => Err(Error::Network(format!("HTTP {s}"))),
        s => Err(Error::Protocol(format!("{} 返回 HTTP {s}", r.url().path()))),
    }
}

async fn read(r: Response) -> Result<impl AsRef<[u8]>> {
    check_status(&r)?;
    Ok(r.bytes().await?)
}

/// 取出响应里的 `data`。先不解析它的内容：出错时格式不定，成功时可能很大
fn data<'a>(path: &str, body: &'a impl AsRef<[u8]>) -> Result<Option<&'a RawValue>> {
    #[derive(Deserialize)]
    struct Reply<'a> {
        #[serde(default)]
        code: Value,
        #[serde(default)]
        msg: Value,
        #[serde(borrow)]
        data: Option<&'a RawValue>,
    }
    let r: Reply = serde_json::from_slice(body.as_ref()).map_err(|_| Error::Protocol(format!("{path} 返回的不是 JSON")))?;
    match r.code.as_i64() {
        Some(0) => Ok(r.data),
        Some(code) => Err(Error::Api { code, msg: r.msg.as_str().unwrap_or_default().into() }),
        None => Err(Error::Protocol(format!("{path} 响应缺少 code"))),
    }
}

/// 列表可能在 `list` 里，也可能直接就是 `data`；空相册是 null
fn items<T: DeserializeOwned>(data: Option<&RawValue>) -> Result<Vec<T>> {
    #[derive(Deserialize)]
    struct Page<T> {
        list: Option<Vec<T>>,
    }
    let Some(data) = data.map(RawValue::get) else { return Ok(vec![]) };
    let list = if data.starts_with('{') { serde_json::from_str(data).map(|p: Page<T>| p.list) } else { serde_json::from_str(data) };
    Ok(list.map_err(|e| Error::Protocol(format!("列表格式不符：{e}")))?.unwrap_or_default())
}
