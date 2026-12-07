# xpm — one `-S` for everything (Arch)

`xpm` is a fast, friendly package manager for Arch Linux. One command installs
from anywhere and lands you a real Arch package:

```bash
xpm -S vim                  # official repos
xpm -S aur:paru             # AUR (builds via makepkg)
xpm -S gh:morganamilo/paru  # any git forge, built from source
xpm -S deb:curl             # Debian/Ubuntu package, converted to Arch equivalent
xpm -S fedora:htop          # Fedora package, converted to Arch equivalent
```

> Working demo (`0.4.0-demo`). See [Status & roadmap](#status--roadmap).

## Why xpm?

- **One syntax.** No separate helpers for AUR, git builds, and foreign
  packages — a `source:` prefix picks the backend, bare names hit the
  official repos.
- **Shallow clones.** Git builds fetch one revision by default. Use `--depth`
  to request more history.
- **Foreign packages that actually run.** `.deb`/`.rpm` payloads are
  extracted, dependencies remapped through a versioned map (`registry/`),
  paths UsrMerged, foreign maintainer scripts excluded — then assembled into a real
  `.pkg.tar.zst` you install with `pacman -U`.
- **Safe by default.** Builds never run as root, foreign scripts never run
  raw, everything lands as a trackable Arch package (uninstall works).

## Install

Arch Linux, with `base-devel`, `git`, `libarchive` (`bsdtar`), and `zstd`:

```bash
git clone https://github.com/yasakei/xpm.git
cd xpm
cargo build --release
sudo install -Dm755 target/release/xpm /usr/local/bin/xpm
xpm --help
```

Or run in place: `cargo build` → `./target/debug/xpm`.

## Quickstart

```bash
# official repos (pacman-compatible, same DB + signatures)
xpm -S vim
xpm -Ss curl                 # search official + foreign + AUR hints
xpm -Si curl
xpm -Syu                     # full upgrade

# AUR — builds for real: clone → review → makepkg → pacman -U (with prompts)
xpm -Si aur:paru
xpm -S aur:hello
xpm -S aur:hello --noconfirm # yes to build + install (scripts/CI)

# from source — GitHub, Bitbucket, GitLab (+self-hosted), Codeberg, SourceHut, any URL
xpm -S gh:torvalds/linux --dry-run
xpm from-source https://github.com/octocat/Hello-World
xpm -S bb:myteam/myrepo
xpm -S gl:mygroup/myproj

# release assets — local files and direct download URLs
xpm -S ./Foo-1.2.AppImage
xpm -S ./tool-1.2-linux-x86_64.tar.gz

# foreign → Arch equivalent (assembles installable .pkg.tar.zst, offers pacman -U)
xpm -Si deb:curl
xpm -S deb:curl
xpm -S fedora:htop
xpm xconvert ./foo.deb -o ./out     # local .deb, binary RPM, or Alpine v2 APK
xpm xlist --foreign                 # what foreign stuff is installed

# maintenance
xpm bench curl               # resolve benchmark vs pacman
xpm mirrors                  # rank mirrors by latency
xpm clean --cache
```

Append `--dry-run` to any install to print the plan without doing it.

## Spec syntax

| Input | Source | Example |
|---|---|---|
| `pkg` | official Arch repos | `xpm -S vim` |
| `aur:pkg[=ver]` | AUR | `xpm -S aur:paru` |
| `gh:owner/repo[@ref]` | GitHub | `xpm -S gh:u/tool@v1.2.0` |
| `bb:owner/repo[@ref]` | Bitbucket | `xpm -S bb:team/repo` |
| `gl:[host:]group/proj[@ref]` | GitLab.com or self-hosted | `xpm -S gl:example.com:grp/proj` |
| `cb:owner/repo`, `srht:~user/repo` | Codeberg, SourceHut | `xpm -S cb:user/repo` |
| `https://…`, `git@…`, `ssh://…` | any git URL / tarball | `xpm -S https://github.com/u/r` |
| `deb:[release/]pkg[=ver]` | Debian/Ubuntu → Arch | `xpm -S deb:jammy/htop` |
| `fedora:[release/]pkg[=ver]` | Fedora → Arch | `xpm -S fedora:40/ripgrep` |
| local or HTTP(S) tarball / ZIP | prebuilt bundle or source release → Arch package | `xpm -S https://…/photocraft-0.5.0-linux-x86_64.tar.gz` |
| local or HTTP(S) AppImage | AppImage → Arch package (`/usr/bin`) | `xpm -S https://…/Foo-1.2.3-x86_64.AppImage` |
| `https://…foo.pkg.tar.zst` | Arch package → direct `pacman -U` | `xpm -S https://…/foo-1.0-1-x86_64.pkg.tar.zst` |
| `https://…foo.deb` / `.rpm` | foreign → Arch equivalent | `xpm -S https://…/foo_1.0_amd64.deb` |
| `path/to.pkg` | local `.deb`/`.rpm`/`.apk` | `xpm xconvert ./foo.deb` |

For a release URL, xpm downloads the asset once and gives makepkg the local
file or the already extracted source tree. Portable bundles keep their runtime
files under `/opt` and expose their commands in `/usr/bin`. AppImages are
installed executable in `/usr/bin`. Use `--keep` to retain the build and
download after installation, or `--force` to refresh a cached URL.

Shortcuts (optional): `%pkg` = `aur:`, `@u/r` = `gh:`, `$pkg` = `deb:`,
`#pkg` = `fedora:`. `$`/`#` **must be quoted** (`xpm -S '$curl'`) — prefer
`deb:`/`fedora:`, which need no quoting and tab-complete. A bare `user/repo`
is assumed to be GitHub (with a hint telling you so). There is no `git:`
prefix — you'll get an error suggesting what you meant.

Works with `-S`, `-Ss`, `-Si`, `-R` alike. Mixed transactions are fine:

```bash
xpm -S vim aur:paru gh:me/tool deb:jq fedora:htop
```

### Useful flags (all global)

| Flag | Effect |
|---|---|
| `--dry-run` | print the plan, change nothing |
| `--noconfirm` | yes to all prompts (scripts) |
| `--depth N` | git clone depth, `1` = shallow (default), `0` = full history |
| `--color auto\|always\|never` | `auto` disables color in pipes, honors `NO_COLOR` |
| `--release X` | foreign release pin (`--debian curl --release bookworm`) |
| `--aur / --debian / --fedora / --source` | long-form source selectors for scripts |
| `--keep` | keep `~/.cache/xpm` sources/build dirs (default: auto-delete on successful install; persist with `keep_cache = true` in `~/.config/xpm/config.toml`, `/etc/xpm.toml`, or `XPM_KEEP_CACHE=1`) |
| `--recursive / --nosave / --cascade / --unneeded` | `pacman -R` modifiers, also as `-Rs`/`-Rn`/`-Rc`/`-Ru` clusters (`xpm -Rsn pkg`) |

## Shell completion

TAB completes flags, subcommands, and installed package names (for `-R`/`-Si`):

```bash
# fish (dynamic, self-updating incl. installed pkgs)
COMPLETE=fish xpm > ~/.config/fish/completions/xpm.fish
# static script for any shell
xpm completions bash > /etc/bash_completion.d/xpm  # or zsh/fish/powershell/elvish
```

## Registry

The [proper, versioned registry](registry/README.md) behind foreign installs:

- `registry/dep-map.toml` — foreign → Arch dependency names (`libc6 → glibc`,
  `openssl-libs → openssl`, …). xpm also checks installed library owners and
  Arch package names. Add missing equivalents in `/etc/xpm/dep-map.toml`
  under `[debian]`, `[fedora]`, or `[alpine]`. Local entries extend the built-in map.
- `registry/index.json` — foreign pool index seed (package → download URL +
  upstream deps).
- `~/.local/share/xpm/manifest.json` — SBOM-lite log of everything xpm
  fetched/built (read via `xpm xlist`).

Adding a package = one JSON entry + any missing dep-map lines (see
`registry/README.md`).

## Safety model

- **Builds never run as root.** `makepkg` refuses root; xpm stops after
  clone+review when root and tells you to re-run as a user.
- **Foreign package scripts are excluded.** Converted packages contain the
  payload and Arch metadata. Pacman runs the Arch hooks already installed on
  the system. Use `--review-scripts` to inspect dependencies and payload paths.
- **No raw `make install`.** Source and foreign flows always produce a real
  Arch package (`PKGBUILD.xpm-synthesized` / `.pkg.tar.zst` with proper
  `.PKGINFO`), so `pacman -R` cleanly removes them and `/etc` files are
  tracked.
- **Official path uses your pacman DB and signatures.**

## How it works

```
-S spec → spec.rs (parse) → select backend
  ├─ official → pacman -S (same DB)
  ├─ aur:     → AUR RPC → git clone --depth=1 → makepkg → pacman -U
  ├─ gh:/bb:/…→ git clone → detect (cargo/go/cmake/meson/…) → synthesize PKGBUILD → build
  └─ deb:/fedora: → pool download → extract → dep remap → UsrMerge → assemble .pkg.tar.zst → pacman -U
```

The CLI and package backends share one Rust crate.

```
src/main.rs        CLI (-S/-Ss/-Si/-R/-Syu + subcommands)
src/spec.rs        unified spec parser (+ tests)
src/ui.rs          colors, spinners, prompts, timings
src/registry.rs    dep-map + index + manifest
src/pacman_cmd.rs  official backend (pacman subprocess; libalpm = next)
src/aur.rs         AUR RPC + clone + .SRCINFO parse
src/source.rs      forge fetch + build detect + PKGBUILD synthesize
src/convert.rs     deb/rpm inspect + dep remap + pkg assembly
```

## Status & roadmap

Done in this demo: official parity, AUR build+install, from-source
fetch+synthesize (+upstream-PKGBUILD builds), foreign convert+assemble+install,
`bench`/`mirrors`, manifest, pipe-safe colors. `cargo test` green.

Still ahead: `libalpm` binding, parallel downloader +
resolver cache, sandboxed (nspawn/bwrap) builds, chroot + `namcap` gates,
live upstream indexes + GPG, signing/CI, AUR publish.

## FAQ

**`unknown source prefix 'git:'`?**
There is no `git:` prefix. For GitHub use `gh:owner/repo` (or `@owner/repo`,
or the full `https://…` URL); GitLab is `gl:…`. The error message suggests
the fix.

**`$pkg` / `#pkg` expand to empty?**
Quote them (`'$curl'`), or better, use `deb:curl` / `fedora:htop`.

**`makepkg refuses root`?**
By design — build as your user, install with sudo. xpm prompts for the
`pacman -U` step.

**A registry download fails?**
Use the local package or a direct release URL with `xpm -S`. Registry entries pin a specific upstream release in `registry/index.json`.

## License

MIT.
