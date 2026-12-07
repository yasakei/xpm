use anyhow::{Context, Result};
use std::process::{Command, Stdio};

pub fn is_root() -> bool {
    libc_geteuid() == 0
}

fn libc_geteuid() -> u32 {
    unsafe extern "C" {
        fn geteuid() -> u32;
    }
    unsafe { geteuid() }
}

pub fn pacman(args: &[String], dry: bool) -> Result<()> {
    if dry {
        crate::ui::hint(&format!("dry-run: pacman {}", args.join(" ")));
        return Ok(());
    }

    let mutating = args.iter().any(|a| a == "-S" || a == "-U" || a == "-R" || a == "-Su" || a == "-Sy" || a == "-Syu");
    let st = if mutating && !is_root() {
        Command::new("sudo").arg("pacman").args(args).status().context("exec sudo pacman (is sudo installed?)")?
    } else {
        Command::new("pacman").args(args).status().context("exec pacman")?
    };
    if !st.success() {
        anyhow::bail!("pacman exited with {st}");
    }
    Ok(())
}

pub fn install_file(file: &std::path::Path, noconfirm: bool, dry: bool) -> Result<()> {
    install_files(&[file.to_owned()], noconfirm, dry)
}

pub fn install_files(files: &[std::path::PathBuf], noconfirm: bool, dry: bool) -> Result<()> {
    let mut args = vec!["-U".to_owned()];
    if noconfirm { args.push("--noconfirm".into()); }
    args.extend(files.iter().map(|file| file.display().to_string()));
    pacman(&args, dry)
}

pub fn dependency_available(name: &str) -> bool {
    if Command::new("pacman")
        .args(["-T", "--", name])
        .output()
        .is_ok_and(|out| out.status.success())
    {
        return true;
    }
    // A sync target can also be a group. Only accept a package name or a declared provide.
    let Ok(out) = Command::new("pacman")
        .args([
            "-Sddp",
            "--noconfirm",
            "--print-format",
            "%n %P",
            "--",
            name,
        ])
        .output()
    else {
        return false;
    };
    out.status.success()
        && String::from_utf8_lossy(&out.stdout)
            .split_whitespace()
            .any(|field| field.split('=').next() == Some(name))
}

// The sync database can advertise a SONAME before pacman -Fy has fetched file lists.
fn soname_provider(filename: &str) -> Option<String> {
    let (lib, major) = filename.rsplit_once(".so.")?;
    if major.is_empty() || !major.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let capability = format!("{lib}.so={major}-{}", usize::BITS);
    let query = Command::new("pacman")
        .args(["-Sddp", "--noconfirm", "--print-format", "%n %P", "--", &capability])
        .output().ok()?;
    if !query.status.success() {
        return None;
    }
    std::str::from_utf8(&query.stdout).ok()?.lines().find_map(|line| {
        let mut fields = line.split_whitespace();
        let name = fields.next()?;
        (crate::convert::valid_name(name) && fields.any(|p| p == capability)).then(|| name.to_owned())
    })
}

pub fn file_owner(path: &std::path::Path) -> Option<String> {
    let out = Command::new("pacman")
        .args(["-Qqo", "--"])
        .arg(path)
        .output()
        .ok()?;
    let installed = std::str::from_utf8(&out.stdout).ok()?.trim();
    if out.status.success() && crate::convert::valid_name(installed) {
        return Some(installed.to_owned());
    }
    let mut relative = path.strip_prefix("/").ok()?.to_owned();
    for (alias, directory) in [
        ("bin", "usr/bin"),
        ("sbin", "usr/bin"),
        ("usr/sbin", "usr/bin"),
        ("lib", "usr/lib"),
        ("lib64", "usr/lib"),
        ("usr/lib64", "usr/lib"),
    ] {
        if let Ok(rest) = relative.strip_prefix(alias) {
            relative = std::path::Path::new(directory).join(rest);
            break;
        }
    }
    if relative.parent() == Some(std::path::Path::new("usr/lib")) {
        if let Some(provider) = relative.file_name().and_then(|s| s.to_str()).and_then(soname_provider) {
            return Some(provider);
        }
    }
    let out = Command::new("pacman")
        .args(["-F", "--machinereadable", "--"])
        .arg(&relative)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let requested = relative.to_str()?;
    let mut owners = std::str::from_utf8(&out.stdout)
        .ok()?
        .lines()
        .filter_map(|line| {
            let (_, record) = line.split_once('\0')?;
            let (name, record) = record.split_once('\0')?;
            let (_, file) = record.split_once('\0')?;
            (file == requested && crate::convert::valid_name(name)).then_some(name)
        });
    let owner = owners.next()?;
    owners.all(|other| other == owner).then(|| owner.to_owned())
}

pub fn verify_installed(name: &str, version: &str) -> Result<()> {
    let query = Command::new("pacman")
        .args(["-Q", "--", name])
        .output()
        .context("query installed package with pacman")?;
    let expected = format!("{name} {version}");
    anyhow::ensure!(
        query.status.success() && std::str::from_utf8(&query.stdout)?.trim() == expected,
        "pacman did not install {expected}"
    );
    Ok(())
}

pub fn official_exists(name: &str) -> bool {

    Command::new("pacman").args(["-Si", name]).stdout(Stdio::null()).stderr(Stdio::null()).status().map(|s| s.success()).unwrap_or(false)
}

pub fn search(query: &str) -> Result<()> {
    let st = Command::new("pacman").args(["-Ss", query]).status()?;
    if !st.success() {
        anyhow::bail!("pacman -Ss failed");
    }
    Ok(())
}

pub fn rank_mirrors() -> Result<Vec<(String, u128)>> {
    let content = std::fs::read_to_string("/etc/pacman.d/mirrorlist").unwrap_or_default();
    let urls: Vec<String> = content
        .lines()
        .map(|l| l.trim())
        .filter(|l| l.starts_with("Server"))
        .filter_map(|l| l.split('=').nth(1).map(|s| s.trim().to_string()))
        .take(10)
        .collect();
    if urls.is_empty() {
        anyhow::bail!("no Server lines in /etc/pacman.d/mirrorlist");
    }
    let mut handles = vec![];
    for u in urls {
        handles.push(std::thread::spawn(move || {
            let t0 = std::time::Instant::now();

            let ms = ureq::get(&u.replace("$repo/os/$arch", "extra/os/x86_64/extra.db"))
                .timeout(std::time::Duration::from_secs(5))
                .call()
                .map(|_| t0.elapsed().as_millis())
                .unwrap_or(9999);
            (u, ms)
        }));
    }
    let mut out = vec![];
    for h in handles {
        out.push(h.join().unwrap());
    }
    out.sort_by_key(|(_, ms)| *ms);
    Ok(out)
}
