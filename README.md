# xpm

Install Arch packages, AUR builds, and downloaded apps with the same command.
xpm uses pacman to install and track each package.

```sh
xpm -S ripgrep           # Arch repository
xpm -S aur:paru          # AUR
xpm -S ./app.AppImage    # Local download
```

## Install xpm

Download the x86_64 Arch package from the [0.1.0-alpha release](https://github.com/yasakei/xpm/releases/tag/v0.1.0-alpha), then install it with pacman.

```sh
sudo pacman -U ./xpm-0.1.0alpha-1-x86_64.pkg.tar.zst
```

To build from source with Rust and Git, run `cargo install --locked --git https://github.com/yasakei/xpm.git --tag v0.1.0-alpha xpm`.

## Install a downloaded app

Pass the file path or its direct download URL to `xpm -S`. xpm can package AppImages, tarballs, and ZIP archives. It can also convert Debian packages, binary RPMs, and Alpine v2 APKs into Arch packages.

```sh
xpm -S ./tool.tar.gz
xpm -S ./editor.deb
```

To build from a GitHub repository, use `xpm -S gh:owner/repo`. To preview an install, append `--dry-run`.

## Everyday commands

| Task | Command |
| --- | --- |
| Search for a package | `xpm -Ss ripgrep` |
| Show package details | `xpm -Si ripgrep` |
| Remove a package | `xpm -R ripgrep` |
| Upgrade Arch packages | `xpm -Syu` |

Run `xpm --help` for all commands and flags. For Debian and Fedora registry entries and dependency mappings, see the [registry guide](registry/README.md).

**License** · MIT
