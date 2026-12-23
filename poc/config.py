"""连接配置。账号密码只由 login 命令从 .env 读取，其余命令只用会话令牌。"""
import os
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
BASE_URL = os.environ.get("FNOS_URL", "https://nas.local:443").rstrip("/")
CERT_FILE = ROOT / "nas-cert.pem"  # NAS 的自签证书，只信任这一张
SESSION_FILE = ROOT / ".session.json"
CACHE_DIR = ROOT / "cache"


def read_credentials() -> tuple[str, str]:
    values = {}
    for line in (ROOT / ".env").read_text(encoding="utf-8").splitlines():
        key, sep, value = line.strip().partition("=")
        if sep and not key.startswith("#"):
            value = value.strip()
            if len(value) >= 2 and value[0] == value[-1] and value[0] in "\"'":
                value = value[1:-1]
            values[key.strip()] = value
    try:
        return values["FNOS_USERNAME"], values["FNOS_PASSWORD"]
    except KeyError as e:
        raise SystemExit(f".env 缺少 {e.args[0]}") from None
