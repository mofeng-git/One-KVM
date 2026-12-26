# One-KVM 插件

在 **设置 → 插件** 上传 `.onepkg` 文件或填写下载地址。插件以 One-KVM 服务账户的权限运行，只安装来源可信的包。安装后到插件对应的菜单查看配置、启停状态和日志。

## 怎么选安装包

从 Release 中下载 `one-kvm-plugins.zip` 并解压。选运行 One-KVM 的设备所用的系统和 CPU 架构，浏览器所在电脑的型号不影响选择。Linux 还要区分 GNU 和 musl，OpenWrt 选对应的 musl 包。安装器会核对操作系统、架构和插件接口版本，但不会替你判断所有系统库是否匹配。

| 插件 | 用途 | 发布限制 |
| --- | --- | --- |
| RustDesk、VNC、RTSP | 远程控制或视频流 | Linux、Windows |
| AirFerry | 通过控制台接收文件，需要原生 MJPEG 输入 | Linux、Windows |
| EasyTier、EasyFrp、frpc、GOSTC | 组网和远程访问 | 默认 Linux 包 |
| ttyd | 使用本机 ttyd 提供网页终端 | Linux、Windows，需要宿主启用 terminal 功能 |
| PXE | 从虚拟媒体库为 x86-64 电脑提供网络启动 | 默认仅为 x86_64、aarch64 Linux 主机打包 |

PXE 的主机和待启动电脑是两台设备。启用插件只扫描镜像，请在可信有线局域网内确认网卡后再启动网络服务。

## Docker 完整版

`one-kvm-full` 首次启动时将当前架构支持的官方插件安装到数据目录。是否自动启动取决于各插件的默认设置。沿用同一数据目录升级镜像时，只补装新增的插件，保留已安装的版本和配置，也不会重新安装之前预装后手动卸载的插件。需要升级或恢复插件时，可在 **设置 → 插件** 手动安装。

单个插件安装失败时，容器会记录警告并继续启动。检查容器日志、数据目录写入权限和剩余空间，修复后重启容器即可重试。

## 升级与恢复

升级前保留旧安装包并备份数据目录。相同 ID 会沿用原有设置。在线替换启用中的插件时，宿主先停止旧进程，等待新版通过健康检查，再切换版本。若检查失败或写入版本信息失败，会尝试重新启动旧版。等待健康检查期间，其他插件管理请求也可能需要等待，检查超时为 35 秒。

已停止的插件在升级时保持停止，不会为测试而启动。首次安装、离线安装和已停止插件的升级不验证启动结果。自动恢复只切换程序版本，无法撤销新版对共享数据的修改。恢复数据前请先停服，再还原匹配版本的备份。

## 网页终端（ttyd）

网页终端只通过插件提供。升级前结束终端中的重要操作，备份数据目录。同步更新 One-KVM 宿主和 Web 界面，再安装匹配平台的 ttyd 插件。旧的 `/api/extensions` 接口和初始化向导中的终端选项已移除，登录认证仍由宿主的 `/api/terminal/` 代理处理。

1. 确认设备有 ttyd 可执行文件。Linux 使用 `/usr/bin/ttyd`，Windows 可设置 `ONE_KVM_TTYD_PATH` 或将 `ttyd.win32.exe` 放在主程序旁边。使用 Docker 时，请在容器内检查该文件。
2. 如果尚未安装 ttyd 插件，请在 **设置 → 插件** 上传对应的 `.onepkg`。首次升级会导入旧 Shell，已有插件设置优先。新安装默认关闭，旧版的自动启动开关不再生效。
3. 在 **设置 → Ttyd 网页终端** 检查 Shell、启动插件并查看日志。留空时 Linux 使用 `/bin/bash`，Windows 使用 `cmd`。需要开机启动时请手动打开自动启动。
4. 停止插件会断开终端，保留自动启动时下次宿主启动会重新开启。卸载会删除插件设置和数据，终端入口随之消失。要回退到旧版宿主，请停服并恢复升级前的程序和数据备份。

构建示例为 `bash build/package-plugins.sh x86_64-unknown-linux-gnu ttyd`。在装有 ttyd 的 Linux 测试机上，可将 `ONE_KVM_TEST_TTYD_PACKAGE` 设为可信安装包的绝对路径，运行库测试中的 `plugins::manager::ttyd::real_terminal_package_lifecycle`（需传入 `--ignored --exact`）。测试只使用临时目录和回环控制接口。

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
