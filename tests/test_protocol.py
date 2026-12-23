import base64, hashlib, hmac, json

from cryptography.hazmat.primitives import padding, serialization
from cryptography.hazmat.primitives.asymmetric import padding as rp, rsa
from cryptography.hazmat.primitives.ciphers import Cipher, algorithms, modes

from poc import protocol as P


def test_query_encoding_matches_js():
    assert P.sorted_query({"b": "角 色", "a": 1, "c": True, "t": "2026:01:01 00:00:00"}) == \
        "a=1&b=%E8%A7%92%20%E8%89%B2&c=true&t=2026%3A01%3A01%2000%3A00%3A00"


def test_get_signature_uses_decoded_query():
    md5 = lambda s: hashlib.md5(s.encode()).hexdigest()
    path, q = "/p/api/v1/album/list", P.sorted_query({"b": "角 色", "a": 1})
    want = md5(f"{P._AUTHX_KEY}_{path}_123456_1700000000000_{md5('a=1&b=角 色')}_{P._AUTHX_UUID}")
    assert P.authx_get(path, q, nonce="123456", ts=1700000000000) == \
        f"nonce=123456&timestamp=1700000000000&sign={want}"


def test_login_frame_round_trip():
    key = rsa.generate_private_key(65537, 2048)
    pem = key.public_key().public_bytes(serialization.Encoding.PEM,
                                        serialization.PublicFormat.SubjectPublicKeyInfo).decode()
    c = P.LoginCipher(pem)
    f = json.loads(c.encrypt({"req": "user.login", "user": "测试"}))
    aes, iv = key.decrypt(base64.b64decode(f["rsa"]), rp.PKCS1v15()), base64.b64decode(f["iv"])
    d = Cipher(algorithms.AES(aes), modes.CBC(iv))
    x = d.decryptor(); u = padding.PKCS7(128).unpadder()
    assert json.loads(u.update(x.update(base64.b64decode(f["aes"])) + x.finalize()) + u.finalize())["user"] == "测试"
    # 服务端用同一 key/iv 加密 secret 返回
    p = padding.PKCS7(128).padder(); e = d.encryptor()
    secret = e.update(p.update(b"hmac-key") + p.finalize()) + e.finalize()
    assert c.decrypt_secret(base64.b64encode(secret).decode()) == b"hmac-key"


def test_signed_frame():
    f = P.signed_frame(b"k", {"req": "x"})
    assert f == base64.b64encode(hmac.new(b"k", b'{"req":"x"}', hashlib.sha256).digest()).decode() + '{"req":"x"}'
