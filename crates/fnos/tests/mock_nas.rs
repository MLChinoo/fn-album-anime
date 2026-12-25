//! 用本地模拟的飞牛服务，走完整的网络流程。

use std::sync::{Arc, Mutex};

use aes::cipher::{BlockModeDecrypt, BlockModeEncrypt, KeyIvInit, block_padding::Pkcs7};
use axum::{Json, Router, extract::Query, http::HeaderMap, routing::{get, post}};
use base64::{Engine, engine::general_purpose::STANDARD as B64};
use fnos::{Album, Endpoint, Error, LoginOutcome, Photos, Session, login, verify_code};
use futures_util::{SinkExt, StreamExt};
use rsa::{Pkcs1v15Encrypt, PrivateKey, pkcs8::{EncodePublicKey, LineEnding}};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio_tungstenite::{accept_async, tungstenite::Message};

const SECRET: &[u8] = b"0123456789abcdef";

fn endpoint(l: &TcpListener) -> Endpoint {
    Endpoint { url: format!("http://{}", l.local_addr().unwrap()), cert_sha256: None }
}

/// 返回地址，以及记录 authToken 是否完成的标志
async fn login_server(twofa: bool) -> (Endpoint, Arc<Mutex<u32>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let (ep, authed) = (endpoint(&listener), Arc::new(Mutex::new(0)));
    let flag = authed.clone();
    let key = PrivateKey::new(&mut rand::rng(), 2048).unwrap();
    tokio::spawn(async move {
        loop {
            let mut ws = accept_async(listener.accept().await.unwrap().0).await.unwrap();
            while let Some(Ok(Message::Text(frame))) = ws.next().await {
                let reply = if !frame.starts_with('{') {
                    let body: Value = serde_json::from_str(&frame[44..]).unwrap();
                    assert_eq!(frame.as_str(), fnos::protocol::signed_frame(SECRET, &body));
                    assert_eq!((&body["token"], &body["si"]), (&json!("TOK"), &json!("SI")));
                    *flag.lock().unwrap() += 1;
                    json!({"result": "succ"})
                } else {
                    let m: Value = serde_json::from_str(&frame).unwrap();
                    if m["req"] == "util.crypto.getRSAPub" {
                        let pem = key.to_public_key().to_public_key_pem(LineEnding::LF).unwrap();
                        json!({"result": "succ", "pub": pem, "si": "SI"})
                    } else {
                        let d = |k: &str| B64.decode(m[k].as_str().unwrap()).unwrap();
                        let k: [u8; 32] = key.decrypt(Pkcs1v15Encrypt, &d("rsa")).unwrap().try_into().unwrap();
                        let iv: [u8; 16] = d("iv").try_into().unwrap();
                        let plain = cbc::Decryptor::<aes::Aes256>::new(&k.into(), &iv.into())
                            .decrypt_padded_vec::<Pkcs7>(&d("aes")).unwrap();
                        let r: Value = serde_json::from_slice(&plain).unwrap();
                        assert_eq!((&r["did"], &r["si"]), (&json!("DID"), &json!("SI")));
                        let is_login = r["req"] == "user.login";
                        if is_login && r["password"] != "密码" {
                            json!({"result": "fail", "errno": 131072, "msg": "密码错误"})
                        } else if is_login && twofa {
                            json!({"result": "succ", "accessToken": "AT", "isBindTwofaSecret": true})
                        } else {
                            if twofa { assert_eq!((&r["code"], &r["accessToken"]), (&json!("123456"), &json!("AT"))); }
                            let s = cbc::Encryptor::<aes::Aes256>::new(&k.into(), &iv.into()).encrypt_padded_vec::<Pkcs7>(SECRET);
                            json!({"result": "succ", "token": "TOK", "longToken": "LT", "secret": B64.encode(s)})
                        }
                    }
                };
                ws.send(Message::text(reply.to_string())).await.unwrap();
            }
        }
    });
    (ep, authed)
}

#[tokio::test]
async fn password_login() {
    let (ep, authed) = login_server(false).await;
    let LoginOutcome::Done(s) = login(&ep, "DID", "u", "密码").await.unwrap() else { panic!() };
    assert_eq!((s.token.as_str(), s.long_token.as_str(), *authed.lock().unwrap()), ("TOK", "LT", 1));
    assert_eq!((B64.decode(&s.secret).unwrap().as_slice(), s.device_id.as_str()), (SECRET, "DID"));
    assert!(!format!("{s:?}").contains("TOK"), "日志里不能出现令牌");
}

