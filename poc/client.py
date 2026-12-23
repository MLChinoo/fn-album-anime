"""飞牛相册客户端：登录 + 本项目需要的几个接口。"""
import asyncio
import json
import os
import ssl
import uuid
from urllib.parse import parse_qsl, urlsplit

import httpx
import websockets

from . import config
from .protocol import LoginCipher, ReqId, authx, authx_get, compact, signed_frame, sorted_query

API = "/p/api/v1"
DEVICE = "fn-album-anime"


class FnosError(RuntimeError):
    pass


def tls_context() -> ssl.SSLContext:
    """只信任 nas-cert.pem 这一张证书；自签证书不含 IP，所以不比对主机名。"""
    ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
    ctx.check_hostname = False
    ctx.verify_mode = ssl.CERT_REQUIRED
    ctx.verify_flags |= ssl.VERIFY_X509_PARTIAL_CHAIN
    ctx.load_verify_locations(config.CERT_FILE)
    return ctx


async def _login(username: str, password: str, ask_code, did: str) -> dict:
    url = "wss" + config.BASE_URL.removeprefix("https") + "/websocket?type=main"

    async def run(build):
        """取公钥 → 发加密帧 → 若成功则完成 authToken。"""
        async with websockets.connect(url, ssl=tls_context(), open_timeout=10) as ws:
            ids = ReqId()

            async def call(frame: str) -> dict:
                await ws.send(frame)
                reply = json.loads(await asyncio.wait_for(ws.recv(), 15))
                if reply.get("errno"):
                    raise FnosError(f"登录失败：errno={reply['errno']} {reply.get('msg', '')}")
                return reply

            pub = await call(compact({"reqid": ids.next(), "req": "util.crypto.getRSAPub"}))
            cipher = LoginCipher(pub["pub"])
            common = {"deviceType": "Browser", "deviceName": DEVICE, "did": did, "si": pub["si"]}
            reply = await call(cipher.encrypt({"reqid": ids.next(), **build(), **common}))
            if reply.get("token") and reply.get("secret"):
                key = cipher.decrypt_secret(reply["secret"])
                await call(signed_frame(key, {
                    "req": "user.authToken", "token": reply["token"], "si": reply.get("si") or pub["si"]}))
            return reply

    reply = await run(lambda: {"req": "user.login", "user": username, "password": password, "stay": True})
    if not reply.get("token") and reply.get("accessToken"):
        if not reply.get("isBindTwofaSecret"):
            raise FnosError("该账号需要先在飞牛网页端绑定两步验证")
        code = ask_code()
        reply = await run(lambda: {
            "req": "user.2fa.loginVerify", "code": code, "isTrustedDevice": True,
            "accessToken": reply["accessToken"], "stay": 1})
    if not reply.get("token"):
        raise FnosError(f"登录失败：{reply.get('msg') or '没有返回 token'}")
    return {"token": reply["token"], "longToken": str(reply.get("longToken") or reply.get("long_token") or "")}


