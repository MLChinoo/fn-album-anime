//! WebSocket 登录：取公钥 → 加密登录 →（两步验证）→ authToken。

use std::sync::Arc;
use std::time::Duration;

use base64::{Engine, engine::general_purpose::STANDARD as B64};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::{self, Message};
use tokio_tungstenite::{Connector, MaybeTlsStream, WebSocketStream, connect_async_tls_with_config};

use crate::protocol::{LoginCipher, request_id, signed_frame};
use crate::{Endpoint, Error, Result, Session, tls};

const DEVICE_NAME: &str = "fn-album-anime";

pub enum LoginOutcome {
    Done(Session),
    /// 密码正确，还需要两步验证码；拿着它尽快调用 [`verify_code`]
    NeedCode { access_token: String },
}

/// `device_id` 要长期保存：飞牛靠它识别“信任的设备”。
pub async fn login(endpoint: &Endpoint, device_id: &str, user: &str, password: &str) -> Result<LoginOutcome> {
    let (reply, session) = exchange(endpoint, device_id, json!({
        "req": "user.login", "user": user, "password": password, "stay": true,
    })).await?;
    if let Some(session) = session {
        return Ok(LoginOutcome::Done(session));
    }
    match text(&reply, "accessToken") {
        Some(access_token) if reply["isBindTwofaSecret"] == true => Ok(LoginOutcome::NeedCode { access_token }),
        Some(_) => Err(Error::Login("该账号需要先在飞牛网页端绑定两步验证".into())),
        None => Err(rejected(&reply)),
    }
}

pub async fn verify_code(endpoint: &Endpoint, device_id: &str, access_token: &str, code: &str) -> Result<Session> {
    let (reply, session) = exchange(endpoint, device_id, json!({
        "req": "user.2fa.loginVerify", "code": code, "isTrustedDevice": true, "accessToken": access_token, "stay": 1,
    })).await?;
    session.ok_or_else(|| rejected(&reply))
}

fn text(v: &Value, key: &str) -> Option<String> {
    match &v[key] {
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn rejected(reply: &Value) -> Error {
    Error::Login(text(reply, "msg").unwrap_or_else(|| "没有返回令牌".into()))
}

/// 用长期令牌换新令牌，不需要密码。网页端在令牌失效后也是这样做的。
pub(crate) async fn renew(old: &Session) -> Result<Session> {
    let secret = B64.decode(&old.secret).unwrap_or_default();
    if old.long_token.is_empty() || secret.is_empty() {
        return Err(Error::Unauthorized); // 旧版本保存的会话，缺少续期所需的内容
    }
    let mut link = Link::open(&old.endpoint).await?;
    let reply = link.call(signed_frame(&secret, &json!({
        "req": "user.tokenLogin", "reqid": request_id(2), "token": old.long_token,
        "deviceType": "Browser", "deviceName": DEVICE_NAME, "did": old.device_id, "si": link.si,
    }))).await.map_err(|e| if matches!(e, Error::Login(_)) { Error::Unauthorized } else { e })?;
    Ok(Session {
        token: text(&reply, "token").ok_or(Error::Unauthorized)?,
        long_token: text(&reply, "longToken").unwrap_or_else(|| old.long_token.clone()),
        ..old.clone()
    })
}

/// 加密登录请求并完成令牌激活
async fn exchange(endpoint: &Endpoint, device_id: &str, mut payload: Value) -> Result<(Value, Option<Session>)> {
    let mut link = Link::open(endpoint).await?;
    let cipher = LoginCipher::new(&link.public_key)?;
    for (k, v) in [("reqid", request_id(2)), ("deviceType", "Browser".into()), ("deviceName", DEVICE_NAME.into()),
                   ("did", device_id.into()), ("si", link.si.clone())] {
        payload[k] = v.into();
    }
    let reply = link.call(cipher.encrypt(&payload)?).await?;
    let Some(token) = text(&reply, "token") else { return Ok((reply, None)) };
    // 必须完成 authToken，令牌才会生效
    let secret = cipher.decrypt_secret(&text(&reply, "secret").ok_or_else(|| Error::Protocol("登录响应缺少 secret".into()))?)?;
    let si = text(&reply, "si").unwrap_or_else(|| link.si.clone());
    link.call(signed_frame(&secret, &json!({"req": "user.authToken", "token": token, "si": si}))).await?;
    let session = Session {
        endpoint: endpoint.clone(),
        token,
        long_token: text(&reply, "longToken").or_else(|| text(&reply, "long_token")).unwrap_or_default(),
        secret: B64.encode(secret),
        device_id: device_id.into(),
    };
    Ok((reply, Some(session)))
}

/// 一条登录用的 WebSocket 连接
struct Link {
    ws: WebSocketStream<MaybeTlsStream<TcpStream>>,
    public_key: String,
    si: String,
}

impl Link {
    async fn open(endpoint: &Endpoint) -> Result<Self> {
        let url = format!("ws{}/websocket?type=main", endpoint.url.strip_prefix("http")
            .ok_or_else(|| Error::Network("地址必须以 http:// 或 https:// 开头".into()))?);
        let connector = Connector::Rustls(Arc::new(tls::client_config(endpoint)?));
        let connect = connect_async_tls_with_config(url, None, false, Some(connector));
        let (ws, _) = tokio::time::timeout(Duration::from_secs(10), connect).await
            .map_err(|_| Error::Network("连接超时".into()))?
            .map_err(ws_error)?;
        let mut me = Self { ws, public_key: String::new(), si: String::new() };
        let reply = me.call(json!({"reqid": request_id(1), "req": "util.crypto.getRSAPub"}).to_string()).await?;
        match (text(&reply, "pub"), text(&reply, "si")) {
            (Some(public_key), Some(si)) => Ok(Self { public_key, si, ..me }),
            _ => Err(Error::Protocol("没有返回登录公钥".into())),
        }
    }

    async fn call(&mut self, frame: String) -> Result<Value> {
        self.ws.send(Message::text(frame)).await.map_err(ws_error)?;
        let wait = async {
            loop {
                match self.ws.next().await {
                    Some(Ok(Message::Text(t))) => break serde_json::from_str::<Value>(&t)
                        .map_err(|_| Error::Protocol("登录响应不是 JSON".into())),
                    Some(Ok(_)) => continue, // ping 等控制帧
                    Some(Err(e)) => break Err(ws_error(e)),
                    None => break Err(Error::Network("连接被关闭".into())),
                }
            }
        };
        let reply = tokio::time::timeout(Duration::from_secs(15), wait).await
            .map_err(|_| Error::Network("登录响应超时".into()))??;
        match reply["errno"].as_i64() {
            None | Some(0) if reply["result"] != "fail" => Ok(reply),
            n => Err(Error::Login(text(&reply, "msg").unwrap_or_else(|| format!("错误码 {}", n.unwrap_or(0))))),
        }
    }
}

fn ws_error(e: tungstenite::Error) -> Error {
    match e {
        e if tls::is_pin_mismatch(&e) => Error::Certificate,
        tungstenite::Error::Http(r) if r.status().is_client_error() => Error::Protocol(format!("登录接口返回 HTTP {}", r.status())),
        e => Error::Network(tls::root_cause(&e)),
    }
}