#[tokio::test]
async fn two_factor_login() {
    let (ep, authed) = login_server(true).await;
    let LoginOutcome::NeedCode { access_token } = login(&ep, "DID", "u", "密码").await.unwrap() else { panic!() };
    assert_eq!(*authed.lock().unwrap(), 0);
    assert_eq!(verify_code(&ep, "DID", &access_token, "123456").await.unwrap().token, "TOK");
    assert_eq!(*authed.lock().unwrap(), 1);
}

#[tokio::test]
async fn wrong_password() {
    let (ep, _) = login_server(false).await;
    assert!(matches!(login(&ep, "DID", "u", "x").await, Err(Error::Login(m)) if m == "密码错误"));
}

fn session(endpoint: Endpoint) -> Session {
    Session { endpoint, token: "T".into(), long_token: "LT".into(), secret: B64.encode(SECRET), device_id: "DID".into() }
}

/// 令牌失效后的行为：相册接口只认 `T2`，`user.tokenLogin` 用长期令牌换出 `T2`
async fn renewing_server(accept: bool) -> (Endpoint, Arc<Mutex<u32>>) {
    use axum::extract::ws::{Message as Ws, WebSocketUpgrade};
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let (ep, renewals) = (endpoint(&listener), Arc::new(Mutex::new(0)));
    let count = renewals.clone();
    let app = Router::new()
        .route("/p/api/v1/album/list", get(async |h: HeaderMap| {
            let good = h["accesstoken"] == "T2" && h["cookie"].to_str().unwrap().contains("fnos-token=T2;");
            if good { Ok(Json(json!({"code": 0, "data": {"list": [{"id": 1, "name": "a"}]}}))) } else { Err(axum::http::StatusCode::UNAUTHORIZED) }
        }))
        .route("/websocket", get(async move |up: WebSocketUpgrade| up.on_upgrade(async move |mut ws| {
            while let Some(Ok(Ws::Text(frame))) = ws.recv().await {
                let reply = if frame.starts_with('{') {
                    json!({"pub": "unused", "si": "SI"})
                } else {
                    let body: Value = serde_json::from_str(&frame[44..]).unwrap();
                    assert_eq!(frame.as_str(), fnos::protocol::signed_frame(SECRET, &body));
                    assert_eq!((&body["req"], &body["token"], &body["did"], &body["si"]), (&json!("user.tokenLogin"), &json!("LT"), &json!("DID"), &json!("SI")));
                    *count.lock().unwrap() += 1;
                    if accept { json!({"result": "succ", "token": "T2"}) } else { json!({"result": "fail", "errno": 65534}) }
                };
                ws.send(Ws::text(reply.to_string())).await.unwrap();
            }
        })));
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (ep, renewals)
}

#[tokio::test]
async fn expired_token_is_renewed_once_and_saved() {
    let (ep, renewals) = renewing_server(true).await;
    let saved = Arc::new(Mutex::new(vec![]));
    let s = saved.clone();
    let api = Photos::new(session(ep), move |new| s.lock().unwrap().push(new.clone())).unwrap();
    let (a, b, c) = tokio::join!(api.albums(), api.albums(), api.albums());
    assert_eq!(a.unwrap().len() + b.unwrap().len() + c.unwrap().len(), 3);
    assert_eq!(*renewals.lock().unwrap(), 1);
    let saved = saved.lock().unwrap();
    assert_eq!((saved.len(), saved[0].token.as_str(), saved[0].long_token.as_str()), (1, "T2", "LT"));
}

#[tokio::test]
async fn refused_renewal_asks_for_login() {
    let (ep, _) = renewing_server(false).await;
    assert!(matches!(Photos::new(session(ep.clone()), |_| ()).unwrap().albums().await, Err(Error::Unauthorized)));
    // 旧版本保存的会话没有 secret
    let old = Session { secret: String::new(), ..session(ep) };
    assert!(matches!(Photos::new(old, |_| ()).unwrap().albums().await, Err(Error::Unauthorized)));
}

async fn photos(app: Router) -> Photos {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let session = Session { long_token: String::new(), ..session(endpoint(&listener)) }; // 不能续期
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    Photos::new(session, |_| ()).unwrap()
}

type Q = Query<std::collections::HashMap<String, String>>;

