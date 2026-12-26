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

## 功能介绍

**核心功能**

| 功能 | 能力说明 |
|------|----------|
| 视频采集与传输 | 支持 USB HDMI 采集卡、MIPI CSI 和 RK3588 HDMI IN，提供 MJPEG、WebRTC（H.264 / H.265 / VP8 / VP9）和 H.264 WebSocket 直连 |
| 视频编码 | 支持 VAAPI / QSV / NVENC / AMF / RKMPP / V4L2 M2M 硬件编码、可选 Allwinner VE，以及软件编码兜底 |
| 键鼠控制 | 支持 USB OTG HID、CH340 + CH9329 串口 HID 和蓝牙 HID；USB / 串口支持绝对与相对鼠标模式，蓝牙支持相对鼠标模式 |
| 虚拟媒体 | 通过 USB Mass Storage 挂载 ISO / IMG 镜像，支持虚拟光驱、虚拟 U 盘和 Ventoy 多镜像启动 |
| ATX 电源控制 | 支持 GPIO、USB HID / 串口继电器，实现开关机、强制关机和重启；GPIO 可检测电源与硬盘活动指示灯 |
| 网络唤醒 | 支持 Wake-on-LAN（WOL），可选择发送网卡并保存唤醒历史 |
| 音频传输 | 支持 Linux ALSA / Windows WASAPI 采集与 Opus 编码，通过 WebSocket / WebRTC 传输被控机音频 |
| USB 麦克风 | 通过 USB OTG UAC 将浏览器麦克风音频传入被控机 |
| USB 网络共享 | 支持 NCM / ECM / RNDIS 虚拟网卡，将被控机通过 USB 桥接到有线网络 |
| 远程客户端接入 | 内置 RustDesk 与 VNC 服务；RustDesk 支持 ID 服务与 IP 直连，VNC 支持 Tight JPEG / H.264 |
| RTSP 视频流 | 提供 H.264 / H.265 RTSP 视频流，支持用户名与密码认证 |

具体功能可用性取决于运行平台、硬件与驱动。

## 安装使用

预编译文件在 [GitHub Releases](https://github.com/mofeng-git/One-KVM/releases)。

### 使用 deb 安装（Debian / Ubuntu）

从 Releases 下载与本机架构匹配的 `one-kvm_*.deb`，在包所在目录执行：

```bash
sudo apt update
sudo apt install ./one-kvm_0.x.x_<arch>.deb
```

将文件名中的版本号与架构替换为实际下载的包名。

### 使用 Docker

**one-kvm** 和 **one-kvm-full** 均包含 One-KVM 主程序和 ttyd。完整版还在 `/usr/share/one-kvm/plugins/gostc.onepkg` 提供 GOSTC 插件包，默认不会自动启用。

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

### 访问 Web 与首次配置

浏览器访问 `http://<设备 IP>:8080`（飞牛 NAS 安装后为 8420 端口）。首次访问将引导完成初始配置。

## 许可证

One-KVM 在 [AGPL-3.0-only](LICENSE) 许可下发布。

## 使用规范

请仅将 One-KVM 用于合法用途，并遵守适用的法律法规。使用者有责任确保其已获授权连接和管理相关网络与设备。

## 赞助

本项目得到以下赞助商的支持：

**文件存储服务：**
- **[Huang1111公益计划](https://pan.huang1111.cn/s/mxkx3T1)** - 提供免登录下载服务

**云服务商**

- **[林枫云](https://www.dkdun.cn)** - 赞助了本项目服务器

  <img  height="128" alt="林枫云" src="https://docs.one-kvm.cn/img/36076FEFF0898A80EBD5756D28F4076C.png" />

  林枫云主营国内外地域的精品线路业务服务器、高主频游戏服务器和大带宽服务器。

- **[贝塔网络](https://my.beita.cc/?ref=github_onekvm)** - 赞助了本项目服务器

  <img height="128" alt="BTBT" src="https://github.com/user-attachments/assets/c442d5f5-d72f-4a07-b9f4-400a6a0c3f1e" />

  远程电脑、消费级GPU服务器、独服物理机，全自动在线交付。


如果您觉得 One-KVM 对您有所帮助，欢迎通过 **[为爱发电](https://afdian.com/a/silentwind)** 赞助我们。