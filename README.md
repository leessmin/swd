# swd

[简体中文](README.zh-CN.md)

Start a background terminal session on Linux and access it from your current terminal and a browser. Both clients share the same shell, working directory, and running programs. Each session has its own background process, so you can disconnect and reconnect later. The Rust binary includes the web assets.

## Install a prebuilt package

Download the x86-64 package for your distribution from [GitHub Releases](https://github.com/leessmin/swd/releases).

| Distribution | Package | Install command |
| --- | --- | --- |
| Arch Linux | `.pkg.tar.zst` | `sudo pacman -U ./swd-*-x86_64.pkg.tar.zst` |
| Debian 12 or newer | `.deb` | `sudo apt install ./swd_*_amd64.deb` |
| RHEL 9 and compatible distributions | `.rpm` | `sudo dnf install ./swd-*.el9.x86_64.rpm` |

Each release includes a `SHA256SUMS` file for checking all three packages.

## Quick start from source

On Linux with Rust and Cargo installed, run these commands from the project directory.

```sh
cargo install --path .
swd
```

You can also run `cargo run` directly from the project directory. On startup, swd prints the session ID, web links, and management commands, then attaches your current terminal. Open a complete `Web` link to join the same session in a browser.

### Create and manage sessions

```sh
swd new                               # Start a session with a random five-letter name
swd new --name work                   # Start a named session
swd new --name work --bind '#'        # Allow web access only from the server (for SSH forwarding)
swd new --name logs -- journalctl -f  # Run a specific command in a session
swd ls                               # List active sessions
swd -r work                          # Reattach in the current terminal
swd link work                        # Retrieve the full web links
swd stop work                        # End the session and its web service
```

When running from source, put subcommands after `cargo run --`, as in `cargo run -- link work`. If several sessions share a name, pass the full ID shown by `ls` to `-r`, `link`, or `stop`. You can also list sessions with `-ls`.

Press **Ctrl+]**, release it, then press lowercase **d** to detach and return to your original shell. Press **Ctrl+]** twice to send the shortcut to the running program. The session keeps running when you detach or close the browser tab. Exiting the shell, ending the program started in the session, or running `stop` closes the session's background process and web service.

## Access from a phone or another computer

The web service listens on `0.0.0.0` by default and uses an automatically assigned port. This command chooses a fixed port and returns to your terminal immediately.

```sh
swd new --name work --port 3000 --detach
```

On the other device, open a printed link with a server IP address that the device can reach. The complete link includes a random access key after `#`. Anyone with that link can operate the session. Direct connections use HTTP and are suitable for trusted networks.

To access the terminal over an SSH tunnel, first bind to loopback on the server.
`--bind '#'` is shorthand for `--bind 127.0.0.1`, so the web service accepts connections only from the server itself. `--bind '*'` is shorthand for `--bind 0.0.0.0`, allowing access from other devices. Quote these values because `#` and `*` have special meaning in the shell. `--bind` is an option to `swd new`; see `swd new --help` for the full option list.

```sh
swd new --name work --bind '#' --port 3000 --detach
```

Then run the following command on the client device and open the complete `127.0.0.1` link printed by the server.

```sh
ssh -N -L 3000:127.0.0.1:3000 user@server
```

## Interface and language

- The web interface follows your browser's preferred languages and supports Simplified Chinese and English, with English as the fallback. Use the language button in the top right to switch. The browser remembers your choice for that page origin (address and port).
- The web interface follows the system light or dark setting. It includes JetBrainsMono Nerd Font Mono for Powerline separators and Nerd Font icons commonly used by Oh My Zsh themes.
- The web terminal resizes with the window and the visible area on mobile. All clients share one PTY. The narrowest viewport sets the column count. When browsers are connected, the smallest visible browser viewport sets the row count, so a shorter local terminal may show only part of the screen.

CLI help follows the system locale in your terminal. It displays Chinese for Chinese locales and English otherwise.

```sh
swd --help
swd new --help
cargo run -- --help
```

The program uses the first nonempty setting among `LC_ALL`, `LC_MESSAGES`, and `LANG`. To switch languages for one command, prefix it with `SWD_LANG=zh` or `SWD_LANG=en`.

## Bundled web assets

[`web/vendor`](web/vendor) contains xterm.js 5.5.0, Fit Addon 0.10.0, daisyUI 5.5.19 Light and Night themes and Button and Status styles, and regular and bold JetBrainsMono Nerd Font Mono 3.5.1 WOFF2 fonts. The assets ship in the binary, and the vendor files include their license notices.

## Publish a release

Update and commit the version in `Cargo.toml` and `Cargo.lock`. Push a matching tag in the form `vX.Y.Z`. The [release workflow](.github/workflows/release.yml) builds the packages, installs each one in its distribution container, and publishes them together. You can also run the workflow manually from the Actions tab to download test packages as workflow artifacts.