#[tokio::test]
async fn pages_until_short_page() {
    let api = photos(Router::new().route("/p/api/v1/album/photos", get(async |h: HeaderMap, q: Q| {
        assert!(h["authx"].to_str().unwrap().starts_with("nonce=") && h["accesstoken"] == "T");
        let (o, l): (i64, i64) = (q["offset"].parse().unwrap(), q["limit"].parse().unwrap());
        Json(json!({"code": 0, "data": {"list": (o..(o + l).min(1234)).map(|i| json!({"id": i})).collect::<Vec<_>>()}}))
    }))).await;
    assert_eq!(api.album_photos(1).await.unwrap(), (0..1234).collect());
}

#[tokio::test]
async fn ignored_offset_does_not_loop() {
    let api = photos(Router::new().route("/p/api/v1/album/photos",
        get(async |q: Q| Json(json!({"code": 0, "data": (0..q["limit"].parse().unwrap()).map(|i: i64| json!({"photoId": i})).collect::<Vec<_>>()}))))).await;
    assert_eq!(api.album_photos(1).await.unwrap(), (0..500).collect());
}

#[tokio::test]
async fn list_shapes() {
    let of = async |v: &'static str| photos(Router::new().route("/p/api/v1/album/list", get(async move || v))).await.albums().await;
    for empty in [r#"{"code":0}"#, r#"{"code":0,"data":null}"#, r#"{"code":0,"data":{"list":null}}"#, r#"{"code":0,"data":{"total":0}}"#, r#"{"code":0,"data":[]}"#] {
        assert!(of(empty).await.unwrap().is_empty(), "{empty}");
    }
    let a = of(r#"{"msg":"", "data": {"total": 1, "list": [{"albumId": 7, "albumName": "初音 \u672a来", "photoCount": 3, "x": [1]}]}, "code": 0}"#).await.unwrap();
    assert_eq!((a[0].album_id, a[0].album_name.as_str(), a[0].photo_count), (7, "初音 未来", 3));
    for bad in ["<html>", r#"{"code":0,"data":{"list":[{"name":"没有编号"}]}}"#, r#"{"code":0,"data":"x"}"#] {
        assert!(matches!(of(bad).await, Err(Error::Protocol(_))), "{bad}");
    }
    // 出错时 data 的格式不定
    assert!(matches!(of(r#"{"code":5,"msg":"不行","data":"x"}"#).await, Err(Error::Api { code: 5, msg }) if msg == "不行"));
}

#[tokio::test]
async fn incomplete_gallery_is_an_error() {
    let api = photos(Router::new()
        .route("/p/api/v1/gallery/timeline", get(async || Json(json!({"code": 0, "data": {"list": [{"year": 2026, "itemCount": 100}]}}))))
        .route("/p/api/v1/gallery/getList", get(async || Json(json!({"code": 0, "data": {"list": [{"id": 1}]}}))))).await;
    assert!(matches!(api.gallery().await, Err(Error::Protocol(_))));
}

#[tokio::test]
async fn errors_are_distinguished() {
    use axum::http::StatusCode;
    let of = async |s: StatusCode, v: Value| photos(Router::new()
        .route("/p/api/v1/album/list", get(async move || (s, Json(v))))).await.albums().await.unwrap_err();
    assert!(matches!(of(StatusCode::OK, json!({"code": 5, "msg": "invalid sign"})).await, Error::Api { code: 5, .. }));
    assert!(matches!(of(StatusCode::UNAUTHORIZED, json!({})).await, Error::Unauthorized));
    assert!(matches!(of(StatusCode::BAD_GATEWAY, json!({})).await, Error::Network(_)));
    assert!(matches!(of(StatusCode::OK, json!({"ok": 1})).await, Error::Protocol(_)));
}

#[tokio::test]
async fn add_sends_numeric_ids() {
    let seen = Arc::new(Mutex::new(Value::Null));
    let s = seen.clone();
    let api = photos(Router::new().route("/p/api/v1/gallery/addTo/album", post(async move |Json(v): Json<Value>| {
        *s.lock().unwrap() = v;
        Json(json!({"code": 0, "data": null}))
    }))).await;
    api.add_to_album(&Album { album_id: 7, album_name: "初音".into(), photo_count: 0, poster_url: String::new() }, &[1, 2]).await.unwrap();
    assert_eq!(*seen.lock().unwrap(), json!({"ids": [1, 2], "album_id": 7, "album_name": "初音"}));
}

#[tokio::test]
async fn image_refuses_other_hosts() {
    let api = photos(Router::new()).await;
    for u in ["https://evil.test/x.jpg", "//evil.test/x.jpg"] {
        assert!(matches!(api.image(u).await, Err(Error::Protocol(m)) if m.contains("拒绝")));
    }
}
