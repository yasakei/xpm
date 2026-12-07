use crate::spec::Spec;
use anyhow::{Context, Result};
use std::path::{Path, PathBuf};

pub fn clone_url(spec: &Spec) -> Result<String> {
    Ok(match spec {
        Spec::Github { owner, repo, .. } => format!("https://github.com/{owner}/{repo}.git"),
        Spec::Bitbucket { owner, repo, .. } => format!("https://bitbucket.org/{owner}/{repo}.git"),
        Spec::Gitlab { host, path, .. } => format!("https://{host}/{path}.git"),
        Spec::Codeberg { owner, repo, .. } => format!("https://codeberg.org/{owner}/{repo}.git"),
        Spec::Sourcehut { user, repo, .. } => format!("https://git.sr.ht/{user}/{repo}"),
        Spec::Url { url, .. } => url.clone(),
        _ => anyhow::bail!("not a source spec"),
    })
}

pub fn git_ref(spec: &Spec) -> Option<String> {
    match spec {
        Spec::Github { git_ref, .. }
        | Spec::Bitbucket { git_ref, .. }
        | Spec::Gitlab { git_ref, .. }
        | Spec::Codeberg { git_ref, .. }
        | Spec::Sourcehut { git_ref, .. }
        | Spec::Url { git_ref, .. } => git_ref.clone(),
        _ => None,
    }
}

pub fn dirname(spec: &Spec) -> String {
    let base = match spec {
        Spec::Github { repo, .. } | Spec::Bitbucket { repo, .. } | Spec::Codeberg { repo, .. } => repo.clone(),
        Spec::Sourcehut { repo, .. } => repo.trim_start_matches('~').to_string(),
        Spec::Gitlab { path, .. } => path.rsplit('/').next().unwrap_or("src").to_string(),
        Spec::Url { url, .. } => match asset_name_version(url) {

            Some((n, _)) => n,
            None => url.rsplit('/').next().unwrap_or("src").trim_end_matches(".git").to_string(),
        },
        _ => "src".to_string(),
    };
    base.replace(|c: char| !(c.is_alphanumeric() || c == '-' || c == '_' || c == '.'), "-")
}

