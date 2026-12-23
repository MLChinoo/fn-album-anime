//! 为更新包目录生成 manifest.json。
//! 用法：pack <包目录> <模型目录>
//! 设置了环境变量 SIGNING_KEY（十六进制私钥）时同时签名，并用程序内置的公钥核对。

use std::collections::BTreeMap;
use std::path::Path;
use std::{env, fs};

use anyhow::{Context, Result};
use bundle::{LAUNCHER_API, MANIFEST, Manifest, SCHEMA, SIGNATURE, hex, parse_keys, sha256_file, unhex};
use ed25519_dalek::{Signer, SigningKey};

fn hashes(dir: &Path) -> Result<BTreeMap<String, String>> {
    fs::read_dir(dir)?.map(|e| {
        let e = e?;
        Ok((e.file_name().into_string().ok().context("文件名无效")?, sha256_file(&e.path())?))
    }).collect()
}

fn main() -> Result<()> {
    let args: Vec<String> = env::args().skip(1).collect();
    let dir = Path::new(args.first().context("缺少包目录")?);
    for f in [MANIFEST, SIGNATURE] {
        let _ = fs::remove_file(dir.join(f));
    }
    let manifest = Manifest {
        version: env!("CARGO_PKG_VERSION").parse()?,
        schema: SCHEMA,
        launcher_api: LAUNCHER_API,
        files: hashes(dir)?,
        models: hashes(Path::new(args.get(1).context("缺少模型目录")?))?,
        notes: env::var("RELEASE_NOTES").unwrap_or_default(),
    };
    let raw = serde_json::to_vec_pretty(&manifest)?;
    fs::write(dir.join(MANIFEST), &raw)?;
    if let Ok(key) = env::var("SIGNING_KEY") {
        let key = SigningKey::from_bytes(&unhex(key.trim()).context("SIGNING_KEY 格式不对")?);
        fs::write(dir.join(SIGNATURE), hex(&key.sign(&raw).to_bytes()))?;
        Manifest::verify_dir(dir, &parse_keys(include_str!("../../../../keys/update.pub"))?).context("私钥与 keys/update.pub 不匹配")?;
    }
    Ok(())
}
