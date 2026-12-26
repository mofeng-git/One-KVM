# One-KVM 插件

在 **设置 → 插件** 上传 `.onepkg` 文件或填写下载地址。插件以 One-KVM 服务账户的权限运行，只安装来源可信的包。安装后到插件对应的菜单查看配置、启停状态和日志。

## 怎么选安装包

从 Release 中下载 `one-kvm-plugins.zip` 并解压。选运行 One-KVM 的设备所用的系统和 CPU 架构，浏览器所在电脑的型号不影响选择。Linux 还要区分 GNU 和 musl，OpenWrt 选对应的 musl 包。安装器会核对操作系统、架构和插件接口版本，但不会替你判断所有系统库是否匹配。

| 插件 | 用途 | 发布限制 |
| --- | --- | --- |
| RustDesk、VNC、RTSP | 远程控制或视频流 | Linux、Windows |
| AirFerry | 通过控制台接收文件，需要原生 MJPEG 输入 | Linux、Windows |
| EasyTier、EasyFrp、frpc、GOSTC | 组网和远程访问 | 默认 Linux 包 |
| PXE | 从虚拟媒体库为 x86-64 电脑提供网络启动 | 默认仅为 x86_64、aarch64 Linux 主机打包 |

PXE 的主机和待启动电脑是两台设备。启用插件只扫描镜像，请在可信有线局域网内确认网卡后再启动网络服务。

升级前保留旧安装包并备份数据目录。同一 ID 会替换现有插件并沿用设置，当前版本没有自动回滚。卸载会清除该插件的本地设置和数据。需要恢复时先停服，恢复匹配版本的备份后再启动。

## 开发一个最小插件

使用 [插件 SDK](../libs/plugin-sdk) 的 `runtime` 功能，并添加 `anyhow` 和启用 `macros`、`rt-multi-thread` 的 `tokio`。下面的插件仅向宿主报告健康状态，不申请设备能力。

```rust
use one_kvm_plugin_sdk::{runtime, Status};

struct Demo;

impl runtime::Service for Demo {
    async fn status(&self) -> anyhow::Result<Status> {
        Ok(Status::default())
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    runtime::run(|_| async { Ok(Demo) }).await
}
```

将以下内容保存为 `manifest.json`。使用自己的 ID 和作者名，避免覆盖已有插件。

```json
{
  "abi": 1,
  "id": "demo",
  "name": "Demo",
  "author": "Example",
  "version": "0.1.0",
  "menu": { "id": "demo", "label": "Demo" }
}
```

以 x86_64 GNU/Linux 可执行文件为例，在 One-KVM 仓库根目录打包。替换示例文件路径，目标参数必须与二进制实际平台一致。

```sh
python3 scripts/pack-plugin.py --manifest ./manifest.json \
  --binary ./demo --target x86_64-unknown-linux-gnu --output ./demo.onepkg
```

脚本写入系统和架构信息，不负责编译。安装后启动插件，确认状态保持运行，再停止并卸载。需要配置、动作或设备能力时，参考 [VNC](../plugins/vnc) 和 [PXE](../plugins/pxe) 的清单和入口。

构建仓库内已有插件可在已配置原生依赖的 Linux 主机执行 `bash build/package-plugins.sh x86_64-unknown-linux-gnu vnc`。默认输出目录为 `target/plugins/`。正式打包使用标准 Release 和正式 target。
