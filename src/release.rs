//! Wrap a local or downloaded release in a native makepkg build.
use crate::source::{self, BuildSys, UrlKind};
use crate::{
    cache_dir, makepkg_args, maybe_clean, pacman_cmd, record_manifest, ui, Cli, ManifestEntry,
};
use anyhow::{ensure, Context, Result};
use source::shell_quote as quote;
use std::fs;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;

pub fn is_release(input: &str) -> bool {
    matches!(
        source::url_kind(input),
        UrlKind::Tarball | UrlKind::AppImage
    )
}

pub fn package_name(input: &str) -> Result<String> {
    let (name, _) = source::asset_name_version(input).context("missing asset name")?;
    let name = name.to_ascii_lowercase().replace(
        |c: char| !(c.is_ascii_alphanumeric() || "+._-".contains(c)),
        "-",
    );
    let name = name.trim_matches(['.', '-']);
    ensure!(
        !name.is_empty(),
        "cannot derive a package name from {input}"
    );
    Ok(name.to_owned())
}

// Keep a portable application's private files together. Expose only its public commands.
fn binary_install(root: &Path, name: &str) -> Result<String> {
    if root.join("usr").is_dir() {
        // A filesystem payload can contain packaging metadata from another format.
        let dirs: Vec<_> = ["usr", "etc", "opt", "var", "boot", "srv"]
            .into_iter()
            .filter(|dir| root.join(dir).is_dir())
            .collect();
        return Ok(format!("cp -a -- {} \"$pkgdir/\"", dirs.join(" ")));
    }
    let entries = fs::read_dir(root)?.collect::<std::io::Result<Vec<_>>>()?;
    let prefix_dirs = ["bin", "lib", "lib64", "share", "include", "libexec"];
    if root.join("bin").is_dir()
        && entries
            .iter()
            .all(|e| prefix_dirs.contains(&e.file_name().to_str().unwrap_or("")))
    {
        return Ok("install -d \"$pkgdir/usr\"\n  cp -a -- . \"$pkgdir/usr/\"".into());
    }
    let mut body = format!("install -d \"$pkgdir/opt/{name}\" \"$pkgdir/usr/bin\"\n  cp -a -- . \"$pkgdir/opt/{name}/\"");
    let mut programs = std::collections::BTreeMap::new();
    for dir in [root.to_owned(), root.join("bin")] {
        if !dir.is_dir() || dir.is_symlink() {
            continue;
        }
        for entry in fs::read_dir(&dir)? {
            let path = entry?.path();
            let Some(filename) = path.file_name().and_then(|s| s.to_str()) else {
                continue;
            };
            if filename.starts_with('.') || filename.ends_with(".so") || filename.contains(".so.") {
                continue;
            }
            let Ok(real) = path.canonicalize() else {
                continue;
            };
            if !real.starts_with(root)
                || !real.is_file()
                || real.metadata()?.permissions().mode() & 0o111 == 0
            {
                continue;
            }
            programs.insert(filename.to_owned(), path.strip_prefix(root)?.to_owned());
        }
    }
    ensure!(
        !programs.is_empty(),
        "no build file or executable found in {}",
        root.display()
    );
    for (filename, relative) in programs {
        let target = quote(&format!("/opt/{name}/{}", relative.display()));
        body.push_str(&format!(
            "\n  ln -s -- {target} \"$pkgdir/usr/bin/\"{}",
            quote(&filename)
        ));
    }
    Ok(body)
}

fn payload_root(tree: &Path) -> Result<PathBuf> {
    let mut root = tree.to_owned();
    loop {
        let items = fs::read_dir(&root)?.collect::<std::io::Result<Vec<_>>>()?;
        if items.len() != 1 || !items[0].file_type()?.is_dir() {
            return Ok(root);
        }
        let dir = &items[0];
        if ["usr", "bin", "etc", "opt", "lib", "share"]
            .contains(&dir.file_name().to_str().unwrap_or(""))
        {
            return Ok(root);
        }
        root = dir.path();
    }
}

fn recipe(
    name: &str,
    version: &str,
    input: &str,
    asset: &str,
    payload: Option<(&Path, &Path, &BuildSys)>,
    local: bool,
) -> Result<String> {
    let mut build_fn = String::new();
    let mut makedeps = String::new();
    let mut deps = "'glibc'";
    let mut options = "'!strip' '!debug' '!purge' 'staticlibs' 'libtool'";
    let install = if let Some((tree, root, sys)) = payload {
        let directory = quote(
            root.strip_prefix(tree)?
                .to_str()
                .context("non-UTF-8 build path")?,
        );
        let cd = format!("cd \"$srcdir/payload\"/{directory}");
        build_fn =
            format!("prepare() {{\n  mkdir -p payload\n  bsdtar -xf {asset} -C payload\n}}\n");
        let body = if matches!(sys, BuildSys::Unknown) {
            binary_install(root, name)?
        } else {
            let (tools, build, install) = source::build_steps(sys);
            makedeps = tools.to_owned();
            if matches!(sys, BuildSys::Meson) && root.join("Cargo.toml").exists() {
                makedeps.push_str(" cargo");
            }
            deps = "'glibc' 'gcc-libs'";
            options = "'!lto'";
            build_fn.push_str(&format!("build() {{\n  {cd}\n  {build}\n}}\n"));
            install.into()
        };
        format!("{cd}\n  {body}")
    } else {
        deps = "'glibc' 'fuse2'";
        format!("install -Dm755 -- \"$srcdir/{asset}\" \"$pkgdir/usr/bin/{name}\"")
    };
    let source = if local {
        quote(asset)
    } else {
        quote(&format!("{asset}::{input}"))
    };
    let upstream = if local {
        String::new()
    } else {
        format!("url={}\n", quote(input))
    };
    Ok(format!(
        r#"# Generated by xpm from a release asset
pkgname={name}-xpm
pkgver={version}
pkgrel=1
pkgdesc='Arch package of {name}'
arch=('{arch}')
{upstream}license=('unknown')
depends=({deps})
makedepends=({makedeps})
provides=('{name}')
conflicts=('{name}')
options=({options})
source=({source})
noextract=('{asset}')
sha256sums=('SKIP')

{build_fn}
package() {{
  {install}
}}
"#,
        arch = std::env::consts::ARCH,
        version = quote(version)
    ))
}

