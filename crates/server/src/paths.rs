//! 目录约定，由启动器通过环境变量传入。

use std::env;
use std::path::PathBuf;

use bundle::Manifest;

fn dir(name: &str, default: &str) -> PathBuf {
    env::var_os(name).map_or_else(|| default.into(), PathBuf::from)
}

pub fn data() -> PathBuf {
    dir("DATA_DIR", "/data")
}

/// 正在运行的版本所在目录
pub fn bundle() -> PathBuf {
    dir("BUNDLE_DIR", "/app/bundle")
}

/// 按哈希存放的已下载模型
pub fn downloaded_model(sha256: &str) -> PathBuf {
    data().join("models").join(sha256)
}

/// 优先用已下载的同哈希文件，否则用镜像自带的
pub fn model(manifest: &Manifest, name: &str) -> PathBuf {
    if let Some(p) = manifest.models.get(name).map(|h| downloaded_model(h)).filter(|p| p.exists()) {
        return p;
    }
    dir("MODEL_DIR", "/app/models").join(name)
}
