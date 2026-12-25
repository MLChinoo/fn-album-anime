# 飞牛相册动漫角色归类

在飞牛 NAS 的 Docker 里运行：识别未归类照片中的动漫角色，由你在网页上确认后，加入对应的飞牛相册；还没有相册的角色，输入名字就能新建。**不经确认绝不写入或删除。** 也可以查找重复和相似的照片，由你选择保留哪些。

- 用你已有的角色相册作参考，不需要训练；相册选得越全，认得越准
- 查重能认出缩小、重新压缩、裁剪和局部改动过的图片，覆盖未归类和已归类的照片；多像才提示可以自己调。左右翻转或每边裁掉两成以上的可能认不出
- 识别全部在 NAS 本地完成，照片不会上传
- 电脑和手机都能用，可以选浅色、深色和四种配色
- 为低功耗 NAS 设计：平时只占几十 MB 内存，识别时约 400 MB，用完即释放；Intel N100 上每张约 1.4 秒
- 新版本可以直接在网页里更新，更新包经过签名校验，启动失败会自动退回

这是非官方工具，使用飞牛相册网页版的接口，飞牛升级后可能需要更新本程序。仅支持 x86-64。

## 安装

1. 从[最新发布](../../releases/latest)下载 `fn-album-anime-image.tar.gz` 和 `docker-compose.yml`，放进 NAS 上的同一个文件夹。
2. 用 `id` 查看自己的 uid 和 gid，填入 `docker-compose.yml` 的 `PUID`、`PGID`；端口冲突时修改 `8787:8787` 左边的数字。
3. 在该文件夹里运行：

   ```bash
   sudo docker load -i fn-album-anime-image.tar.gz && sudo docker compose up -d
   ```

4. 打开 `http://NAS地址:8787`，**立即设置访问密码**，再按向导连接飞牛、选择角色相册。

所有数据都在 `data/` 里，请勿公开：其中有飞牛的登录令牌。不要把端口直接暴露到公网。

## 目录

| 目录 | 内容 |
|---|---|
| `crates/launcher` | 容器入口：选择版本、守护主程序、安装更新、失败回退 |
| `crates/server` | 主程序：网页接口、扫描、审核、查重、写入、更新；`worker` 子命令负责识别 |
| `crates/fnos` | 飞牛登录与相册接口 |
| `crates/recognize` | 人物检测、CCIP 特征、相似度排序、相似图片比对 |
| `crates/bundle` | 更新包格式与签名 |
| `web` | 网页（Vue 3），构建后嵌入主程序 |
| `docker` | 镜像与部署文件 |
| `scripts` | 编译、下载模型和发布用的脚本，以及核对识别结果的 Python 程序 |

## 开发

本机不需要安装 Rust，编译都在容器里进行：

```bash
scripts/cargo.sh test --workspace --features launcher/test-keys
```

```bash
docker build -f docker/Dockerfile -t fn-album-anime:test .
```

调试网页（把 `API` 换成正在运行的服务地址，需要先在 `web` 里运行 `npm ci`）：

```bash
API=http://127.0.0.1:8787 npm --prefix web run dev
```

首次开发前运行 `scripts/fetch-models.sh`，把模型和 ONNX Runtime 下载到 `models/`（不随代码提交）。

## 发布

1. 修改 `Cargo.toml` 的版本号，在 `CHANGELOG.md` 写好说明。改动数据库结构时，`bundle::SCHEMA` 加一。
2. 推送标签，如 `v0.1.3`。GitHub Actions 会测试、构建、签名并发布。

签名私钥只存放在仓库 `release` 环境的 `SIGNING_KEY` 里，公钥在 `keys/update.pub`。

## 许可

网页的界面样式采用 PolyForm Noncommercial 许可，**只能用于非商业用途**；要用于商业用途，需要先换掉 `web/src/kit` 里的样式。

第三方模型和组件见 [THIRD_PARTY.md](THIRD_PARTY.md)。
