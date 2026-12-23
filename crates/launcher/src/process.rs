//! 进程管理。启动器是容器的 1 号进程，因此还要回收孤儿进程。

use std::io::{Read, Write};
use std::net::{Ipv4Addr, TcpStream};
use std::os::unix::fs::MetadataExt;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};
use std::{fmt, fs, thread};

use anyhow::{Context, Result};
use bundle::Version;
use nix::errno::Errno;
use nix::sys::signal::{Signal, killpg};
use nix::sys::wait::{WaitPidFlag, WaitStatus, waitpid};
use nix::unistd::{Gid, Pid, Uid, chown, getuid, setgid, setgroups, setuid};

use crate::state::Paths;

pub enum Exit {
    Stopped,
    Hung,
    Code(i32),
    Signal(Signal),
}

impl fmt::Display for Exit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Exit::Stopped => write!(f, "收到停止信号"),
            Exit::Hung => write!(f, "长时间没有响应"),
            Exit::Code(c) => write!(f, "退出码 {c}"),
            Exit::Signal(s) => write!(f, "信号 {s}"),
        }
    }
}

pub struct Server {
    pid: Pid,
    done: bool,
}

impl Server {
    pub fn spawn(dir: &Path, paths: &Paths, port: u16) -> Result<Self> {
        let child = Command::new(dir.join(bundle::SERVER))
            .env("DATA_DIR", &paths.data)
            .env("SEED_DIR", &paths.seed)
            .env("BUNDLE_DIR", dir)
            .env("PORT", port.to_string())
            .env("LAUNCHER_API", bundle::LAUNCHER_API.to_string())
            .process_group(0) // 停止时连同 worker 一起结束
            .spawn()
            .context("无法启动 server")?;
        Ok(Self { pid: Pid::from_raw(child.id() as i32), done: false })
    }

    /// 回收所有已结束的子进程；server 结束时返回其状态。
    pub fn poll(&mut self) -> Option<Exit> {
        loop {
            let (pid, exit) = match waitpid(None, Some(WaitPidFlag::WNOHANG)) {
                Ok(WaitStatus::Exited(pid, code)) => (pid, Exit::Code(code)),
                Ok(WaitStatus::Signaled(pid, s, _)) => (pid, Exit::Signal(s)),
                Err(Errno::EINTR) => continue,
                _ => return None,
            };
            if pid == self.pid {
                self.done = true;
                return Some(exit);
            }
        }
    }

    /// 先请求正常退出，8 秒后强制结束整个进程组（docker stop 默认只等 10 秒）。
    pub fn stop(&mut self) {
        if !self.done {
            let _ = killpg(self.pid, Signal::SIGTERM);
            let deadline = Instant::now() + Duration::from_secs(8);
            while !self.done && Instant::now() < deadline {
                self.poll();
                thread::sleep(Duration::from_millis(50));
            }
        }
        let _ = killpg(self.pid, Signal::SIGKILL);
        while !self.done && self.poll().is_none() {
            thread::sleep(Duration::from_millis(50));
        }
    }
}

/// server 正常时返回它报告的版本
pub fn health(port: u16) -> Option<Version> {
    let timeout = Duration::from_secs(5);
    let mut s = TcpStream::connect_timeout(&(Ipv4Addr::LOCALHOST, port).into(), timeout).ok()?;
    s.set_read_timeout(Some(timeout)).ok()?;
    s.set_write_timeout(Some(timeout)).ok()?;
    s.write_all(b"GET /healthz HTTP/1.0\r\nHost: localhost\r\n\r\n").ok()?;
    let mut reply = String::new();
    s.take(4096).read_to_string(&mut reply).ok()?;
    let (head, body) = reply.split_once("\r\n\r\n")?;
    head.split(' ').nth(1).filter(|c| *c == "200")?;
    serde_json::from_str::<serde_json::Value>(body).ok()?["version"].as_str()?.parse().ok()
}

/// 以 root 启动时，把数据目录交给指定用户，然后放弃 root 权限。
pub fn drop_privileges(data: &Path, uid: u32, gid: u32) -> Result<()> {
    fs::create_dir_all(data).context("无法创建数据目录")?;
    if !getuid().is_root() || uid == 0 {
        return Ok(());
    }
    let (user, group) = (Uid::from_raw(uid), Gid::from_raw(gid));
    if fs::metadata(data)?.uid() != uid {
        chown_all(data, user, group).context("无法修改数据目录的所有者")?;
    }
    setgroups(&[])?;
    setgid(group)?;
    setuid(user)?;
    Ok(())
}

fn chown_all(path: &Path, uid: Uid, gid: Gid) -> Result<()> {
    if fs::symlink_metadata(path)?.is_symlink() {
        return Ok(());
    }
    if path.is_dir() {
        for e in fs::read_dir(path)? {
            chown_all(&e?.path(), uid, gid)?;
        }
    }
    chown(path, Some(uid), Some(gid))?; // 目录最后改，中断后会重做
    Ok(())
}
