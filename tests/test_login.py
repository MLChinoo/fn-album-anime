"""模拟飞牛服务端，走完整个登录握手。"""
import base64, hashlib, hmac, json, stat

import pytest
from cryptography.hazmat.primitives import padding, serialization
from cryptography.hazmat.primitives.asymmetric import padding as rp, rsa
from cryptography.hazmat.primitives.ciphers import Cipher, algorithms, modes

from poc import client, config

HMAC_KEY = b"0123456789abcdef"


class FakeNas:
    def __init__(self, twofa=False):
        self.twofa, self.key, self.authed = twofa, rsa.generate_private_key(65537, 2048), False

    def __call__(self, *a, **k):
        return self
    async def __aenter__(self):
        return self
    async def __aexit__(self, *a):
        pass

    async def send(self, frame):
        if not frame.startswith("{"):
            body = frame[44:]
            assert frame[:44] == base64.b64encode(hmac.new(HMAC_KEY, body.encode(), hashlib.sha256).digest()).decode()
            assert json.loads(body) == {"req": "user.authToken", "token": "TOK", "si": "SI"}
            self.authed, self.reply = True, {"result": "succ"}
            return
        m = json.loads(frame)
        if m["req"] == "util.crypto.getRSAPub":
            pem = self.key.public_key().public_bytes(
                serialization.Encoding.PEM, serialization.PublicFormat.SubjectPublicKeyInfo).decode()
            self.reply = {"result": "succ", "pub": pem, "si": "SI"}
            return
        c = Cipher(algorithms.AES(self.key.decrypt(base64.b64decode(m["rsa"]), rp.PKCS1v15())),
                   modes.CBC(base64.b64decode(m["iv"])))
        d, u = c.decryptor(), padding.PKCS7(128).unpadder()
        req = json.loads(u.update(d.update(base64.b64decode(m["aes"])) + d.finalize()) + u.finalize())
        if req["req"] == "user.login" and req["password"] != "pw":
            self.reply = {"result": "fail", "errno": 131072, "msg": "bad password"}
        elif req["req"] == "user.login" and self.twofa:
            self.reply = {"result": "succ", "accessToken": "AT", "isBindTwofaSecret": True}
        else:
            if self.twofa:
                assert (req["code"], req["accessToken"]) == ("123456", "AT")
            p, e = padding.PKCS7(128).padder(), c.encryptor()
            secret = e.update(p.update(HMAC_KEY) + p.finalize()) + e.finalize()
            self.reply = {"result": "succ", "token": "TOK", "longToken": "LT",
                          "secret": base64.b64encode(secret).decode()}

    async def recv(self):
        return json.dumps(self.reply)


@pytest.mark.parametrize("twofa", [False, True])
def test_login_saves_private_session(monkeypatch, tmp_path, twofa):
    nas = FakeNas(twofa)
    monkeypatch.setattr(client.websockets, "connect", nas)
    monkeypatch.setattr(config, "SESSION_FILE", tmp_path / "s.json")
    client.login("u", "pw", lambda: "123456")
    s = json.loads((tmp_path / "s.json").read_text())
    assert nas.authed and (s["token"], s["longToken"]) == ("TOK", "LT") and "pw" not in s.values()
    assert stat.S_IMODE((tmp_path / "s.json").stat().st_mode) == 0o600


def test_wrong_password(monkeypatch, tmp_path):
    monkeypatch.setattr(client.websockets, "connect", FakeNas())
    monkeypatch.setattr(config, "SESSION_FILE", tmp_path / "s.json")
    with pytest.raises(client.FnosError, match="bad password"):
        client.login("u", "nope", lambda: "")
    assert not (tmp_path / "s.json").exists()
