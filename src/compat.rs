//! Best-effort diagnostics for foreign packages. These checks never gate a build.
use crate::{convert::Package, ui};
use std::path::Path;
use std::process::Command;

// Compare numeric upstream releases only. Epochs and packaging revisions are distro-specific.
fn release(version: &str) -> Option<Vec<u64>> {
    let upstream = version.split_once(':').map_or(version, |(_, v)| v);
    let upstream = upstream.rsplit_once('-').map_or(upstream, |(v, _)| v);
    let mut parts: Vec<u64> = upstream
        .split('.')
        .map(str::parse)
        .collect::<Result<_, _>>()
        .ok()?;
    while parts.len() > 1 && parts.last() == Some(&0) {
        parts.pop();
    }
    Some(parts)
}

fn arch_version(name: &str) -> Option<(&'static str, String)> {
    for (source, args) in [
        ("installed on this machine", &["-Q", "--"][..]),
        (
            "in your Arch repositories",
            &["-Sddp", "--noconfirm", "--print-format", "%n %v", "--"][..],
        ),
    ] {
        let out = Command::new("pacman").args(args).arg(name).output().ok()?;
        if out.status.success() {
            let line = std::str::from_utf8(&out.stdout).ok()?.trim();
            if let Some((pkg, version)) = line.split_once(' ') {
                if pkg == name && !version.contains(char::is_whitespace) {
                    return Some((source, version.to_owned()));
                }
            }
        }
    }
    None
}

pub fn warn_older_package(pkg: &Package) {
    let Some(foreign) = release(&pkg.upstream_version) else {
        return;
    };
    let mut names = vec![pkg.name.as_str()];
    // Debian names some parallel releases after their upstream major, e.g. postgresql-15.
    if pkg.os == "debian" {
        if let Some((base, major)) = pkg.name.rsplit_once('-') {
            if !base.is_empty() && major.parse::<u64>().ok() == foreign.first().copied() {
                names.push(base);
            }
        }
    }
    for name in names {
        if let Some((source, version)) = arch_version(name) {
            if release(&version).is_some_and(|native| native > foreign) {
                ui::warn(&format!("{} {} is older than {name} {version} {source}. This build may need older system libraries.", pkg.name, pkg.upstream_version));
            }
            break;
        }
    }
}

pub fn newer_library(os: &str, dependency: &str, libdir: &Path) -> Option<String> {
    if dependency.contains('|') {
        return None;
    }
    let dep = dependency.split_whitespace().next()?;
    let soname = match os {
        "debian" => format!("libicuuc.so.{}", dep.strip_prefix("libicu")?),
        "fedora" => dep.split('(').next()?.to_owned(),
        "alpine" => dep.strip_prefix("so:")?.to_owned(),
        _ => return None,
    };
    if !crate::convert::valid_name(&soname) || libdir.join(&soname).is_file() {
        return None;
    }
    let (library, major) = soname.rsplit_once(".so.")?;
    let wanted: u64 = major.parse().ok()?;
    let target = libdir.join(format!("{library}.so")).canonicalize().ok()?;
    let filename = target.file_name()?.to_str()?;
    let installed = filename
        .strip_prefix(&format!("{library}.so."))?
        .split('.')
        .next()?
        .parse::<u64>()
        .ok()?;
    (installed > wanted).then(|| format!("{soname} is required, but this machine has {filename}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::symlink};

    #[test]
    fn compares_upstream_versions_without_distro_revisions() {
        assert!(release("15.20-0+deb12u1").unwrap() < release("18.7-1").unwrap());
        assert_eq!(release("2:10.0-3"), release("10.0.0-r1"));
        assert!(release("1.10").unwrap() > release("1.9").unwrap());
        assert_eq!(release("1.0rc2-1"), None);
    }

    #[test]
    fn warns_only_when_an_older_abi_is_missing() {
        let dir = tempfile::tempdir().unwrap();
        let lib = dir.path();
        fs::write(lib.join("libicuuc.so.78.3"), []).unwrap();
        symlink("libicuuc.so.78.3", lib.join("libicuuc.so")).unwrap();
        for (os, dep) in [
            ("debian", "libicu72 (>= 72.1~rc-1~)"),
            ("fedora", "libicuuc.so.72()(64bit)"),
            ("alpine", "so:libicuuc.so.72"),
        ] {
            let detail = newer_library(os, dep, lib).unwrap();
            assert!(detail.contains("libicuuc.so.72") && detail.contains("libicuuc.so.78.3"));
        }
        assert_eq!(newer_library("debian", "libicu79", lib), None);
        assert_eq!(newer_library("debian", "debconf", lib), None);
        assert_eq!(newer_library("debian", "libicu72 | other", lib), None);
        fs::write(lib.join("libicuuc.so.72"), []).unwrap();
        assert_eq!(newer_library("debian", "libicu72", lib), None);
    }
}