pub fn asset_filename(url: &str) -> String {
    url.split(['?', '#']).next().unwrap_or(url).rsplit('/').next().unwrap_or("asset").to_string()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UrlKind {
    Git,
    Tarball,
    ArchPkg,
    ForeignPkg,
    AppImage,
}

pub fn url_kind(url: &str) -> UrlKind {
    let lower = url.to_lowercase();
    let path = lower.split(['?', '#']).next().unwrap_or(lower.as_str());
    if path.ends_with(".pkg.tar.zst") {
        UrlKind::ArchPkg
    } else if path.ends_with(".deb") || path.ends_with(".rpm") || path.ends_with(".apk") {
        UrlKind::ForeignPkg
    } else if path.ends_with(".appimage") {
        UrlKind::AppImage
    } else if [".tar.gz", ".tgz", ".tar.bz2", ".tbz2", ".tar.xz", ".txz", ".tar.zst", ".tzst", ".zip"]
        .iter()
        .any(|s| path.ends_with(s))
    {
        UrlKind::Tarball
    } else {
        UrlKind::Git
    }
}

const ASSET_SUFFIXES: &[&str] = &[
    ".pkg.tar.zst", ".tar.gz", ".tar.bz2", ".tar.xz", ".tar.zst", ".tgz", ".tbz2", ".txz", ".tzst", ".zip", ".appimage", ".deb", ".rpm", ".apk", ".git",
];

pub fn split_name_version(stem: &str) -> (String, Option<String>) {
    let mut name_parts: Vec<&str> = vec![];
    let mut version: Option<String> = None;
    let mut done = false;
    for part in stem.split(['-', '_']) {
        if !done {
            let stripped = part.strip_prefix('v').unwrap_or(part);
            let looks_ver = !stripped.is_empty()
                && stripped.chars().next().map(|c| c.is_ascii_digit()).unwrap_or(false)
                && (stripped.contains('.') || (part.starts_with('v') && stripped.chars().all(|c| c.is_ascii_digit())));
            if looks_ver {
                version = Some(stripped.to_string());
                done = true;
                continue;
            }
            name_parts.push(part);
        }
    }
    let name = if name_parts.is_empty() { stem.to_string() } else { name_parts.join("-") };
    (name, version)
}

pub fn asset_name_version(url: &str) -> Option<(String, Option<String>)> {
    match url_kind(url) {
        UrlKind::Tarball | UrlKind::AppImage | UrlKind::ArchPkg | UrlKind::ForeignPkg => {
            let mut stem = asset_filename(url);
            let lower = stem.to_lowercase();
            for sfx in ASSET_SUFFIXES {
                if lower.ends_with(sfx) {
                    stem.truncate(stem.len() - sfx.len());
                    break;
                }
            }
            let (name, ver) = split_name_version(&stem);
            Some((name, ver))
        }
        UrlKind::Git => None,
    }
}

pub fn payload_root(dir: &Path) -> PathBuf {
    let mut cur = dir.to_path_buf();
    for _ in 0..4 {
        let entries: Vec<PathBuf> = std::fs::read_dir(&cur)
            .map(|r| {
                r.filter_map(|e| e.ok())
                    .map(|x| x.path())
                    .filter(|p| p.file_name().map(|s| !s.to_string_lossy().starts_with("PKGBUILD")).unwrap_or(true))
                    .collect()
            })
            .unwrap_or_default();
        if entries.len() == 1 && entries[0].is_dir() && !entries[0].is_symlink() {
            cur = entries[0].clone();
        } else {
            break;
        }
    }
    cur
}

#[cfg(unix)]
fn is_executable(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(p).map(|m| m.permissions().mode() & 0o111 != 0).unwrap_or(false)
}

#[cfg(not(unix))]
fn is_executable(_p: &Path) -> bool {
    false
}

pub fn plan_bin(root: &Path, pkgname: &str) -> Vec<(String, String, bool)> {
    fn walk(dir: &Path, root: &Path, pkgname: &str, out: &mut Vec<(String, String, bool)>, depth: u8) {
        if depth > 5 {
            return;
        }
        let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)
            .map(|r| r.filter_map(|e| e.ok()).map(|x| x.path()).collect())
            .unwrap_or_default();
        entries.sort();
        for p in entries {
            if p.is_dir() {
                walk(&p, root, pkgname, out, depth + 1);
                continue;
            }
            if !p.is_file() {
                continue;
            }
            let rel = p.strip_prefix(root).unwrap_or(&p).to_string_lossy().replace('\\', "/");
            let fname = p.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
            let lower = fname.to_lowercase();
            if lower.ends_with(".appimage") {
                out.push((rel, format!("/usr/bin/{pkgname}"), true));
            } else if lower.ends_with(".desktop") {
                out.push((rel, format!("/usr/share/applications/{fname}"), false));
            } else if rel.starts_with("share/") {
                let dest = format!("/usr/{rel}");
                out.push((rel, dest, false));
            } else if lower.ends_with(".so") || lower.contains(".so.") {
                out.push((rel, format!("/usr/lib/{pkgname}/{fname}"), true));
            } else if is_executable(&p) && !lower.ends_with(".sh") {
                out.push((rel, format!("/usr/bin/{fname}"), true));
            } else if (lower.ends_with(".svg") || lower.ends_with(".png") || lower.ends_with(".xpm")) && depth <= 2 {
                out.push((rel, format!("/usr/share/pixmaps/{fname}"), false));
            } else if rel.starts_with("metainfo/") || lower.ends_with(".metainfo.xml") || lower.ends_with(".appdata.xml") {
                out.push((rel, format!("/usr/share/metainfo/{fname}"), false));
            }
        }
    }
    let mut out = vec![];
    walk(root, root, pkgname, &mut out, 0);
    out
}

