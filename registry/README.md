# xpm registry (proper, versioned)

Demo registry. Production moves this to a signed remote + sqlite cache
(`crates/xpm-db` in plans); format stays compatible.

## Files

- `dep-map.toml` — foreign dep -> Arch, `version = N`. `xpm -Si deb:X`
  shows mapped names and missing equivalents. The converter also checks the
  pacman databases for installed or repository-provided capabilities, common
  Python and Xorg package names, and owners of commands, shared libraries,
  and pkg-config files. For an unmapped Debian library such as `libfoo2`,
  xpm also checks for the owner of `/usr/lib/libfoo.so.2`.
  A mapping such as `"libssl3" = "so:libssl.so.3"` selects the owner of that ABI.
  xpm checks installed files and versioned SONAMEs in the sync database first.
  A repository file lookup requires a unique package owner and a local
  file database (`sudo pacman -Fy`).
  Add local overrides to the matching distribution section of `/etc/xpm/dep-map.toml`.
- `modules.toml` describes private Debian runtime libraries. Each entry pins
  the Debian version, architecture, source checksum, and library filenames.
  Additional entries can go in `~/.config/xpm/modules.toml` using the same
  format. Sources accept HTTPS URLs and absolute paths to local DEBs.
- `index.json` — foreign pool seed: `{os, release, name, version, arch,
  pool, sha256, depends}`. `lookup_foreign(os, release, name)` prefers exact
  release, then any release. Extend by appending entries (keep `version`
  bumped).
- `~/.local/share/xpm/manifest.json` (local, SBOM-lite) — every
  `from-source`/foreign/AUR fetch records `{spec, origin, version,
  arch_pkg, url}`. `xpm xlist [--foreign]` reads it.

## Adding a package

```json
{"os": "debian", "release": "bookworm", "name": "foo", "version": "1.0-1",
 "arch": "amd64", "pool": "https://.../foo_1.0-1_amd64.deb",
 "sha256": "<fill>", "depends": ["libc6"]}
```

```toml
[debian]
"libfoo1" = "foo"
```

Then: `xpm -Si deb:foo` → mapped deps → `xpm -S deb:foo [--dry-run]`.
