# 构建 Windows 版 One-KVM

偶尔编译一次，直接用 Docker 就行。经常改代码、调试主程序，可以在 Linux 上安装工具链，省去每次准备 Docker 构建环境的步骤。两种方式都用 `cargo-xwin` 生成 MSVC 格式的 EXE，无需安装 Visual Studio。

以下命令都在仓库根目录运行。首次构建会下载 Microsoft CRT、Windows SDK 和[静态库源码](sources.lock)。使用前请阅读 [cargo-xwin 的许可说明](https://github.com/rust-cross/cargo-xwin#license)。

## 用 Docker 构建

准备好支持 Linux 容器的 Docker 和 Buildx。构建容器使用 `linux/amd64`，可以生成 64 位和 32 位 Windows 程序。按目标系统选择一条命令。

**64 位 Windows**

```bash
docker buildx build -f build/windows/Dockerfile \
  --output type=local,dest=dist/windows-x64 .
```

**32 位 Windows**

```bash
docker buildx build -f build/windows/Dockerfile --build-arg WINDOWS_ARCH=x86 \
  --output type=local,dest=dist/windows-x86 .
```

Docker 会先编译网页，再将 EXE 和五个 `.onepkg` 插件包导出到指定目录。把 EXE 复制到 Windows 电脑上就能启动主程序，插件可以按需安装。

## 在 Linux 上直接构建

在 x86_64 Linux 电脑上通过 rustup 安装 Rust stable，并准备 Node.js 24。在 Debian 或 Ubuntu 上运行以下命令。

```bash
sudo apt-get update
sudo apt-get install -y build-essential clang libclang-dev llvm lld cmake ninja-build nasm pkg-config perl python3 curl git
cargo install cargo-xwin --version 0.25.0 --locked
rustup target add x86_64-pc-windows-msvc i686-pc-windows-msvc
(cd web && npm ci && npm run build)
```

改过网页后，先运行 `(cd web && npm run build)`，再重新编译主程序。

### 生成发布包

选一个架构运行即可。两个架构共用 cargo-xwin 的 SDK 缓存，在同一台电脑上请依次运行。

```bash
build/windows/build.sh x64 --package
build/windows/build.sh x86 --package
```

| 参数 | 可执行文件 |
| --- | --- |
| `x64` | `target/x86_64-pc-windows-msvc/release/one-kvm_<版本>_amd64.exe` |
| `x86` | `target/i686-pc-windows-msvc/release/one-kvm_<版本>_x86.exe` |

RustDesk、VNC、RTSP、AirFerry 和 ttyd 的插件包都放在 `target/plugins/`，文件名中带有架构。要使用网页终端，还需把 `ttyd.win32.exe` 放在 One-KVM 主程序旁边，或通过 `ONE_KVM_TTYD_PATH` 指定它的位置。

### 只测试主程序

去掉 `--package` 会生成 `one-kvm.exe`，跳过插件打包。日常调试可以用下面的快速构建命令，把缓存和正式发布包分开。

```bash
CARGO_TARGET_DIR="$HOME/.cache/one-kvm/target-fast-msvc" \
  build/windows/build.sh x64 --config profile.release.package.one-kvm.codegen-units=16 \
  -- -C lto=thin -C codegen-units=16
```

测试程序位于 `~/.cache/one-kvm/target-fast-msvc/x86_64-pc-windows-msvc/release/one-kvm.exe`。发布时请使用上一节的打包命令。

## 检查结果

在 Windows 上进入 EXE 所在的目录，打开 PowerShell。以 64 位的 0.3.0 版为例，执行下面的命令。版本号请按实际文件名替换。

```powershell
.\one-kvm_0.3.0_amd64.exe --version
```

程序支持 DirectShow 采集和 AMF、NVENC、QSV 编码。实际可用的硬件编码器取决于显卡和驱动。如果无法启用，可以先用软件编码确认采集和画面传输是否正常。
