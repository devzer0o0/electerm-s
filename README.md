# Electerm S

**English** · [简体中文](README.zh-CN.md)

**[Download Electerm S 6.7.0 for Apple Silicon (ZIP)](https://github.com/devzer0o0/electerm-s/releases/download/v6.7.0/Electerm-S-6.7.0-macOS-arm64.zip)** · [Release notes](https://github.com/devzer0o0/electerm-s/releases/tag/v6.7.0) · [SHA-256 checksum](https://github.com/devzer0o0/electerm-s/releases/download/v6.7.0/Electerm-S-6.7.0-macOS-arm64.zip.sha256)

Electerm S is an independent Rust rewrite of [Electerm](https://github.com/electerm/electerm), optimized for **Apple Silicon Macs running macOS 15 or later**. It focuses on local terminals, SSH, SFTP and FTP. To keep the app small, this version omits RDP, VNC, SPICE, Telnet, serial connections and the built-in browser.

## Install on macOS

1. Download the ZIP and its SHA-256 checksum to the same folder. From that folder in Terminal, run `shasum -a 256 -c Electerm-S-6.7.0-macOS-arm64.zip.sha256`. Check that the result says `OK`.
2. If you're upgrading, quit the previous version and back up your workspace. If you're switching from the Electron app, [export your bookmarks first](#migrate-from-electerm).
3. Unzip the archive, drag `Electerm S.app` into Applications and open it.

> The public build has an ad hoc signature and has not been notarized by Apple. If macOS can't verify the developer, check the download source and checksum before following [Apple's guidance](https://support.apple.com/en-us/102445). A change in signing identity may prompt you to authorize Keychain access again.

**Switch the interface to English.** New workspaces default to Simplified Chinese. Open **设置** (Settings) → **通用** (General). Under **外观** (Appearance), set **语言** (Language) to **English**.

## How fast does the terminal start?

On an M4 Pro, the median time from launch to the first correct reply to a cursor position query fell from **907 ms** in Electerm 6.6.6 to **225 ms** in Electerm S 6.7.0. That's about **0.68 seconds saved per launch**. After writing 512 KiB of text, the median time to receive a reply fell from 32.97 ms to 6.81 ms.

![Electerm S vs. Electerm on an M4 Pro. Time to terminal readiness fell 75.2%, response time after 512 KiB of output fell 79.4%, process tree RSS fell 83.1%, and app size fell 82.3%.](docs/performance-6.7.0.en.svg)

Both ARM64 apps ran on the same Mac. Each had one warm-up run, followed by six rounds with alternating launch order. The two builds differ in features, terminal engines and defaults. The results cover local terminal performance only. SSH handshakes and network throughput were outside the test. Summing resident memory (RSS) across processes can count shared pages more than once.

[Raw results (CSV)](docs/performance-6.7.0.csv) · [Test methodology (Chinese)](docs/PERFORMANCE.md) · [User guide (Chinese)](docs/NATIVE-6.7.0.md) · [Bookmark feature comparison (Chinese)](docs/BOOKMARKS.md)

## Native architecture

Rust manages sessions and workspaces. Rune renders the interface with Metal, and Alacritty handles pseudoterminals and terminal escape sequences. SSH and SFTP can share an authenticated connection. The app uses macOS OpenSSH, curl and Keychain, with a small amount of Objective-C for device owner authentication. It builds and runs without Electron, Node.js or a WebView. Optional transfer tools run as separate processes.

## Build from source

Development and testing target Apple Silicon. Intel Macs are untested. Install the Xcode Command Line Tools and a recent stable Rust toolchain. The tested Rust version was 1.100.1. The first build may download dependencies, including the Rune revision pinned in `Cargo.lock`.

Run these commands from the repository root.

```sh
scripts/package-mac
open "dist/Electerm S.app"
```

To include trzsz and Zmodem, install Homebrew and run `ELECTERM_S_TRANSFERS=1 scripts/package-mac` for the first build. Subsequent builds reuse `temp/transfer-tools`.

The packaging script updates the app in `dist` and leaves Applications untouched. It does not notarize the app. To sign the first build with a local certificate, set `ELECTERM_S_SIGN_IDENTITY` to the certificate's SHA-1 fingerprint. Later builds reuse the existing signing identity by default and stop if its private key is missing. A first build without a specified identity uses an ad hoc signature.

For development, run `scripts/cargo run --locked`. The wrapper looks for Cargo on `PATH` first, then in the project's local toolchain cache. Restart the app after switching to the system title bar.

## Keychain and local authorization

The first time you access connection credentials, login scripts or the command archive, macOS asks you to authenticate with Touch ID or another available method. The app saves the authorization in your login keychain. It normally persists across reconnections, restarts and upgrades signed with the same identity.

If you cancel, restart the app to try again. To revoke authorization, quit the app and use Keychain Access to delete only the `device-owner-v1` item for the service `org.electerm.s.native.authorization`.

Passwords, scripts and private keys have separate Keychain entries. The app reports access failures and never approves system prompts automatically or caches plaintext passwords to skip authentication. Unlock your keychain if it is locked. Server passwords, SSH multi-factor authentication and file permissions still apply.

For consistent Keychain access across local builds, use the same development certificate. Ad hoc signatures can change between builds. Keep unsigned debug builds separate from your everyday workspace.

## Features in 6.7.0

| Area | What you can do | Limits and behavior |
| --- | --- | --- |
| Terminal | Search with ⌘F. Split panes side by side with ⌘D or stack them with ⇧⌘D. Set encoding, environment variables, background color, image previews and output logging per bookmark. | Two panes at a time. Inline PNG previews use OSC 1337. |
| Connections | Use SSH jump hosts, certificates, agent key fingerprints, proxies, tunnels and interactive MFA. Reference a password stored for another bookmark. | Use OpenSSH aliases for separate identities on each hop. The app discards one-time passwords. |
| Monitoring | View CPU, memory, root filesystem usage and custom command output in an SSH session. | Uses the authenticated connection and commands available on the remote host. |
| Files | Edit and compare remote text, drag files from Finder, transfer or delete in batches, and optionally use trzsz and Zmodem. | Editing supports regular UTF-8 files up to 1 MiB. Terminal transfers run independently of the file panel. |
| Bookmarks | Search with ⌘K, nest groups, pin the sidebar, drag to reorder, select multiple entries, open groups and preview JSON or OpenSSH imports. | Imports filter sensitive fields. Metadata updates require a matching ID and destination. |
| Themes and sync | Check contrast, create high-contrast copies of themes and sync through a secret Gist, WebDAV or a custom HTTPS endpoint. | Enable automatic sync for the current session. Remote changes pause sync until you confirm. |

Use ⌘K to find a bookmark. Open the bookmark editor to create, import or export bookmarks.

## Workspace and privacy

- The workspace lives at `~/Library/Application Support/Electerm S/workspace.json`. Only one instance can write to a workspace directory at a time. Normal startup leaves the original Electerm database untouched. SSH uses your local OpenSSH configuration and trusted host keys.
- The bookmark editor imports JSON and OpenSSH configuration files. New JSON bookmarks get fresh IDs. The importer clears executable paths, keys, jump hosts and tunnel settings. Check each destination and restore authentication and routing before connecting. Legacy backups with multiple jump hosts stop the import. Unsupported protocols are skipped.
- Electerm S stores passwords in its own Keychain service and excludes them from bookmark exports. To use an isolated workspace with Keychain reads and writes disabled, set `ELECTERM_S_DATA_DIR` to an absolute path. Bookmarks, history and sync files can still reveal hostnames, usernames and paths.
- Manual sync overwrites the dedicated remote file. It includes selected bookmark metadata, font size, theme name, sidebar icons and double-click preferences. Bookmarks with proxies, jump hosts or custom SSH configuration files are excluded. Use private storage you control.
- Raw output logs and sync files may contain sensitive data. Logging and sync are off by default.
- FTP checks directory listings for name conflicts. Concurrent remote writes can still cause conflicts. Canceling a transfer may leave a partial remote file.

## Migrate from Electerm

If you already use the native Electerm S workspace, upgrade in place. To switch from the Electron app, back up your data and export your bookmarks as JSON in the original app. In Electerm S, open the bookmark editor, import the JSON file and review the preview before confirming. Set up your keys and login options again.

The two apps use separate data directories. The source tree contains only the native client and its supporting files. Legacy databases, decryption tools, personal workspaces and signed apps are excluded.

For SSH and local bookmarks, edit login scripts under **Bookmarks → Authentication → Login script (登录脚本)**. Scripts run on connection and reconnection. Testing a connection skips them. SSH Expect matches prompts one line at a time and stops the remaining steps after a 10-second timeout. You can stop it manually from the terminal's bottom bar.

## Run the tests

```sh
scripts/check
```

This runs formatting checks, Clippy, a debug build with Rune test scenes and the full test suite. Test dependencies are only used during development. SSH, SFTP and FTP tests run on the loopback interface. Each SSH test generates a temporary host key and password and pins the host key in a temporary directory. Migration tests use synthetic data. UI tests replay Rune events to check layout and interactions.

After packaging a signed app, use it to test SSH password callbacks and migration. UI replay continues to use the debug build.

```sh
ELECTERM_S_TEST_APP="$PWD/dist/Electerm S.app/Contents/MacOS/electerm-s" scripts/check
```

After running `scripts/check`, you can render an offscreen preview of the `home`, `bookmark`, `settings`, `themes`, `terminal` or `files` scene.

```sh
target/debug/electerm-s --scene home --size 1480x850 --scale 1 --snap /tmp/electerm-home.png --settle
```

## Credits and licenses

Electerm S is released under the [MIT + NO CLAUDE license (MITNC-1.0)](LICENSE). It is based on [Electerm](https://github.com/electerm/electerm) by ZHAO Xudong: the app icon and wordmark come from Electerm and remain under Electerm's [MIT license](LICENSE.electerm), the interface icons from Ant Design, and the themes and translations from Electerm's theme and language packages. The source and app bundle include the relevant licenses.

The optional standalone transfer tools [trzsz-go](https://github.com/trzsz/trzsz-go) and [lrzsz](https://www.ohse.de/uwe/software/lrzsz.html) use the MIT and GPL licenses, respectively. Builds that include these tools ship their licenses, the corresponding lrzsz source archive and the build script in `Contents/Resources/TransferTools`.
