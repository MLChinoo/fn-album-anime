//! 更新包格式。一个更新包是一个目录：
//!
//! ```text
//! manifest.json   版本信息和每个文件的 SHA-256
//! manifest.sig    对 manifest.json 原文的 Ed25519 签名（十六进制）
//! server          主程序（内嵌前端）
//! libonnxruntime.so
//! ```

use std::collections::BTreeMap;
use std::fmt;
use std::fs::{self, File};
use std::io::Read;
use std::path::Path;
use std::str::FromStr;

use anyhow::{Context, Result, bail, ensure};
use ed25519_dalek::Signature;
pub use ed25519_dalek::VerifyingKey;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// 启动器与更新包之间约定的版本；更新包要求更高时，必须更新镜像。
pub const LAUNCHER_API: u32 = 1;

/// 数据库结构版本，改动表结构时加一。
pub const SCHEMA: u32 = 1;

/// server 用这个退出码请求启动器安装 `pending.json` 里的版本。
pub const EXIT_UPDATE: i32 = 75;

pub const MANIFEST: &str = "manifest.json";
pub const SIGNATURE: &str = "manifest.sig";
pub const SERVER: &str = "server";
pub const RUNTIME: &str = "libonnxruntime.so";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Version(pub u32, pub u32, pub u32);

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.0, self.1, self.2)
    }
}

impl FromStr for Version {
    type Err = anyhow::Error;
    fn from_str(s: &str) -> Result<Self> {
        let parts: Vec<u32> = s.split('.').map(str::parse).collect::<Result<_, _>>().context("版本号格式不对")?;
        let v = match parts[..] {
            [a, b, c] => Version(a, b, c),
            _ => bail!("版本号必须是三段"),
        };
        // 版本号会用作目录名，只接受唯一写法（拒绝 01.0.0、+1.0.0 等）
        ensure!(v.to_string() == s, "版本号写法不规范");
        Ok(v)
    }
}

impl Serialize for Version {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Version {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        String::deserialize(d)?.parse().map_err(serde::de::Error::custom)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Manifest {
    pub version: Version,
    pub launcher_api: u32,
    /// 数据库结构版本。现在没有程序用它，但已经装好的启动器缺了这一项就无法解析，不能去掉
    pub schema: u32,
    /// 包内文件名 → SHA-256
    pub files: BTreeMap<String, String>,
    /// 模型文件名 → SHA-256，单独存放在 models/<sha256>
    #[serde(default)]
    pub models: BTreeMap<String, String>,
    #[serde(default)]
    pub notes: String,
}

impl Manifest {
    /// 只解析，不校验签名。仅用于镜像自带的、本来就可信的包。
    pub fn read_trusted(dir: &Path) -> Result<Self> {
        Ok(serde_json::from_slice(&fs::read(dir.join(MANIFEST)).context("缺少 manifest.json")?)?)
    }

    /// 校验签名后再解析；任何一个公钥通过即可（主、备）。
    pub fn verify(raw: &[u8], signature_hex: &str, keys: &[VerifyingKey]) -> Result<Self> {
        let sig = Signature::from_bytes(&unhex(signature_hex.trim()).context("签名格式不对")?);
        ensure!(keys.iter().any(|k| k.verify_strict(raw, &sig).is_ok()), "签名无效，不是官方发布的更新包");
        let m: Self = serde_json::from_slice(raw).context("manifest.json 无法解析")?;
        ensure!(m.files.contains_key(SERVER) && m.files.contains_key(RUNTIME), "更新包缺少必要文件");
        ensure!(m.files.keys().chain(m.models.keys()).all(|f| is_plain_name(f)), "更新包含有非法文件名");
        Ok(m)
    }

