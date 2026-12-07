# xpm

Install Arch packages, AUR builds, and downloaded apps with the same command.
Pacman tracks Arch packages. Wine runs Windows installers in your user account.

```sh
xpm -S ripgrep           # Arch repository
xpm -S aur:paru          # AUR
xpm -S ./app.AppImage    # Local download
```

## Install xpm

Download the x86_64 Arch package from the [0.1.0-alpha release, revision 2](https://github.com/yasakei/xpm/releases/tag/v0.1.0-alpha-2), then install it with pacman.

```sh
sudo pacman -U ./xpm-0.1.0alpha-2-x86_64.pkg.tar.zst
```

For the current version on `main`, including Windows installer support, run `cargo install --locked --git https://github.com/yasakei/xpm.git --branch main xpm`.

## Where packages come from

Use `xpm -S` with a package name, a source prefix, a file path, or a direct download URL. You can mix them in one command, such as `xpm -S ripgrep aur:paru ./editor.deb`.

| Source | Example input | What xpm does |
| --- | --- | --- |
| Arch repositories | `ripgrep` | Installs through pacman using your configured repositories. |
| Arch User Repository | `aur:paru` | Fetches the PKGBUILD, shows its dependencies, and prompts to build and install. |
| Git repository | `gh:BurntSushi/ripgrep` | Detects the build system and prepares an Arch package with makepkg. |
| AppImage | `./editor.AppImage` | Packages the executable under `/usr/bin` so pacman can track and remove it. |
| Windows installer | `./Setup.exe` | Opens the installer with Wine. Also accepts a direct HTTP or HTTPS URL ending in `.exe`. |
| Tarball or ZIP | `./tool.tar.gz` | Builds a source release or packages a prebuilt bundle. Portable apps keep their runtime files together under `/opt`. |
| Native Arch package | `./tool.pkg.tar.zst` | Hands the package to `pacman -U`. |
| Debian, RPM, or Alpine v2 package | `./editor.deb`, `./tool.rpm`, `./tool.apk` | Maps dependencies to Arch packages and builds a `.pkg.tar.zst`. |
| Built-in foreign registry | `deb:jammy/htop`, `fedora:40/ripgrep` | Downloads and converts a release listed in xpm’s registry. |

For remote AppImages and release archives, xpm downloads the asset once and reuses it for the build. Supported archives include gzip, bzip2, xz, and Zstandard tarballs, plus ZIP.

Run `xpm -S "./Setup.exe"` to open the Windows setup wizard. If Wine is missing, xpm offers to install it through pacman. Wine uses `~/.wine` by default. To choose a separate installation directory, run `WINEPREFIX="$HOME/.wine-editor" xpm -S ./Setup.exe`. Use `wine uninstaller` with the same prefix to remove the application.

<details>
<summary>Git hosts, shortcuts, and source selectors</summary>

| Host | Input |
| --- | --- |
| GitHub | `gh:owner/repo` or `owner/repo` |
| GitLab | `gl:group/project` or `gl:git.example.org:group/project` |
| Bitbucket | `bb:owner/repo` |
| Codeberg | `cb:owner/repo` |
| SourceHut | `srht:~user/repo` |
| Other Git hosts | An HTTPS URL, an `ssh://` URL, or a `git@host:path` address |

Append `@branch` or `@tag` to a forge input to select the checkout for inspection. In this alpha, generated Git recipes fetch the upstream default ref when makepkg builds them.

Short forms include `%paru` for the AUR, `@owner/repo` for GitHub, `'$curl'` for Debian, and `'#htop'` for Fedora. Quote the last two so the shell passes them through. Scripts can also select a source with `--aur`, `--source`, `--debian`, or `--fedora`. For example, `xpm --debian htop --release jammy` selects the Ubuntu registry entry. Append `=version` to a foreign registry input to require that exact listed version.

</details>

## Build or convert a package

**From source.** Run builds as your regular user with Git and `base-devel` installed. Use `from-source` to fetch a checkout and inspect the recipe before building. xpm recognizes upstream PKGBUILDs, Cargo, Go, CMake, Meson, Autoconf, and Make.

```sh
xpm from-source gh:BurntSushi/ripgrep
xpm from-source gh:BurntSushi/ripgrep --build
```

For a Git repository with its own PKGBUILD, xpm builds it and prints the manual install command.

**From another distribution.** Use `xconvert` to choose where the Arch package is written. With `--review-scripts`, xpm shows dependency mappings and payload paths for approval. It excludes foreign maintainer scripts and offers to install the result with pacman.

```sh
xpm xconvert ./editor.deb -o ./out --review-scripts
```

xpm checks the dependency map, installed packages, and configured pacman repositories. For example, it resolves Fedora’s `python3-gobject` to `python-gobject` and `xorg-x11-server-Xvfb` to `xorg-server-xvfb`. For command and library paths, it checks installed owners and the local pacman file database. Run `sudo pacman -Fy` to refresh that database.

xpm warns when it finds a newer numeric release of the same application installed or in your Arch repositories. An older release can still build. If dependencies are unresolved, xpm lists them before building, points out older shared libraries it can identify, and keeps the download for retry. You can supply known equivalents in `/etc/xpm/dep-map.toml`. See the [registry guide](registry/README.md).

**Private Debian libraries.** When an app needs an older shared library, xpm can convert the library’s own Debian package into a private Arch package. For example, xpm includes a checksum-pinned source for Debian’s x86_64 `libicu72`. Use `--with-modules` to accept a known module, or supply library packages yourself. Repeat `--module-deb` if one library depends on another.

```sh
xpm -S ./app.deb --with-modules
xpm -S ./app.deb --module-deb ./libexample1.deb
xpm -R xpm-foreign-app
```

Linking uses `patchelf` and `readelf` (Arch packages `patchelf` and `binutils`). xpm links matching ELF dependencies to libraries under `/usr/lib/xpm/modules/`. Pacman tracks each module, so another app can reuse it and `xpm -R` removes it with its last dependent. This supports library-only DEBs. Packages that require Debian services, maintainer scripts, or libraries loaded by application-specific paths can still require a Debian environment.

## Everyday commands

| Task | Command |
| --- | --- |
| Search packages | `xpm -Ss ripgrep` |
| Search the AUR or the built-in foreign registry | `xpm -Ss aur:paru` or `xpm -Ss deb:htop` |
| Inspect a package and its dependencies | `xpm -Si ripgrep` or `xpm -Si ./editor.deb` |
| Refresh databases and upgrade Arch packages | `xpm -Syu` |
| Remove an installed package | `xpm -R ripgrep` |
| Also remove its unneeded dependencies | `xpm -Rs ripgrep` |
| See xpm’s build and install records | `xpm xlist` or `xpm xlist --foreign` |

Use the installed package name for removal. For example, a converted Debian package named `editor` is removed with `xpm -R xpm-foreign-editor`.

<details>
<summary>Build options, cache, and terminal tools</summary>

- **Preview and prompts.** Append `--dry-run` to preview an install. An AUR preview still fetches the recipe. `--noconfirm` accepts xpm’s build and install prompts.
- **Clone depth.** Git clones are shallow by default. Use `--depth N` for more history or `--depth 0` for a full clone. The `from-source --chroot` and `--reproducible` switches print build guidance in this alpha.
- **Cache.** Use `--keep` to retain downloads and build directories under `~/.cache/xpm`. An unchanged generated Git build can reuse its cached package. Use `--force` to rebuild it or refresh a cached release asset. To keep the cache by default, set `keep_cache = true` in `~/.config/xpm/config.toml` or export `XPM_KEEP_CACHE=1`. Clear it with `xpm clean --cache`.
- **Pacman operations.** `-Sy` refreshes repository databases and `-Su` upgrades using the current databases. Removal also accepts `--nosave`, `--cascade`, and `--unneeded`, including combinations such as `-Rns`.
- **Diagnostics.** `xpm mirrors` ranks configured mirrors by response time. `xpm bench ripgrep` compares package lookup times with `pacman -Si`.
- **Shell completion and color.** Run `xpm completions bash` to print a completion script for Bash, or select Zsh, Fish, Elvish, or PowerShell. For dynamic Fish completion, run `COMPLETE=fish xpm | source` in Fish. Choose terminal colors with `--color auto`, `--color always`, or `--color never`.

</details>

Run `xpm --help` or `xpm <command> --help` for the full syntax.

**License** · MIT