pub fn install(input: &str, local: bool, build: bool, cli: &Cli) -> Result<()> {
    let name = package_name(input)?;
    let filename = source::asset_filename(input);
    let kind = source::url_kind(input);
    let suffix = if kind == UrlKind::AppImage {
        "AppImage"
    } else {
        "archive"
    };
    let asset = format!("release.{suffix}");
    let original = if local {
        Some(fs::canonicalize(input).with_context(|| format!("open {input}"))?)
    } else {
        None
    };
    let identity = original.as_ref().and_then(|p| p.to_str()).unwrap_or(input);
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut hash = DefaultHasher::new();
    identity.hash(&mut hash);
    let cache = cache_dir()
        .join("releases")
        .join(format!("{name}-{:016x}", hash.finish()));
    fs::create_dir_all(&cache)?;
    let lock = fs::File::open(&cache)?;
    lock.lock()?;
    let dir = cache.join("build");
    fs::create_dir_all(&dir)?;
    let file = dir.join(&asset);
    if let Some(original) = original {
        ensure!(original.is_file(), "expected a file at {input}");
        if !file.is_symlink() {
            symlink(original, &file)?;
        }
    } else if !file.is_file() || cli.force {
        let part = dir.join("download.part");
        ui::fetch_url(input, &part, &filename)?;
        fs::rename(part, &file)?;
    } else {
        ui::info(&format!("reusing {}", file.display()));
    }

    let tree = dir.join("src/payload");
    let mut root = dir.clone();
    let mut sys = BuildSys::Unknown;
    let payload = if kind == UrlKind::Tarball {
        if tree.exists() {
            fs::remove_dir_all(&tree)?;
        }
        fs::create_dir_all(&tree)?;
        let st = Command::new("bsdtar")
            .arg("-xf")
            .arg(&file)
            .arg("-C")
            .arg(&tree)
            .status()?;
        ensure!(st.success(), "could not extract {filename}");
        root = payload_root(&tree)?;
        sys = source::detect(&root);
        Some((tree.as_path(), root.as_path(), &sys))
    } else {
        None
    };
    let version = source::asset_name_version(input)
        .and_then(|(_, v)| v)
        .unwrap_or_else(|| source::guess_version(&root))
        .replace(
            |c: char| !(c.is_ascii_alphanumeric() || ".+_".contains(c)),
            ".",
        );
    let upstream = matches!(sys, BuildSys::Pkgbuild);
    let build_dir = if upstream { &root } else { &dir };
    if !upstream {
        fs::write(
            dir.join("PKGBUILD"),
            recipe(&name, &version, input, &asset, payload, local)?,
        )?;
    }
    ui::info(&format!("review {}", build_dir.join("PKGBUILD").display()));
    let record = |arch_pkg| {
        record_manifest(ManifestEntry {
            spec: input.into(),
            origin: if matches!(sys, BuildSys::Unknown) {
                "bin"
            } else {
                "src"
            }
            .into(),
            version: version.clone(),
            arch_pkg,
            url: input.into(),
        })
    };
    if !build || pacman_cmd::is_root() {
        record(format!("{name}-xpm (fetched, unbuilt)"))?;
        ui::hint(&format!(
            "build as a regular user with makepkg -s in {}",
            build_dir.display()
        ));
        return Ok(());
    }
    if !ui::confirm("build the release with makepkg?", cli.noconfirm) {
        return Ok(());
    }
    let mut makepkg = Command::new("makepkg");
    makepkg.current_dir(build_dir).args(makepkg_args(cli));
    if kind == UrlKind::Tarball && !upstream {
        // Inspection already extracted this exact source into makepkg's srcdir.
        makepkg
            .arg("--noextract")
            .arg(format!("BUILDDIR={}", dir.display()));
    }
    ensure!(
        makepkg.status()?.success(),
        "makepkg failed in {}",
        build_dir.display()
    );
    let list = Command::new("makepkg")
        .current_dir(build_dir)
        .arg("--packagelist")
        .output()?;
    ensure!(
        list.status.success(),
        "makepkg could not list the built packages"
    );
    let built: Vec<PathBuf> = String::from_utf8(list.stdout)?
        .lines()
        .map(PathBuf::from)
        .filter(|p| p.is_file())
        .collect();
    ensure!(!built.is_empty(), "makepkg produced no package");
    let pkg = crate::pick_pkg(&built);
    ui::ok(&format!("built {}", pkg.display()));
    record(pkg.display().to_string())?;
    if ui::confirm("install the package with pacman -U?", cli.noconfirm) {
        let mut args = vec!["-U".to_owned()];
        if cli.noconfirm {
            args.push("--noconfirm".into());
        }
        args.push(pkg.display().to_string());
        pacman_cmd::pacman(&args, false)?;
        maybe_clean(&dir, cli, "release build");
    } else {
        ui::hint(&format!("install later: sudo pacman -U {}", pkg.display()));
    }
    Ok(())
}
