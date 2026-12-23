import json

import httpx
import pytest

from poc.client import FnosError, Photos


def make(handler):
    return Photos({"token": "T"}, httpx.MockTransport(handler))


def ok(data):
    return httpx.Response(200, json={"code": 0, "data": data})


def test_album_photos_pages_and_dedupes():
    def h(r):
        o = int(r.url.params["offset"])
        assert r.headers["authx"].startswith("nonce=") and r.headers["accesstoken"] == "T"
        return ok({"list": [{"id": i} for i in range(o, min(o + 2, 5))]})
    assert [p["id"] for p in make(h).album_photos(1, page=2)] == [0, 1, 2, 3, 4]


def test_server_ignoring_offset_does_not_loop():
    assert len(make(lambda r: ok([{"id": 1}, {"id": 2}])).album_photos(1, page=2)) == 2


def test_business_and_auth_errors():
    with pytest.raises(FnosError, match="invalid sign"):
        make(lambda r: httpx.Response(200, json={"code": 5, "msg": "invalid sign"})).albums()
    with pytest.raises(FnosError, match="login"):
        make(lambda r: httpx.Response(401)).albums()


def test_add_sends_numeric_ids():
    seen = {}
    def h(r):
        seen.update(json.loads(r.content), path=r.url.path)
        return ok(None)
    make(h).add_to_album("7", "初音", ["1", 2])
    assert seen == {"ids": [1, 2], "album_id": 7, "album_name": "初音", "path": "/p/api/v1/gallery/addTo/album"}


def test_thumbnail_refuses_other_hosts():
    def h(r):
        raise AssertionError("不应发出请求")
    with pytest.raises(FnosError):
        make(h).thumbnail({"id": 1, "additional": {"thumbnail": {"mUrl": "https://evil.test/x.jpg"}}})
