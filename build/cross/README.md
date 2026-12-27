# 编译 Linux 主程序和插件

如果你的设备运行 Debian 或 Ubuntu，可以在一台 x86_64 Linux 电脑上编译下面三个架构的程序。OpenWrt 使用 musl，请按 [OpenWrt 构建说明](../openwrt/README.md) 操作。

## 准备环境

安装 Docker、Rust stable（通过 rustup 安装）和 Node.js 24。确认当前用户能运行 `docker info`。在 Debian 或 Ubuntu 上，从仓库根目录执行以下命令。

```bash
sudo apt-get update
sudo apt-get install -y build-essential git curl file python3 patch unzip xz-utils
cargo install cross --version 0.2.5 --locked
(cd web && npm ci && npm run build)
```

`cross` 会按照 [Cross.toml](../../Cross.toml) 选择对应的 Dockerfile。第一次构建要下载基础镜像并编译 FFmpeg、libyuv 等库，耗时较长。下次编译可以复用 Docker 和 Cargo 缓存。

## 编译主程序

给 ARM64 小主机编译时，在仓库根目录运行以下命令。

```bash
bash build/build-images.sh arm64
file target/aarch64-unknown-linux-gnu/release/one-kvm
```

`build-images.sh` 只生成 Linux 可执行文件。要运行容器，还需要[打包 Docker 镜像](../README.md#docker)。

| 目标设备 | 编译参数 | Rust 目标 | DEB 参数 | Docker 平台 |
| --- | --- | --- | --- | --- |
| Intel / AMD 64 位 | `x86_64` | `x86_64-unknown-linux-gnu` | `amd64` | `linux/amd64` |
| ARM 64 位 | `arm64` 或 `aarch64` | `aarch64-unknown-linux-gnu` | `arm64` | `linux/arm64` |
| ARMv7 硬浮点 | `armv7` | `armv7-unknown-linux-gnueabihf` | `armhf` | `linux/arm/v7` |

只需要一个架构时，把示例里的 `arm64` 换成表中的编译参数。省略参数或传入 `all` 会依次编译三个架构。程序都在 `target/<Rust 目标>/release/one-kvm`。后续打包脚本会从这里读取文件，请使用默认的 `target/` 目录。

ARM64 和 ARMv7 默认启用 Rockchip MPP。ARM64 还会启用全志硬件编码，首次构建会把 libcedarc 下载到 `build/.cedarc-v2.0/`。打包时要保留整个 ARM64 构建目录，脚本需要读取 `arm64-build.jsonl` 才能找到配套的运行库。给另一台设备部署时，建议使用 [DEB 包](../debian/README.md) 或 Docker 镜像。

## 插件

只想更新一个插件时，不必重新编译主程序。以下示例给 x86_64 Linux 打包 VNC 和 ttyd。给其他架构打包时，替换为上表中的完整 Rust 目标。

```bash
ONE_KVM_PLUGIN_CARGO=cross bash build/package-plugins.sh x86_64-unknown-linux-gnu vnc ttyd
ls target/plugins/*.onepkg
```

省略插件名会构建目标架构支持的全部官方插件。每个插件单独生成一个 `.onepkg` 文件，例如 `target/plugins/one-kvm-vnc-x86_64-unknown-linux-gnu.onepkg`。

- EasyTier、EasyFrp、frpc 和 GOSTC 会下载对应架构的程序。版本和校验值记录在 [remote-access.lock.json](../remote-access.lock.json)。
- PXE 支持 x86_64 和 ARM64。构建机还会下载引导文件并编译 wimboot。
- ttyd 插件会调用目标设备上的 `/usr/bin/ttyd`。使用 Docker 完整版时，镜像里已经带有这个程序。
