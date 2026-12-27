# 构建 One-KVM

下面的命令都从仓库根目录执行。第一次下载源码时运行以下两条命令。已有本地仓库可以跳过。

```bash
git clone https://github.com/mofeng-git/One-KVM.git
cd One-KVM
```

- 给 Windows 系统使用，按 [Windows 构建说明](windows/README.md) 导出 EXE。只安装了 Docker 也能编译。
- 给 Debian 或 Ubuntu 使用，可以[直接编译可执行文件](cross/README.md)，也可以[打成 DEB 包](debian/README.md)交给系统安装。
- 给 OpenWrt 使用，先确认固件的软件包架构，再按 [OpenWrt 构建说明](openwrt/README.md) 生成 APK。
- 只改了某个插件，可以[单独打包插件](cross/README.md#插件)。

## 前端

本地编译主程序前，先用 Node.js 24 生成网页。首次构建或更新了前端依赖时，运行以下命令。

```bash
(cd web && npm ci && npm run build)
```

只改了页面代码时，运行 `(cd web && npm run build)` 即可。确认 `web/dist/index.html` 已更新，再编译主程序。已经生成的 EXE、DEB、APK 和镜像不会跟着网页文件一起更新。

Windows Dockerfile 和 GitHub Actions 会自行构建前端。单独打包插件也可以跳过这一步。

## Docker

这里构建的是在 Linux 上运行的镜像。准备好 [Linux 编译环境](cross/README.md)，生成前端后，下面两种方式任选一种。

### 第一次构建

以下命令构建 amd64 精简版。脚本先调用 `cross` 编译主程序，再把镜像加载到本机 Docker。

```bash
bash build/package-docker.sh --build --platform linux/amd64 --tag local --load
docker image inspect one-kvm:local --format '{{.Os}}/{{.Architecture}}'
```

给 ARM 设备构建时，把平台改为 `linux/arm64` 或 `linux/arm/v7`。如果构建机和目标设备架构不同，Buildx 需要能运行目标架构的程序。可以用 `docker buildx inspect --bootstrap` 查看支持的平台。

### 已经编译过主程序

去掉 `--build` 就能复用 `target/` 下同架构的可执行文件。比如刚打完 amd64 的 DEB 包，可以直接用下面的命令制作带插件的镜像。

```bash
bash build/package-docker.sh --platform linux/amd64 --variant full --tag local --load
docker image inspect one-kvm-full:local --format '{{.Os}}/{{.Architecture}}'
```

| 版本 | 默认镜像名 | 包含的内容 |
| --- | --- | --- |
| `minimal`（默认） | `one-kvm` | 主程序和运行所需的文件，可自行安装插件 |
| `full` | `one-kvm-full` | 额外提供该架构支持的官方插件和 ttyd 程序 |

完整版会重新构建插件并下载所需工具，即使省略了 `--build` 也需要 `cross` 和网络。容器首次启动时会安装随镜像提供的插件。用户卸载过的插件不会在每次重启时重新安装。

脚本会在 `build-staging/` 内准备文件，再调用 [Dockerfile.runtime](Dockerfile.runtime)。直接以仓库根目录为上下文构建这个 Dockerfile 会缺少主程序和运行库。

### 发布多架构镜像

`--load` 一次只支持一个平台。要让不同架构的设备共用同一个镜像名，先用 `docker login` 登录仓库，再把下面的 `your-account` 换成自己的账号。**这条命令会上传镜像。**

```bash
bash build/package-docker.sh --build --platform linux/amd64,linux/arm64,linux/arm/v7 \
  --registry docker.io/your-account --tag test --push
```

## GitHub Actions

在仓库的 **Actions** 页面选择工作流，点击 **Run workflow**，选择要编译的分支。

- [Build](../.github/workflows/build.yml) 会生成 Windows EXE、Linux DEB、OpenWrt APK 和插件包。编译完成后，在本次运行页的 **Artifacts** 下载。只想测试时保留默认设置即可。要创建 GitHub 预发布版，勾选 `publish_release`，并填写 `release_tag`。
- [Docker](../.github/workflows/docker.yml) 会构建并推送精简版和完整版镜像。手动运行时可以指定标签和平台。推送以 `v` 开头的 Git 标签也会触发这个工作流。使用自己的仓库时，先修改工作流中的镜像地址并配置登录凭据。
