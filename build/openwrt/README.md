# 构建 OpenWrt 安装包

先在路由器上运行 `apk --print-arch` 查看软件包架构。构建脚本使用 OpenWrt 25.12.6 SDK，生成 `.apk` 文件。还在使用 `opkg` 的固件不能直接安装这种包。

| 软件包架构 | SDK 目标 | Rust 目标 |
| --- | --- | --- |
| `x86_64` | `x86/64` | `x86_64-unknown-linux-musl` |
| `aarch64_generic` | `armsr/armv8` | `aarch64-unknown-linux-musl` |
| `arm_cortex-a5_vfpv4` | `at91/sama5` | `armv7-unknown-linux-musleabihf` |

ARM 设备的包架构有多种。若设备返回的名称和表中不同，先核对固件支持的包架构，不能只看 CPU 是 32 位还是 64 位。

## 准备编译环境

下面的命令在 x86_64 Linux 电脑上运行。先通过 rustup 安装 Rust stable，并准备 Node.js 24。以下命令适用于 Ubuntu 24.04，请在仓库根目录执行。

```bash
sudo apt-get update
sudo apt-get install -y build-essential clang cmake curl file gawk gettext git \
  libclang-dev libncurses-dev libssl-dev meson nasm ninja-build patch pkgconf \
  python3 rsync unzip wget xsltproc xz-utils zlib1g-dev zstd
rustup target add x86_64-unknown-linux-musl aarch64-unknown-linux-musl armv7-unknown-linux-musleabihf
(cd web && npm ci && npm run build)
```

只编译一种架构时，`rustup target add` 后面只保留对应的 Rust 目标即可。

## 选择一个架构编译

```bash
bash build/openwrt/build.sh x86_64
bash build/openwrt/build.sh aarch64_generic
bash build/openwrt/build.sh arm_cortex-a5_vfpv4
```

每条命令都会下载对应的 SDK、准备依赖、编译主程序，随后打包 APK 和插件。ARM64 和 ARMv7 默认启用 Rockchip MPP。内存较小的编译机可以像下面这样限制并行编译任务数。

```bash
OPENWRT_MAKE_JOBS=2 CARGO_BUILD_JOBS=2 bash build/openwrt/build.sh x86_64
```

## 查看构建结果

- 主程序安装包在 `target/openwrt/one-kvm_<版本>_<软件包架构>.apk`。
- 插件在 `target/openwrt-release/plugins/`，文件名包含表中的 Rust 目标。请选择与主程序匹配的 musl 版本。
- SDK 压缩包保存在 `target/openwrt-downloads/`，解压后的 SDK 在 `target/openwrt-build/25.12.6/<软件包架构>/sdk/`。下载或编译中断后，重新执行原命令即可复用已有文件。

如果已经看到了 APK，但最后仍然报错，请检查日志中插件编译和打包的部分。脚本会先生成 APK，再构建插件。