pub fn synthesize_bin_pkgbuild(name: &str, version: &str, url: &str, asset: &str, prefix: &str, entries: &[(String, String, bool)]) -> String {
    let mut installs = String::new();
    for (rel, dest, exec) in entries {
        let mode = if *exec { "755" } else { "644" };
        installs.push_str(&format!("  install -Dm{mode} \"{prefix}{rel}\" \"$pkgdir{dest}\"\n"));
    }
    format!(
        r#"# Generated by xpm from a prebuilt release asset (binary install, REVIEW before building)
pkgname={name}-xpm
pkgver={version}
pkgrel=1
pkgdesc="xpm binary install of {url}"
arch=('x86_64')
url="{url}"
license=('unknown')
depends=('glibc')
options=('!strip')
provides=('{name}')
conflicts=('{name}')
source=("{asset}::{url}")
sha256sums=('SKIP')

package() {{
{installs}}}
"#
    )
}

#[derive(Debug)]
pub enum BuildSys {
    Pkgbuild,
    Cargo,
    Go,
    Cmake,
    Meson,
    Autoconf,
    Make,
    Unknown,
}

pub fn detect(dir: &Path) -> BuildSys {

    if dir.join("PKGBUILD").exists() {
        BuildSys::Pkgbuild
    } else if dir.join("meson.build").exists() {
        BuildSys::Meson
    } else if dir.join("CMakeLists.txt").exists() {
        BuildSys::Cmake
    } else if dir.join("Cargo.toml").exists() {
        BuildSys::Cargo
    } else if dir.join("go.mod").exists() {
        BuildSys::Go
    } else if dir.join("configure").exists() {
        BuildSys::Autoconf
    } else if dir.join("Makefile").exists() || dir.join("makefile").exists() {
        BuildSys::Make
    } else {
        BuildSys::Unknown
    }
}

pub fn build_hint(sys: &BuildSys) -> &'static str {
    match sys {
        BuildSys::Pkgbuild => "PKGBUILD found — build with makepkg -s",
        BuildSys::Cargo => "cargo build --release",
        BuildSys::Go => "go build ./...",
        BuildSys::Cmake => "cmake -B build -DCMAKE_BUILD_TYPE=Release && cmake --build build --parallel",
        BuildSys::Meson => "meson setup --prefix=/usr --buildtype=release build && ninja -C build",
        BuildSys::Autoconf => "./configure --prefix=/usr && make",
        BuildSys::Make => "make",
        BuildSys::Unknown => "no known build file — binary install fallback",
    }
}

pub fn guess_version(dir: &Path) -> String {
    if let Ok(txt) = std::fs::read_to_string(dir.join("Cargo.toml")) {
        for line in txt.lines() {
            let t = line.trim();
            if let Some(rest) = t.strip_prefix("version") {

                if let Some(q1) = rest.find('"') {
                    if let Some(q2) = rest[q1 + 1..].find('"') {
                        let v = &rest[q1 + 1..q1 + 1 + q2];
                        if !v.is_empty() && v.chars().next().map(|c| c.is_ascii_digit()).unwrap_or(false) {
                            return v.to_string();
                        }
                    }
                }
            }
        }
    }
    "0.1.0".to_string()
}

