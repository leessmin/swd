# swd

[English](README.md)

在 Linux 上启动一个后台终端会话，然后从当前终端和浏览器接入。两边共享同一个 Shell、工作目录和运行中的程序。每个会话由独立的后台进程托管，断开连接后仍可重新接入。网页资源随 Rust 二进制一起打包。

## 安装发行包

从 [GitHub Releases](https://github.com/leessmin/swd/releases) 下载对应发行版的 x86-64 安装包。

| 发行版 | 包格式 | 安装命令 |
| --- | --- | --- |
| Arch Linux | `.pkg.tar.zst` | `sudo pacman -U ./swd-*-x86_64.pkg.tar.zst` |
| Debian 12 或更新版本 | `.deb` | `sudo apt install ./swd_*_amd64.deb` |
| RHEL 9 及其兼容发行版 | `.rpm` | `sudo dnf install ./swd-*.el9.x86_64.rpm` |

每个版本附带 `SHA256SUMS`，可用于校验三个发行包。

## 从源码运行

在装有 Rust 和 Cargo 的 Linux 机器上，从项目目录运行以下命令。

```sh
cargo install --path .
swd
```

也可以在项目目录直接执行 `cargo run`。启动时会打印会话 ID、网页链接和管理命令，并接入当前终端。把完整的 `Web` 链接复制到浏览器，就能进入同一个会话。

### 创建并管理会话

```sh
swd new                               # 创建随机 5 位小写字母名称的会话
swd new --name work                   # 创建指定名称的会话
swd new --name work --bind '#'        # 仅允许服务器本机访问网页端口（SSH 转发时使用）
swd new --name logs -- journalctl -f  # 在会话中运行指定命令
swd ls                               # 列出运行中的会话
swd -r work                          # 在当前终端恢复会话
swd -r -f work                       # 强制接管已占用的会话
swd link work                        # 找回完整网页链接
swd stop work                        # 结束会话并关闭网页服务
```

从源码运行子命令时，在 `cargo run --` 后面加上参数，例如 `cargo run -- link work`。如果存在同名会话，可把 `ls` 显示的完整 ID 传给 `-r`、`link` 或 `stop`。也可以用 `-ls` 列出会话。

按 **Ctrl+]**，松开后按小写 **d**，可分离会话并返回原来的 Shell。连按两次 **Ctrl+]** 可把这个组合键传给当前程序。关闭网页或分离终端后，会话继续运行。退出 Shell、结束会话启动的程序或执行 `stop` 后，该会话的后台进程和网页服务随之退出。

## 从手机或另一台电脑访问

网页默认监听 `0.0.0.0`，端口由系统分配。需要固定端口，或者启动后立即返回原终端时，可以使用以下命令。

```sh
swd new --name work --port 3000 --detach
```

在另一台设备上，打开打印的、该设备可以访问的服务器 IP 链接。完整链接包含 `#` 后的随机密钥，持有它即可操作该会话。直接访问使用 HTTP，适合可信网络。

如果通过 SSH 转发访问，先在服务器上将监听限制为本机。
`--bind '#'` 是 `--bind 127.0.0.1` 的简写，只接受服务器本机的连接；`--bind '*'` 是 `--bind 0.0.0.0` 的简写，允许其他设备通过网络访问。由于 `#` 和 `*` 在 Shell 中有特殊含义，使用简写时要加引号。`--bind` 是 `swd new` 的选项，可用 `swd new --help` 查看。

```sh
swd new --name work --bind '#' --port 3000 --detach
```

然后在访问设备上执行以下命令，并打开服务器打印的 `127.0.0.1` 完整链接。

```sh
ssh -N -L 3000:127.0.0.1:3000 user@server
```

## 界面与语言

- 网页随浏览器的首选语言显示简体中文或英文，其他语言回退到英文。可用右上角的语言按钮切换，浏览器会按页面来源（地址和端口）记住选择。
- 网页配色跟随系统的浅色或深色设置，内置 JetBrainsMono Nerd Font Mono，支持 Oh My Zsh 主题常用的 Powerline 分隔符和 Nerd Font 图标。
- 网页终端会随窗口和手机可见区域调整大小。所有客户端共享同一个 PTY，列数取最窄的视口。有网页在线时，行数取最小的网页可见区域，较矮的本地窗口可能只显示部分画面。

命令行帮助默认跟随系统的终端语言。中文环境显示中文，其他环境显示英文。

```sh
swd --help
swd new --help
cargo run -- --help
```

程序依次读取 `LC_ALL`、`LC_MESSAGES`、`LANG` 中第一个非空的设置。临时切换语言时，可以在命令前加 `SWD_LANG=zh` 或 `SWD_LANG=en`。

## 内置网页资源

[`web/vendor`](web/vendor) 包含 xterm.js 5.5.0、Fit Addon 0.10.0、daisyUI 5.5.19 的 Light 和 Night 主题及 Button 和 Status 样式，以及 JetBrainsMono Nerd Font Mono 3.5.1 的常规和粗体 WOFF2 字体。资源随二进制一起分发，许可证随供应商文件提供。

## 发布版本

更新并提交 `Cargo.toml` 和 `Cargo.lock` 中的版本号，再推送对应的 `vX.Y.Z` 标签。[发布工作流](.github/workflows/release.yml) 会为三个发行版打包，在各自的容器内验证安装，再一起发布。也可以在 Actions 页面手动运行，并从该次运行的 Artifacts 下载测试包。
