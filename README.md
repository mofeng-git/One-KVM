<div align="center">
  <h1>One-KVM</h1>
  <p><strong>An open-source, free, simple and easy-to-use IP-KVM solution powered by Rust and Tokio</strong></p>

  <p><a href="README.zh-CN.md">简体中文</a> · <a href="README.md">English</a></p>

  [![GitHub Release](https://img.shields.io/github/v/release/mofeng-git/One-KVM)](https://github.com/mofeng-git/One-KVM/releases)
  [![GitHub stars](https://img.shields.io/github/stars/mofeng-git/One-KVM?style=social)](https://github.com/mofeng-git/One-KVM/stargazers)
  [![GitHub forks](https://img.shields.io/github/forks/mofeng-git/One-KVM?style=social)](https://github.com/mofeng-git/One-KVM/network/members)
  [![GitHub issues](https://img.shields.io/github/issues/mofeng-git/One-KVM)](https://github.com/mofeng-git/One-KVM/issues)
</div>

<div align="center">

![One-KVM web console](https://one-kvm.cn/hero-app-effect.png)

</div>

Full documentation is available at the [One-KVM Rust documentation site](https://docs.one-kvm.cn/).

## Features

**Core**

| Feature | Capabilities |
|---------|--------------|
| Video capture & streaming | Supports USB HDMI capture cards, MIPI CSI, and RK3588 HDMI IN; provides MJPEG, WebRTC (H.264 / H.265 / VP8 / VP9), and direct H.264 over WebSocket |
| Video encoding | Supports VAAPI / QSV / NVENC / AMF / RKMPP / V4L2 M2M hardware encoding, optional Allwinner VE, and software encoding as a fallback |
| Keyboard & mouse | Supports USB OTG HID, CH340 + CH9329 serial HID, and Bluetooth HID; absolute and relative mouse modes over USB / serial, relative mouse mode over Bluetooth |
| Virtual media | Mounts ISO / IMG images through USB Mass Storage; supports virtual CD-ROM, virtual USB drive, and Ventoy multi-image boot |
| ATX power control | Supports GPIO and USB HID / serial relays for power on/off, forced shutdown, and reset; GPIO can detect power and disk activity LEDs |
| Wake-on-LAN | Supports Wake-on-LAN (WOL) with selectable network interface and wake history |
| Audio streaming | Supports Linux ALSA / Windows WASAPI capture with Opus encoding; streams audio from the controlled computer over WebSocket / WebRTC |
| USB microphone | Forwards browser microphone audio to the controlled computer through USB OTG UAC |
| USB network sharing | Supports NCM / ECM / RNDIS virtual adapters to bridge the controlled computer to a wired network over USB |
| Remote client access | Built-in RustDesk and VNC services; RustDesk supports ID server and direct IP connection, VNC supports Tight JPEG / H.264 |
| RTSP video | Provides H.264 / H.265 RTSP streams with username and password authentication |

Feature availability depends on the platform, hardware, and drivers.

## Installation

Prebuilt packages are available on [GitHub Releases](https://github.com/mofeng-git/One-KVM/releases).

### Install with deb (Debian / Ubuntu)

Download the `one-kvm_*.deb` matching your architecture from Releases, then run the following from the directory containing the package:

```bash
sudo apt update
sudo apt install ./one-kvm_0.x.x_<arch>.deb
```

Replace the version and architecture in the filename with the actual downloaded package name.

### Docker

Images come in two variants: **one-kvm** (the One-KVM main program + ttyd) and **one-kvm-full** (also includes optional extensions such as gostc, easyfrpc, easytier-core, easytier-cli, and frpc). Choose one as needed.

```bash
docker run --name one-kvm -itd \
  --privileged=true --restart unless-stopped \
  -v /dev:/dev -v /sys:/sys \
  --net=host \
  silentwind0/one-kvm-full
```

If pulls are slow, you can use the Aliyun mirror instead, for example `registry.cn-hangzhou.aliyuncs.com/silentwind/one-kvm-full` (the same applies to the `one-kvm` image: replace `silentwind0/one-kvm` with `registry.cn-hangzhou.aliyuncs.com/silentwind/one-kvm`).

### fnOS NAS

One-KVM is available in the fnOS **app store**; simply search and install it on your NAS.

### Accessing the web UI and first-time setup

Open `http://<device-ip>:8080` in a browser (port 8420 after installing on fnOS). The first visit guides you through initial setup.

## License

One-KVM is released under the [AGPL-3.0-only](LICENSE) license.

## Usage policy

Please use One-KVM only for lawful purposes and comply with applicable laws and regulations. Users are responsible for ensuring they are authorized to connect to and manage the relevant networks and devices.

## Sponsorship

This project is supported by the following sponsors:

**File hosting service:**

- **[Huang1111 public-interest program](https://pan.huang1111.cn/s/mxkx3T1)** — provides login-free download service

**Cloud service providers**

- **[林枫云](https://www.dkdun.cn)** — sponsored the project's servers

  <img height="128" alt="林枫云" src="https://docs.one-kvm.cn/img/36076FEFF0898A80EBD5756D28F4076C.png" />

  林枫云 primarily provides premium-route servers in domestic and international regions, high-frequency game servers, and high-bandwidth servers.

- **[Beta Network](https://my.beita.cc/?ref=github_onekvm)** — sponsored the project's servers

  <img height="128" alt="BTBT" src="https://github.com/user-attachments/assets/c442d5f5-d72f-4a07-b9f4-400a6a0c3f1e" />

  Remote computers, consumer GPU servers, and dedicated physical machines with fully automated online delivery.

If you find One-KVM helpful, you are welcome to sponsor us through **[Afdian](https://afdian.com/a/silentwind)**.
