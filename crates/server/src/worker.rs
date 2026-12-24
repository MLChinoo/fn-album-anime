//! 识别子进程。约占 340 MB 内存，因此只在需要时启动，空闲后退出以全部释放。
//!
//! 协议：每帧为 4 字节小端长度 + 内容。启动完成后先发一帧 `{"ready":true}`，
//! 之后每收到一张图片回复一帧 [`Reply`]。

use std::env;
use std::io::{Read, Write};
use std::process::Stdio;
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use futures_util::future::BoxFuture;
use recognize::Analysis;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::time::timeout;

use crate::{memory, paths};

const MAX_FRAME: usize = 64 << 20;

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reply {
    Done(Analysis),
    /// 图片本身有问题，与程序无关
    BadImage(String),
}

#[derive(Debug, thiserror::Error)]
pub enum WorkerError {
    /// 还没处理图片就失败：不能归咎于图片
    #[error("识别程序无法启动：{0:#}")]
    Start(anyhow::Error),
    #[error("识别程序处理图片时异常退出：{0:#}")]
    Crashed(anyhow::Error),
}

/// 识别能力的抽象，便于测试时替换
pub trait Analyzer: Send + Sync {
    fn analyze<'a>(&'a mut self, image: &'a [u8], threads: u32) -> BoxFuture<'a, Result<Reply, WorkerError>>;
    /// 暂时没有任务，释放资源
    fn release(&mut self);
}

#[derive(Default)]
pub struct Subprocess(Option<Running>);

struct Running {
    // 丢弃时会被强制结束
    _child: Child,
    stdin: ChildStdin,
    stdout: ChildStdout,
    threads: u32,
}

impl Running {
    async fn start(threads: u32) -> Result<Self> {
        let mut child = Command::new(env::current_exe()?).arg("worker").arg(threads.to_string())
            .stdin(Stdio::piped()).stdout(Stdio::piped()).kill_on_drop(true).spawn()?;
        let (stdin, stdout) = (child.stdin.take().context("无管道")?, child.stdout.take().context("无管道")?);
        let mut me = Self { _child: child, stdin, stdout, threads };
        timeout(Duration::from_secs(180), me.receive()).await.context("加载模型超时")?.context("加载模型失败，详见容器日志")?;
        Ok(me)
    }

    async fn receive(&mut self) -> Result<Vec<u8>> {
        let len = self.stdout.read_u32_le().await? as usize;
        ensure!(len <= MAX_FRAME, "数据过大");
        let mut buf = vec![0; len];
        self.stdout.read_exact(&mut buf).await?;
        Ok(buf)
    }

    async fn ask(&mut self, image: &[u8]) -> Result<Reply> {
        self.stdin.write_u32_le(image.len() as u32).await?;
        self.stdin.write_all(image).await?;
        self.stdin.flush().await?;
        Ok(serde_json::from_slice(&self.receive().await?)?)
    }
}

impl Analyzer for Subprocess {
    fn analyze<'a>(&'a mut self, image: &'a [u8], threads: u32) -> BoxFuture<'a, Result<Reply, WorkerError>> {
        Box::pin(async move {
            if image.len() > MAX_FRAME {
                return Ok(Reply::BadImage("图片过大".into()));
            }
            if self.0.as_ref().is_none_or(|r| r.threads != threads) {
                self.0 = None;
                self.0 = Some(Running::start(threads).await.map_err(WorkerError::Start)?);
            }
            let running = self.0.as_mut().expect("刚刚启动");
            let result = match timeout(Duration::from_secs(180), running.ask(image)).await {
                Ok(r) => r,
                Err(_) => Err(anyhow::anyhow!("处理超时")),
            };
            result.map_err(|e| {
                self.0 = None;
                WorkerError::Crashed(e)
            })
        })
    }

    fn release(&mut self) {
        self.0 = None;
    }
}

/// 子进程入口
pub fn main(threads: usize) -> Result<()> {
    // SAFETY: 只调整本进程的调度优先级，失败也无妨
    unsafe { libc::setpriority(libc::PRIO_PROCESS, 0, 19) };
    let runtime = recognize::Runtime::load(&paths::bundle().join(bundle::RUNTIME))?;
    let manifest = bundle::Manifest::read_trusted(&paths::bundle())?;
    let mut models = recognize::Models::load(&runtime, |name| paths::model(&manifest, name), threads)?;
    memory::trim(); // 加载模型时用过的临时内存
    let (mut input, mut output) = (std::io::stdin().lock(), std::io::stdout().lock());
    let mut send = |bytes: &[u8]| -> Result<()> {
        output.write_all(&(bytes.len() as u32).to_le_bytes())?;
        output.write_all(bytes)?;
        Ok(output.flush()?)
    };
    send(br#"{"ready":true}"#)?;
    loop {
        let mut len = [0; 4];
        match input.read_exact(&mut len) {
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(()), // 主程序关闭了管道
            r => r?,
        }
        let len = u32::from_le_bytes(len) as usize;
        if len > MAX_FRAME {
            bail!("数据过大");
        }
        let mut image = vec![0; len];
        input.read_exact(&mut image)?;
        let reply = match recognize::decode(&image) {
            Err(e) => Reply::BadImage(format!("{e:#}")),
            Ok(image) => Reply::Done(models.analyze(&image)?),
        };
        send(&serde_json::to_vec(&reply)?)?;
    }
}
