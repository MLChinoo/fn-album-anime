//! 由用户自己运行的登录工具：从 .env 读取账号密码，登录后把会话保存到指定文件，并立即试一次续期。
//! 用法：login <.env> <输出文件> <NAS 地址> <证书指纹>

use std::io::{BufRead, Write};
use std::os::unix::fs::OpenOptionsExt;

use fnos::{Endpoint, LoginOutcome, Photos, Session, login, verify_code};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let [env, out, url, cert] = a.as_slice() else { return Err("参数不对".into()) };
    let env = std::fs::read_to_string(env)?;
    let var = |k: &str| env.lines().find_map(|l| l.trim().strip_prefix(k)?.trim_start().strip_prefix('='))
        .map(|v| v.trim().trim_matches(['"', '\'']).to_owned()).ok_or(format!(".env 缺少 {k}"));
    let endpoint = Endpoint { url: url.clone(), cert_sha256: Some(cert.clone()) };
    let device: String = (0..16).map(|_| format!("{:02x}", rand::random::<u8>())).collect();
    let session = match login(&endpoint, &device, &var("FNOS_USERNAME")?, &var("FNOS_PASSWORD")?).await? {
        LoginOutcome::Done(s) => s,
        LoginOutcome::NeedCode { access_token } => {
            print!("两步验证码：");
            std::io::stdout().flush()?;
            let mut code = String::new();
            std::io::stdin().lock().read_line(&mut code)?;
            verify_code(&endpoint, &device, &access_token, code.trim()).await?
        }
    };
    println!("登录成功，相册 {} 个", Photos::new(session.clone(), |_| ())?.albums().await?.len());
    save(out, &session)?;

    // 故意用无效令牌访问，看能否自动续期
    let path = out.clone();
    let broken = Session { token: "0".repeat(session.token.len()), ..session };
    match Photos::new(broken, move |new| save(&path, new).expect("无法保存会话"))?.albums().await {
        Ok(a) => println!("自动续期成功，相册 {} 个", a.len()),
        Err(e) => println!("自动续期失败：{e}"),
    }
    Ok(())
}

fn save(path: &str, s: &Session) -> std::io::Result<()> {
    let _ = std::fs::remove_file(path);
    std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(path)?.write_all(&serde_json::to_vec(s)?)
}
