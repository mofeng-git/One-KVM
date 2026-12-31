<div align="center">
  <h1>One-KVM</h1>
  <p><strong>A free, easy-to-use, open-source IP-KVM solution built with Rust and Tokio</strong></p>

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

## Installation and setup

### Windows, Debian / Ubuntu and OpenWrt

Download the package for your operating system and CPU architecture from [GitHub Releases](https://github.com/mofeng-git/One-KVM/releases).

### Docker

The standard **one-kvm** image includes One-KVM. You can [install plugins](docs/plugins.md) as needed. On first startup, **one-kvm-full** installs all official plugins supported on your architecture.

```bash
docker run --name one-kvm -itd \
  --privileged=true --restart unless-stopped \
  -v /dev:/dev -v /sys:/sys \
  --net=host \
  silentwind0/one-kvm-full
```

If downloads are slow, try the Aliyun mirror. Use `registry.cn-hangzhou.aliyuncs.com/silentwind/one-kvm-full` for the full image or `registry.cn-hangzhou.aliyuncs.com/silentwind/one-kvm` for the standard image.

### fnOS NAS

Search for One-KVM in the **App Store** on your fnOS NAS and install it there.

### Open the web interface

Open `http://<device-ip>:8080` in your browser. If you installed One-KVM from the fnOS App Store, use port `8420`. The first time you connect, One-KVM walks you through setup.

If the capture card appears after startup, One-KVM retries every three seconds. When a card is selected, it waits for that card and uses the configured format, resolution and frame rate. In multi-target mode, assign a capture card to each computer.

### Paste Unicode text

In the paste dialog, select the operating system of the computer you control. Try a few characters in a blank text editor first. If the input method is unavailable, keystrokes may trigger application shortcuts.

- On Windows, set the string value `EnableHexNumpad` to `1` under `HKEY_CURRENT_USER\Control Panel\Input Method`. Sign out, sign back in and switch to English input.
- On macOS, select the Unicode Hex Input source.
- On Linux, use an application or input method that supports Ctrl+Shift+U.

Windows and macOS hex input supports the Basic Multilingual Plane only. The dialog lists unsupported characters and skips them when sending.

## Platform support

| Feature | Windows (x64 / x86) | Linux AMD64 | Linux ARM64 | Linux ARMv7 | OpenWrt x64 | OpenWrt ARM64 | OpenWrt ARMv7 |
|---|---|---|---|---|---|---|---|
| Hardware encoding | QSV, NVENC, AMF | VA-API, QSV | RKMPP, V4L2 M2M, Allwinner AVE (VE) | RKMPP, V4L2 M2M | V4L2 M2M | RKMPP, V4L2 M2M | RKMPP, V4L2 M2M |
| Hardware decoding | — | — | RKMPP, V4L2 M2M | RKMPP, V4L2 M2M | — | RKMPP, V4L2 M2M | RKMPP, V4L2 M2M |
| HID drivers | CH9329 | CH9329, Bluetooth (BlueZ) | OTG, CH9329, CH9329 + OTG, Bluetooth (BlueZ) | OTG, CH9329, CH9329 + OTG, Bluetooth (BlueZ) | CH9329, Bluetooth (BlueZ) | OTG, CH9329, CH9329 + OTG, Bluetooth (BlueZ) | OTG, CH9329, CH9329 + OTG, Bluetooth (BlueZ) |
| Video capture | DirectShow | V4L2 (USB UVC) | V4L2 (USB UVC, MIPI CSI, RK3588 HDMI IN) | V4L2 (USB UVC, MIPI CSI) | V4L2 (USB UVC) | V4L2 (USB UVC, MIPI CSI, RK3588 HDMI IN) | V4L2 (USB UVC, MIPI CSI) |
| Virtual media | — | — | ISO / IMG, Ventoy | ISO / IMG, Ventoy | — | ISO / IMG, Ventoy | ISO / IMG, Ventoy |
| USB OTG extensions | — | — | UAC, NCM / ECM / RNDIS (NetworkManager bridging) | UAC, NCM / ECM / RNDIS (NetworkManager bridging) | — | UAC, NCM / ECM / RNDIS (netifd bridging) | UAC, NCM / ECM / RNDIS (netifd bridging) |
| Audio capture | WASAPI | ALSA | ALSA | ALSA | ALSA | ALSA | ALSA |
| ATX power control | Serial relay, WOL | Serial relay, USB HID relay, WOL | GPIO, serial relay, USB HID relay, WOL | GPIO, serial relay, USB HID relay, WOL | Serial relay, USB HID relay, WOL | GPIO, serial relay, USB HID relay, WOL | GPIO, serial relay, USB HID relay, WOL |

> Additional notes
> - **Video codecs.** Hardware encoders support H.264 and H.265. VA-API also supports VP8 and VP9. Hardware decoding is limited to MJPEG through RKMPP or V4L2 M2M. On Amlogic devices, these features require the One-KVM author's Amlogic V4L2 M2M driver.
> - **Official Linux and OpenWrt builds.** Linux AMD64 ships with FFmpeg hardware encoders for VA-API and QSV. To use NVENC or AMF, compile One-KVM against FFmpeg with the corresponding encoders enabled. Linux ARM64 DEB packages and Docker images enable the `allwinner` feature and include the `libvencoder` runtime libraries. The device must expose `/dev/cedar_dev_ve2`, as on the A733. OpenWrt ARM64 and ARMv7 enable the `rkmpp` feature and support RKMPP and V4L2 M2M encoding. The ARM64 musl build omits `allwinner`. OpenWrt x64 supports hardware encoding through V4L2 M2M only. VA-API and QSV are unavailable in this build.
> - **Kernel requirements.** See [One-KVM-OS](https://github.com/mofeng-git/One-KVM-OS) for kernel configuration and patches. USB Gadget requires `CONFIG_USB_GADGET`, `CONFIG_USB_CONFIGFS` and the relevant functions (`F_HID`, `F_MASS_STORAGE`, `F_UAC1/UAC2` or `F_NCM/ECM/RNDIS`). Set the USB controller to peripheral or dual-role mode in the device tree. HID remote wakeup and reliable unbinding and rebinding require the PiKVM `f_hid` and DWC2 patches (`1001`–`1003`). Virtual media uses the mass storage patches (`2001`, `2002`) for virtual CD-ROM support and separate SCSI inquiry strings for flash drives and CD-ROMs. USB audio requires the `u_audio` patch (`6001`) to fix initialization during suspend. Amlogic requires the complete Linux 6.12 patch series in `vendor/meson-codec`, VDEC/HCODEC device tree nodes, `CONFIG_VIDEO_MESON_VENC`, `CONFIG_VIDEO_MESON_VDEC`, CMA and codec firmware. These enable H.264 encoding on the S805, S905 and S912, HEVC encoding on the S912/GXM, and MJPEG decoding on the S805. Rockchip requires a BSP kernel with MPP support and enabled MPP nodes in the board's device tree.
> - **USB OTG.** Keyboard and mouse input, virtual media, USB microphone forwarding and USB network sharing require Linux USB Gadget, configfs and a USB device controller (UDC). Most AMD64 machines lack a UDC. On ARM devices running OpenWrt, install the USB Gadget kernel modules for the features you plan to use.

### Gamepad forwarding

With the OTG HID driver selected, enable **Gamepad** under **System → HID** and save. The gamepad is off by default. When multimedia keys and the gamepad are both enabled, they share one USB interface. Keyboard and mouse interfaces stay unchanged. Saving reconnects USB devices. If the target has trouble recognizing them, turn off **Gamepad** and save to restore the previous layout.

Open the console over HTTPS. Connect a controller to the device running the browser, press a controller button, then choose **Gamepad → Start forwarding** in the toolbar. Keep the panel open while playing. Closing it, switching to another browser tab or unplugging the controller stops forwarding and releases input.

## Building from source

To run One-KVM without compiling it, download a package from [GitHub Releases](https://github.com/mofeng-git/One-KVM/releases) or use the Docker image above.

Choose a guide based on what you want to build. The guides are in Chinese. Run the commands from the repository root.

| Output | Supported architectures | Build guide |
| --- | --- | --- |
| Windows executable and plugins | x64, x86 | [Build an EXE with Docker or on Linux](build/windows/README.md) |
| Linux executable | x86_64, ARM64, ARMv7 | [Compile with cross](build/cross/README.md) |
| Debian / Ubuntu package | amd64, arm64, armhf | [Create a DEB package](build/debian/README.md) |
| Linux Docker image | amd64, arm64, arm/v7 | [Choose the minimal or full image](build/README.md#docker) |
| OpenWrt package and plugins | x86_64, aarch64_generic, arm_cortex-a5_vfpv4 | [Build an APK with the SDK](build/openwrt/README.md) |
| Individual Linux plugins | x86_64, ARM64, ARMv7 | [Create .onepkg files](build/cross/README.md#插件) |

**After changing the web UI, rebuild it before compiling the main program.** One-KVM embeds the files in `web/dist` into the executable. If you recompile only the Rust code, you may still see the old interface. The Windows Dockerfile and GitHub Actions build the UI automatically.

```bash
(cd web && npm ci && npm run build)
```

To build on GitHub, follow the [GitHub Actions guide](build/README.md#github-actions).

## License

One-KVM is released under the [AGPL-3.0-only](LICENSE) license.

## Usage policy

Please use One-KVM only for lawful purposes and comply with applicable laws and regulations. Users are responsible for ensuring they are authorized to connect to and manage the relevant networks and devices.

## Sponsorship

<table>
  <tr>
    <td width="33%" valign="top">
      <code>File hosting</code><br>
      <a href="https://pan.huang1111.cn/s/mxkx3T1"><img src="https://docs.one-kvm.cn/img/huang1111.png" height="56" alt="Huang1111"></a><br>
      <a href="https://pan.huang1111.cn/s/mxkx3T1"><strong>Huang1111 public-interest program</strong></a><br>
      <sub>Provides downloads without requiring an account</sub>
    </td>
    <td width="33%" valign="top">
      <code>Cloud service provider</code><br>
      <a href="https://www.dkdun.cn"><img src="https://docs.one-kvm.cn/img/36076FEFF0898A80EBD5756D28F4076C.png" height="56" alt="林枫云"></a><br>
      <a href="https://www.dkdun.cn"><strong>林枫云</strong></a><br>
      <sub>Primarily provides premium-route servers in domestic and international regions, high-frequency game servers, and high-bandwidth servers.</sub>
    </td>
    <td width="33%" valign="top">
      <code>Cloud service provider</code><br>
      <a href="https://my.beita.cc/?ref=github_onekvm"><img src="https://docs.one-kvm.cn/img/btbt.png" height="56" alt="Beta Network"></a><br>
      <a href="https://my.beita.cc/?ref=github_onekvm"><strong>Beta Network</strong></a><br>
      <sub>Remote computers, consumer GPU servers, and dedicated physical machines with fully automated online delivery.</sub>
    </td>
  </tr>
</table>

If you find One-KVM helpful, you are welcome to sponsor us through **[Afdian](https://afdian.com/a/silentwind)**.
