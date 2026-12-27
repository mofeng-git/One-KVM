# 制作 Debian / Ubuntu 安装包

`package-deb.sh` 会把已经编好的 Linux 主程序、systemd 服务和 Ventoy 文件装进 DEB 包。插件要[单独打包](../cross/README.md#插件)。

## 只打一个架构的包

先按 [Linux 构建说明](../cross/README.md) 安装工具并生成前端。打包机还需要 `dpkg-deb`（由 `dpkg` 提供）和 Python 3.9 或更高版本。

以 amd64 为例，在仓库根目录执行。如果刚刚编译过这个架构，可以跳过第一行。

```bash
bash build/build-images.sh x86_64
bash build/package-deb.sh amd64
ls target/debian/*.deb
```

编译和打包使用的架构名略有不同。只编译了一个架构时，打包也要指定架构。

| 目标 | 编译命令 | 打包命令 |
| --- | --- | --- |
| 64 位 PC | `bash build/build-images.sh x86_64` | `bash build/package-deb.sh amd64` |
| ARM64 | `bash build/build-images.sh arm64` | `bash build/package-deb.sh arm64` |
| ARMv7 | `bash build/build-images.sh armv7` | `bash build/package-deb.sh armhf` |

如果提示找不到 `one-kvm`，检查对应架构的 `target/<Rust 目标>/release/`。如果 ARM64 打包缺少 `arm64-build.jsonl` 或全志运行库，重新执行表中的 ARM64 编译命令，再打包。

## 一次生成三个包

```bash
bash build/build-images.sh all
bash build/package-deb.sh
```

包名为 `target/debian/one-kvm_<版本>_<架构>.deb`，版本号取自仓库根目录的 `Cargo.toml`。安装前，可以用下面的命令检查每个包的架构和依赖。

```bash
for deb in target/debian/one-kvm_*.deb; do
  dpkg-deb -f "$deb" Package Version Architecture Depends
done
```

把对应的 DEB 复制到目标设备，用 `apt install ./文件名.deb` 安装。amd64 包依赖 Intel 视频驱动，在 Debian 上需要启用提供这些驱动的 `non-free` 软件源。
