//! 生成一个更新签名密钥。用法：keygen <私钥文件>
//! 私钥只写入文件（仅本人可读，不覆盖已有文件），屏幕上只输出公钥。

use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::OpenOptionsExt;

use anyhow::{Context, Result};
use bundle::hex;
use ed25519_dalek::SigningKey;

fn main() -> Result<()> {
    let path = std::env::args().nth(1).context("缺少私钥文件路径")?;
    let mut seed = [0; 32];
    File::open("/dev/urandom")?.read_exact(&mut seed)?;
    let mut f = OpenOptions::new().write(true).create_new(true).mode(0o600).open(&path).with_context(|| format!("无法创建 {path}"))?;
    writeln!(f, "{}", hex(&seed))?;
    f.sync_all()?;
    println!("{}", hex(SigningKey::from_bytes(&seed).verifying_key().as_bytes()));
    Ok(())
}
