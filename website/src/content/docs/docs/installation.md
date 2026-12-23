---
title: "Installation"
description: "Install, update and remove KosmoKrator on Linux and macOS."
sidebar:
  order: 3
---

KosmoKrator is one file of about 20 MB. It needs nothing else, but `git` is worth having: agents that write work in git worktrees.

| System | File in the [releases](https://github.com/OpenCompanyApp/kosmokrator/releases) |
| --- | --- |
| Linux, x86_64 | `kosmokrator-linux-x86_64` |
| Linux, ARM | `kosmokrator-linux-aarch64` |
| macOS, Apple silicon | `kosmokrator-macos-aarch64` |
| macOS, Intel | `kosmokrator-macos-x86_64` |

The Linux files are static and work on any distribution, Alpine included. On Windows, use WSL.

## With the script

```bash
curl -fsSL https://raw.githubusercontent.com/OpenCompanyApp/kosmokrator/main/install.sh | bash
```

It picks the right file, checks its checksum and puts it in `/usr/local/bin` as `kosmo`, with `kosmokrator` as a second name. For another folder:

```bash
curl -fsSL https://raw.githubusercontent.com/OpenCompanyApp/kosmokrator/main/install.sh | INSTALL_DIR="$HOME/.local/bin" bash
```

With a folder that belongs to you, updates don't need `sudo`.

## By hand

Download the file for your system and `checksums.sha256` from the release, then:

```bash
sha256sum --check --ignore-missing checksums.sha256   # shasum -a 256 on macOS
chmod +x kosmokrator-linux-x86_64
mv kosmokrator-linux-x86_64 ~/.local/bin/kosmo
```

A browser on macOS marks downloads. If macOS refuses to start the program, run `xattr -d com.apple.quarantine ~/.local/bin/kosmo`.

## From source

With [Rust](https://rustup.rs) and a C compiler:

```bash
git clone https://github.com/OpenCompanyApp/kosmokrator.git
cd kosmokrator
cargo build --release -p kosmo-cli
```

The program is `target/release/kosmo`.

## Update

```bash
kosmo update            # get the newest release
kosmo update --check    # only look
kosmo update --beta     # also take versions that are not finished
```

The download is checked and tried before it takes the place of the old one. The interface looks once a day for a new version and tells you; `ui.update_check: off` stops that. A program that was built from source is not updated this way.

## Remove

Delete `kosmo` and `kosmokrator` from the folder where they are. Sessions, memories, keys and settings are in `~/.kosmo`.