    /// 完整校验一个已解开的更新包：签名、启动器版本、每个文件的哈希。
    pub fn verify_dir(dir: &Path, keys: &[VerifyingKey]) -> Result<Self> {
        let raw = fs::read(dir.join(MANIFEST)).context("缺少 manifest.json")?;
        let sig = fs::read_to_string(dir.join(SIGNATURE)).context("缺少 manifest.sig")?;
        let m = Self::verify(&raw, &sig, keys)?;
        ensure!(m.launcher_api <= LAUNCHER_API, "这个版本需要先更新镜像");
        for (name, want) in &m.files {
            ensure!(&sha256_file(&dir.join(name))? == want, "{name} 已损坏");
        }
        Ok(m)
    }
}

fn is_plain_name(name: &str) -> bool {
    !name.is_empty() && !name.starts_with('.') && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

pub fn sha256_file(path: &Path) -> Result<String> {
    let mut file = File::open(path).with_context(|| format!("无法打开 {}", path.display()))?;
    let (mut hash, mut buf) = (Sha256::new(), vec![0; 1 << 16]);
    loop {
        match file.read(&mut buf)? {
            0 => return Ok(hex(&hash.finalize())),
            n => hash.update(&buf[..n]),
        }
    }
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn unhex<const N: usize>(s: &str) -> Result<[u8; N]> {
    ensure!(s.len() == N * 2 && s.is_ascii(), "长度不对");
    let mut out = [0; N];
    for (i, b) in out.iter_mut().enumerate() {
        *b = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16)?;
    }
    Ok(out)
}

/// 每行一个十六进制公钥，忽略空行和 # 注释
pub fn parse_keys(text: &str) -> Result<Vec<VerifyingKey>> {
    text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(|l| VerifyingKey::from_bytes(&unhex(l)?).context("公钥无效")).collect()
}

/// 先写临时文件再改名，断电也不会留下写了一半的文件。
pub fn write_atomic(path: &Path, data: &[u8]) -> Result<()> {
    use std::io::Write;
    let tmp = path.with_extension("tmp");
    let mut f = File::create(&tmp)?;
    f.write_all(data)?;
    f.sync_all()?;
    fs::rename(&tmp, path)?;
    if let Some(dir) = path.parent() {
        File::open(dir)?.sync_all()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};

    fn pack(dir: &Path, key: &SigningKey, launcher_api: u32) -> Vec<u8> {
        let mut files = BTreeMap::new();
        for f in [SERVER, RUNTIME] {
            fs::write(dir.join(f), f).unwrap();
            files.insert(f.to_owned(), sha256_file(&dir.join(f)).unwrap());
        }
        let m = Manifest { version: Version(1, 2, 3), launcher_api, schema: 1, files, models: BTreeMap::new(), notes: String::new() };
        let raw = serde_json::to_vec(&m).unwrap();
        fs::write(dir.join(MANIFEST), &raw).unwrap();
        fs::write(dir.join(SIGNATURE), hex(&key.sign(&raw).to_bytes())).unwrap();
        raw
    }

    #[test]
    fn accepts_either_key_and_rejects_others() {
        let (a, b, c) = (SigningKey::from_bytes(&[1; 32]), SigningKey::from_bytes(&[2; 32]), SigningKey::from_bytes(&[3; 32]));
        let keys = [a.verifying_key(), b.verifying_key()];
        let dir = tempfile::tempdir().unwrap();
        for (signer, ok) in [(&a, true), (&b, true), (&c, false)] {
            pack(dir.path(), signer, LAUNCHER_API);
            assert_eq!(Manifest::verify_dir(dir.path(), &keys).is_ok(), ok);
        }
    }

    #[test]
    fn detects_tampering() {
        let key = SigningKey::from_bytes(&[1; 32]);
        let keys = [key.verifying_key()];
        let dir = tempfile::tempdir().unwrap();
        let err = |d: &Path| Manifest::verify_dir(d, &keys).unwrap_err().to_string();

        pack(dir.path(), &key, LAUNCHER_API);
        fs::write(dir.path().join(SERVER), "evil").unwrap();
        assert!(err(dir.path()).contains("损坏"));

        let raw = pack(dir.path(), &key, LAUNCHER_API);
        fs::write(dir.path().join(MANIFEST), String::from_utf8(raw).unwrap().replace("1.2.3", "9.9.9")).unwrap();
        assert!(err(dir.path()).contains("签名无效"));

        pack(dir.path(), &key, LAUNCHER_API + 1);
        assert!(err(dir.path()).contains("更新镜像"));
    }

    #[test]
    fn versions() {
        let v = |s: &str| s.parse::<Version>();
        assert!(v("0.10.0").unwrap() > v("0.9.9").unwrap());
        for bad in ["1.2", "1.2.3.4", "01.2.3", "+1.2.3", "../1.2.3", "1.2.x", ""] {
            assert!(v(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn file_names_cannot_escape() {
        for bad in ["../x", "a/b", ".hidden", "", "a\\b"] {
            assert!(!is_plain_name(bad), "{bad}");
        }
    }
}
