"""飞牛协议的纯计算部分：相册请求签名、登录帧加解密。不做任何网络访问。"""
import base64
import hashlib
import hmac
import json
import os
import random
import time
from urllib.parse import quote, unquote

from cryptography.hazmat.primitives import padding, serialization
from cryptography.hazmat.primitives.asymmetric import padding as rsa_padding
from cryptography.hazmat.primitives.ciphers import Cipher, algorithms, modes

# 相册网页前端内置的公开常量，所有设备相同，不是用户凭据
_AUTHX_KEY = "NDzZTVxnRKP8Z0jXg1VAMonaG8akvh"
_AUTHX_UUID = "EAECCF25-80A6-4666-A7C2-A76904A74AB6"


def compact(obj) -> str:
    return json.dumps(obj, separators=(",", ":"), ensure_ascii=False)


def _md5(text: str) -> str:
    return hashlib.md5(text.encode()).hexdigest()


def sorted_query(params: dict) -> str:
    def enc(v):
        if isinstance(v, bool):
            v = "true" if v else "false"
        return quote(str(v), safe="!~*'()")

    return "&".join(f"{enc(k)}={enc(params[k])}" for k in sorted(params))


def authx(path: str, payload: str, *, nonce: str | None = None, ts: int | None = None) -> str:
    """payload：GET 传排序后的 query 串（解码后参与签名），POST 传实际发送的 JSON 串。"""
    nonce = nonce or str(random.randint(100000, 999999))
    ts = ts or int(time.time() * 1000)
    sign = _md5(f"{_AUTHX_KEY}_{path}_{nonce}_{ts}_{_md5(payload)}_{_AUTHX_UUID}")
    return f"nonce={nonce}&timestamp={ts}&sign={sign}"


def authx_get(path: str, query: str, **kw) -> str:
    return authx(path, unquote(query), **kw)


class LoginCipher:
    """一次登录用一组随机 AES key/iv：RSA 包 key，AES-CBC 包登录内容。"""

    def __init__(self, pub_pem: str):
        self._pub = serialization.load_pem_public_key(pub_pem.encode())
        self._key, self._iv = os.urandom(32), os.urandom(16)

    def _aes(self):
        return Cipher(algorithms.AES(self._key), modes.CBC(self._iv))

    def encrypt(self, obj: dict) -> str:
        p = padding.PKCS7(128).padder()
        data = p.update(compact(obj).encode()) + p.finalize()
        e = self._aes().encryptor()
        b64 = lambda b: base64.b64encode(b).decode()
        return compact({
            "req": "encrypted",
            "iv": b64(self._iv),
            "rsa": b64(self._pub.encrypt(self._key, rsa_padding.PKCS1v15())),
            "aes": b64(e.update(data) + e.finalize()),
        })

    def decrypt_secret(self, secret_b64: str) -> bytes:
        d = self._aes().decryptor()
        raw = d.update(base64.b64decode(secret_b64)) + d.finalize()
        u = padding.PKCS7(128).unpadder()
        return u.update(raw) + u.finalize()


def signed_frame(key: bytes, obj: dict) -> str:
    body = compact(obj)
    return base64.b64encode(hmac.new(key, body.encode(), hashlib.sha256).digest()).decode() + body


class ReqId:
    def __init__(self):
        self.back_id, self._n = "0" * 16, 0

    def next(self) -> str:
        self._n += 1
        return f"{int(time.time() * 1000):08x}{self.back_id[:16]:0>16}{self._n:04x}"
