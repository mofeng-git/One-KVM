<div align="center">
  <h1>One-KVM</h1>
  <p><strong>一个由 Rust 和 Tokio 驱动的开源免费、简单易用的 IPKVM 方案</strong></p>

  <p><a href="README.zh-CN.md">简体中文</a> · <a href="README.md">English</a></p>

  [![GitHub Release](https://img.shields.io/github/v/release/mofeng-git/One-KVM)](https://github.com/mofeng-git/One-KVM/releases)
  [![GitHub stars](https://img.shields.io/github/stars/mofeng-git/One-KVM?style=social)](https://github.com/mofeng-git/One-KVM/stargazers)
  [![GitHub forks](https://img.shields.io/github/forks/mofeng-git/One-KVM?style=social)](https://github.com/mofeng-git/One-KVM/network/members)
  [![GitHub issues](https://img.shields.io/github/issues/mofeng-git/One-KVM)](https://github.com/mofeng-git/One-KVM/issues)
</div>

<div align="center">

![One-KVM Web 控制台界面](https://one-kvm.cn/hero-app-effect.png)

</div>

完整文档可访问 [One-KVM Rust 文档站点](https://docs.one-kvm.cn/)。

## 安装使用

### Windows、Debian / Ubuntu、OpenWrt

预编译文件在 [GitHub Releases](https://github.com/mofeng-git/One-KVM/releases)。

### Docker

标准版 **one-kvm** 包含 One-KVM 主程序，可按需[安装插件](docs/plugins.md)。完整版 **one-kvm-full** 首次启动时会预装当前架构支持的所有官方插件。

```bash
docker run --name one-kvm -itd \
  --privileged=true --restart unless-stopped \
  -v /dev:/dev -v /sys:/sys \
  --net=host \
  silentwind0/one-kvm-full
```

拉取较慢时，可将镜像名替换为阿里云加速，例如 `registry.cn-hangzhou.aliyuncs.com/silentwind/one-kvm-full`（`one-kvm` 镜像同理，将 `silentwind0/one-kvm` 换为 `registry.cn-hangzhou.aliyuncs.com/silentwind/one-kvm`）。

### 飞牛 NAS

One-KVM 已上架飞牛 **应用市场**，在 NAS 上直接搜索安装即可。

### 访问 Web

浏览器访问 `http://<设备 IP>:8080`（飞牛 NAS 安装后为 8420 端口）。首次访问将引导完成初始配置。

如果采集卡比服务晚启动，One-KVM 会每 3 秒重试。已指定采集卡时会等待这张卡，并按配置的格式、分辨率和帧率恢复。使用多目标模式时，请为每台计算机绑定采集卡。

### 粘贴 Unicode 文本

打开“粘贴文本”，选择被控机系统。首次使用时先在空白文本编辑器里试发几个字符。输入法不匹配时，按键可能触发应用快捷键。

- Windows 需要在当前用户的 `HKEY_CURRENT_USER\Control Panel\Input Method` 下将字符串值 `EnableHexNumpad` 设为 `1`，注销后重新登录，并切到英文输入。
- macOS 需要选用 Unicode Hex Input 输入源。
- Linux 需要应用或输入法支持 Ctrl+Shift+U。

Windows 和 macOS 的十六进制输入仅支持基本多文种平面。对话框会列出无法输入的字符，发送时跳过这些字符。

## 支持情况

| 功能 | Windows（x64 / x86） | Linux AMD64 | Linux ARM64 | Linux ARMv7 | OpenWrt x64 | OpenWrt ARM64 | OpenWrt ARMv7 |
|---|---|---|---|---|---|---|---|
| 硬件编码加速 | QSV、NVENC、AMF | VA-API、QSV | RKMPP、V4L2 M2M、全志 AVE（VE） | RKMPP、V4L2 M2M | V4L2 M2M | RKMPP、V4L2 M2M | RKMPP、V4L2 M2M |
| 硬件解码 | / | / | RKMPP、V4L2 M2M | RKMPP、V4L2 M2M | / | RKMPP、V4L2 M2M | RKMPP、V4L2 M2M |
| HID 驱动 | CH9329 | CH9329、蓝牙（BlueZ） | OTG、CH9329、CH9329 + OTG、蓝牙（BlueZ） | OTG、CH9329、CH9329 + OTG、蓝牙（BlueZ） | CH9329、蓝牙（BlueZ） | OTG、CH9329、CH9329 + OTG、蓝牙（BlueZ） | OTG、CH9329、CH9329 + OTG、蓝牙（BlueZ） |
| 视频采集 | DirectShow | V4L2（USB UVC） | V4L2（USB UVC、MIPI CSI、RK3588 HDMI IN） | V4L2（USB UVC、MIPI CSI） | V4L2（USB UVC） | V4L2（USB UVC、MIPI CSI、RK3588 HDMI IN） | V4L2（USB UVC、MIPI CSI） |
| 虚拟媒体 | / | / | ISO / IMG、Ventoy | ISO / IMG、Ventoy | / | ISO / IMG、Ventoy | ISO / IMG、Ventoy |
| USB OTG 扩展 | / | / | UAC、NCM / ECM / RNDIS（NetworkManager 桥接） | UAC、NCM / ECM / RNDIS（NetworkManager 桥接） | / | UAC、NCM / ECM / RNDIS（netifd 桥接） | UAC、NCM / ECM / RNDIS（netifd 桥接） |
| 音频采集 | WASAPI | ALSA | ALSA | ALSA | ALSA | ALSA | ALSA |
| ATX 电源控制 | 串口继电器、WOL | 串口继电器、USB HID 继电器、WOL | GPIO、串口继电器、USB HID 继电器、WOL | GPIO、串口继电器、USB HID 继电器、WOL | 串口继电器、USB HID 继电器、WOL | GPIO、串口继电器、USB HID 继电器、WOL | GPIO、串口继电器、USB HID 继电器、WOL |

> 补充说明
> - **硬件编码 / 解码格式**：硬件编码支持 H.264 / H.265（VA-API 额外支持 VP8 / VP9）；硬件解码仅支持 MJPEG 格式（RKMPP、V4L2 M2M）。晶晨设备需要使用作者编写的 Amlogic V4L2 M2M 驱动，才能实现 V4L2 M2M H.264 / H.265 硬件编码和 MJPEG 硬件解码。
> - **Linux / OpenWrt 构建差异**：Linux AMD64 官方交叉构建的 FFmpeg 当前只启用 VA-API、QSV 编码器；代码中保留 NVENC / AMF 后端，但需要自行使用启用对应编码器的 FFmpeg 构建。Linux ARM64 DEB / Docker 构建启用 `allwinner` 特性并随包提供 libvencoder 运行库，需要设备存在 `/dev/cedar_dev_ve2`（如 A733）；官方 OpenWrt ARM64 为 musl 构建，未启用该特性。OpenWrt ARM64 / ARMv7 官方构建启用 `rkmpp` 特性，并启用 RKMPP 与 V4L2 M2M 编码；OpenWrt x64 只启用 V4L2 M2M，不含 VA-API / QSV。
> - **内核特性**：参考 [One-KVM-OS](https://github.com/mofeng-git/One-KVM-OS)，USB OTG 的 HID / 虚拟媒体 / UAC / 网络共享需内核启用 `CONFIG_USB_GADGET`、`CONFIG_USB_CONFIGFS` 及对应 `F_HID`、`F_MASS_STORAGE`、`F_UAC1/UAC2`、`F_NCM/ECM/RNDIS`，并在 DTS 中将 USB 控制器设为 peripheral / dual-role；HID 远程唤醒及解绑重绑稳定性需 PiKVM 的 `f_hid` / DWC2 补丁（`1001`–`1003`），虚拟光驱及分别为 flash / CD-ROM 设置 inquiry 字符串需 MSD 补丁（`2001`、`2002`），UAC 挂起初始化问题需 `u_audio` 补丁（`6001`）；晶晨硬件编解码需应用 `vendor/meson-codec` 的完整 Linux 6.12 补丁系列、VDEC/HCODEC 设备树、`CONFIG_VIDEO_MESON_VENC` / `CONFIG_VIDEO_MESON_VDEC`、CMA 与编解码固件，才能实现 S805/S905/S912 的 H.264 硬编（S912/GXM 另支持 HEVC）及 S805 的 MJPEG 硬解；瑞芯微 RKMPP 依赖 BSP 内核与板级 DTS 启用 MPP 节点。
> - **OTG 相关功能**：OTG HID、虚拟媒体、UAC 麦克风和 USB 网络共享依赖 Linux USB Gadget / configfs 与可用的 UDC；AMD64 平台通常没有 USB Device（OTG）控制器，因此不支持上述 OTG 功能；OpenWrt ARM 平台需要额外安装对应的 USB Gadget 内核模块。

### 游戏手柄转发

使用 OTG HID 驱动时，在 **系统 → HID** 中开启 **游戏手柄** 并保存。手柄默认关闭。和多媒体键盘同时开启时，两者自动共用一个 USB 接口，键盘和鼠标的接口保持不变。保存时 USB 设备会重新连接。若被控机识别异常，关闭游戏手柄并保存即可恢复原布局。

通过 HTTPS 打开控制台，将手柄连接到运行浏览器的设备，按一下手柄按键，再从工具栏的 **游戏手柄** 中选择 **开始转发**。转发期间请保持面板打开。关闭面板、切换到其他标签页或拔下手柄都会停止转发并释放输入。

## 从源码构建

如果只想运行 One-KVM，可以直接下载 [Releases](https://github.com/mofeng-git/One-KVM/releases) 里的安装包，或使用上面的 Docker 镜像。

自己编译时，先按设备和需要的文件选择构建方式。下面的命令都在仓库根目录执行。

| 需要的文件 | 支持的架构 | 构建说明 |
| --- | --- | --- |
| Windows 可执行文件和插件 | x64、x86 | [用 Docker 或 Linux 生成 EXE](build/windows/README.md) |
| Linux 可执行文件 | x86_64、ARM64、ARMv7 | [使用 cross 编译](build/cross/README.md) |
| Debian / Ubuntu 安装包 | amd64、arm64、armhf | [打包 DEB](build/debian/README.md) |
| Linux Docker 镜像 | amd64、arm64、arm/v7 | [选择精简版或完整版](build/README.md#docker) |
| OpenWrt 安装包和插件 | x86_64、aarch64_generic、arm_cortex-a5_vfpv4 | [用 SDK 构建 APK](build/openwrt/README.md) |
| 单独的 Linux 插件包 | x86_64、ARM64、ARMv7 | [生成 .onepkg 文件](build/cross/README.md#插件) |

**改过网页后，记得先重新构建前端。** 主程序会把 `web/dist` 里的文件编进可执行文件。只重新编译 Rust，页面可能还是旧的。Windows 的 Docker 构建和 GitHub Actions 会自动完成这一步。

```bash
(cd web && npm ci && npm run build)
```

如果想让 GitHub 代为编译，参见[自动构建说明](build/README.md#github-actions)。

## 许可证

One-KVM 在 [AGPL-3.0-only](LICENSE) 许可下发布。

## 使用规范

请仅将 One-KVM 用于合法用途，并遵守适用的法律法规。使用者有责任确保其已获授权连接和管理相关网络与设备。

## 赞助

[远方](https://runyf.cn/) 为长期赞助作者，如需要成品硬件套装也可以看看他的店铺（闲鱼用户名：小远技术店铺）。

<table>
  <tr>
    <td width="33%" valign="top">
      <code>文件存储服务</code><br>
      <a href="https://pan.huang1111.cn/s/mxkx3T1"><img src="https://docs.one-kvm.cn/img/huang1111.png" height="56" alt="Huang1111"></a><br>
      <a href="https://pan.huang1111.cn/s/mxkx3T1"><strong>Huang1111公益计划</strong></a><br>
      <sub>提供免登录下载服务</sub>
    </td>
    <td width="33%" valign="top">
      <code>云服务商</code><br>
      <a href="https://www.dkdun.cn"><img src="https://docs.one-kvm.cn/img/36076FEFF0898A80EBD5756D28F4076C.png" height="56" alt="林枫云"></a><br>
      <a href="https://www.dkdun.cn"><strong>林枫云</strong></a><br>
      <sub>主营国内外地域的精品线路业务服务器、高主频游戏服务器和大带宽服务器。</sub>
    </td>
    <td width="33%" valign="top">
      <code>云服务商</code><br>
      <a href="https://my.beita.cc/?ref=github_onekvm"><img src="https://docs.one-kvm.cn/img/btbt.png" height="56" alt="贝塔网络"></a><br>
      <a href="https://my.beita.cc/?ref=github_onekvm"><strong>贝塔网络</strong></a><br>
      <sub>远程电脑、消费级GPU服务器、独服物理机，全自动在线交付。</sub>
    </td>
  </tr>
</table>

如果您觉得 One-KVM 对您有所帮助，欢迎通过 **[为爱发电](https://afdian.com/a/silentwind)** 赞助我们。