def login(username: str, password: str, ask_code) -> None:
    did = str(uuid.uuid4())
    if config.SESSION_FILE.exists():
        did = json.loads(config.SESSION_FILE.read_text()).get("did", did)
    session = asyncio.run(_login(username, password, ask_code, did)) | {"did": did, "url": config.BASE_URL}
    fd = os.open(config.SESSION_FILE, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
    with os.fdopen(fd, "w") as f:
        json.dump(session, f)


class Photos:
    def __init__(self, session: dict | None = None, transport: httpx.BaseTransport | None = None):
        if session is None:
            if not config.SESSION_FILE.exists():
                raise SystemExit("还没有登录，请先运行：.venv/bin/python -m poc login")
            session = json.loads(config.SESSION_FILE.read_text())
            if session["url"] != config.BASE_URL:
                raise SystemExit("会话属于另一个 NAS 地址，请重新 login")
        token, long_token = session["token"], session.get("longToken", "")
        cookie = f"fnos-token={token}; language=zh-CN; Trim-MC-token={token}"
        if long_token:
            cookie += f"; fnos-long-token={long_token}"
        self.http = httpx.Client(
            base_url=config.BASE_URL, timeout=30, transport=transport,
            verify=tls_context() if transport is None else True,
            headers={"Cookie": cookie, "accesstoken": token, "Origin": config.BASE_URL,
                     "Referer": config.BASE_URL + "/p/", "User-Agent": "Mozilla/5.0 fn-album-anime"})

    @staticmethod
    def _unwrap(r: httpx.Response):
        if r.status_code == 401:
            raise FnosError("会话已失效，请重新 login")
        if r.status_code != 200:
            raise FnosError(f"{r.request.url.path} 返回 HTTP {r.status_code}")
        body = r.json()
        if body.get("code") != 0:
            raise FnosError(f"{r.request.url.path} 业务错误 {body.get('code')}: {body.get('msg', '')}")
        return body.get("data")

    def _get_raw(self, path: str, params: dict) -> httpx.Response:
        q = sorted_query(params)
        return self.http.get(path + ("?" + q if q else ""), headers={"authx": authx_get(path, q)})

    def get(self, path: str, **params):
        return self._unwrap(self._get_raw(path, params))

    def _post(self, path: str, payload: dict):
        body = compact(payload)
        return self._unwrap(self.http.post(path, content=body.encode(), headers={
            "authx": authx(path, body), "Content-Type": "application/json"}))

    # ---- 只读 ----
    def albums(self) -> list[dict]:
        data = self.get(f"{API}/album/list", sort_direction="desc", sort_by="date_time", offset=0, limit=1000)
        return _items(data)

    def album_photos(self, album_id, page: int = 200) -> list[dict]:
        out, seen = [], set()
        while True:
            batch = _items(self.get(f"{API}/album/photos", album_id=album_id, sort_by="date_time",
                                    sort_direction="desc", offset=len(out), limit=page))
            fresh = [p for p in batch if photo_id(p) not in seen]
            seen.update(map(photo_id, fresh))
            out += fresh
            if len(batch) < page or not fresh:
                return out

    def timeline(self) -> list[dict]:
        return _items(self.get(f"{API}/gallery/timeline"))

    def gallery(self, start: str, end: str, offset: int = 0, limit: int = 100) -> list[dict]:
        return _items(self.get(f"{API}/gallery/getList", start_time=start, end_time=end,
                               mode="index", offset=offset, limit=limit))

    def thumbnail(self, photo: dict, size: str = "m") -> bytes:
        thumb = (photo.get("additional") or {}).get("thumbnail") or {}
        url = thumb.get(f"{size}Url")
        if not url:
            raise FnosError(f"照片 {photo_id(photo)} 没有 {size} 缩略图")
        u = urlsplit(url)
        if u.netloc and u.netloc != urlsplit(config.BASE_URL).netloc:
            raise FnosError("缩略图地址不在 NAS 上，拒绝访问")  # 避免把令牌发给别的主机
        r = self._get_raw(u.path, dict(parse_qsl(u.query, keep_blank_values=True)))
        if r.status_code != 200 or not r.headers.get("content-type", "").startswith("image/"):
            raise FnosError(f"照片 {photo_id(photo)} 下载失败：HTTP {r.status_code}")
        return r.content

    # ---- 写入（只在用户确认后调用）----
    def add_to_album(self, album_id, album_name: str, photo_ids: list) -> None:
        self._post(f"{API}/gallery/addTo/album",
                   {"ids": [int(i) for i in photo_ids], "album_id": int(album_id), "album_name": album_name})


def _items(data) -> list[dict]:
    if isinstance(data, list):
        return data
    for k in ("list", "items", "photos", "records"):
        if isinstance((data or {}).get(k), list):
            return data[k]
    return []


def photo_id(p: dict) -> int:
    return int(p["id"] if p.get("id") is not None else p["photoId"])


def album_id(a: dict) -> int:
    return int(a["id"] if a.get("id") is not None else a["albumId"])


def album_name(a: dict) -> str:
    return a.get("albumName") or a.get("album_name") or a.get("name") or ""