pub fn build_steps(sys: &BuildSys) -> (&'static str, &'static str, &'static str) {
    match sys {
        BuildSys::Cargo => (
            "cargo",
            "cargo build --release --locked",
            "find target/release -maxdepth 1 -type f -executable -exec install -Dm755 -t \"$pkgdir/usr/bin\" -- {} +",
        ),
        BuildSys::Go => (
            "go",
            "go build -o build/ ./...",
            "install -Dm755 build/* -t \"$pkgdir/usr/bin/\"",
        ),
        BuildSys::Cmake => (
            "cmake",
            "cmake -B build -DCMAKE_BUILD_TYPE=Release -DCMAKE_INSTALL_PREFIX=/usr && cmake --build build --parallel",
            "DESTDIR=\"$pkgdir\" cmake --install build",
        ),
        BuildSys::Meson => (
            "meson ninja",
            "rm -rf build && meson setup --prefix=/usr --buildtype=release build && ninja -C build",
            "DESTDIR=\"$pkgdir\" ninja -C build install",
        ),
        BuildSys::Autoconf => (
            "base-devel",
            "./configure --prefix=/usr && make",
            "make DESTDIR=\"$pkgdir\" install",
        ),
        BuildSys::Make => ("base-devel", "make", "make DESTDIR=\"$pkgdir\" PREFIX=/usr install"),
        BuildSys::Pkgbuild => ("base-devel", "# upstream PKGBUILD — nothing to synthesize", "# see upstream PKGBUILD"),
        BuildSys::Unknown => (
            "base-devel",
            "# unknown build system — inspect source",
            "install -Dm755 * -t \"$pkgdir/usr/bin/\"  # REVIEW",
        ),
    }
}

pub fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

pub fn synthesize_pkgbuild(name: &str, version: &str, url: &str, sys: &BuildSys) -> String {
    let (deps, build, install) = build_steps(sys);
    let base = shell_quote(url.trim_end_matches(".git").trim_end_matches('/'));
    let url = shell_quote(url);
    let name = shell_quote(name);
    let version = shell_quote(version);
    format!(r#"# Generated by xpm from-source
pkgname={name}-xpm
pkgver={version}
pkgrel=1
pkgdesc="xpm from-source build of $pkgname"
arch=('x86_64')
url={url}
license=('unknown')
depends=('glibc' 'gcc-libs')
makedepends=({deps})
options=('!lto')
source=("$pkgname::git+$url")
sha256sums=('SKIP')

prepare() {{
  cd "$pkgname"
  if [[ -f .gitmodules ]]; then
    git remote set-url origin {base}
    git submodule update --init --recursive
  fi
}}

build() {{
  cd "$pkgname"
  {build}
}}

package() {{
  cd "$pkgname"
  {install}
}}
"#)
}

pub fn fetch(spec: &Spec, root: &Path, depth: u32) -> Result<PathBuf> {
    use std::process::Command;
    let url = clone_url(spec)?;
    let dest = root.join(dirname(spec));
    anyhow::ensure!(dest.parent() == Some(root) && !dest.ends_with(".."), "invalid checkout name");
    let reference = git_ref(spec);
    if dest.exists() {
        let remote = Command::new("git").current_dir(&dest).args(["remote", "get-url", "origin"]).output()?;
        anyhow::ensure!(remote.status.success() && String::from_utf8_lossy(&remote.stdout).trim() == url,
            "checkout {} belongs to another origin", dest.display());
        let mut cmd = Command::new("git");
        cmd.current_dir(&dest).arg("fetch");
        if depth > 0 {
            cmd.args(["--depth", &depth.to_string()]);
        }
        let status = cmd.args(["origin", reference.as_deref().unwrap_or("HEAD")]).status()?;
        anyhow::ensure!(status.success(), "git fetch failed for {url}");
        let status = Command::new("git").current_dir(&dest).args(["checkout", "--detach", "FETCH_HEAD"]).status()?;
        anyhow::ensure!(status.success(), "git checkout failed");
    } else {
        let mut cmd = Command::new("git");
        cmd.arg("clone");
        if depth > 0 {
            cmd.args(["--depth", &depth.to_string()]);
        }
        if let Some(reference) = reference {
            cmd.args(["--branch", &reference]);
        }
        let status = cmd.arg("--").arg(url).arg(&dest).status().context("git clone")?;
        anyhow::ensure!(status.success(), "git clone failed");
    }
    Ok(dest)
}
