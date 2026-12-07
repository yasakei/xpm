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
    let mut args = vec!["-U".to_owned()];
    if noconfirm { args.push("--noconfirm".into()); }
    args.push(file.display().to_string());
    pacman(&args, dry)
}

pub fn official_installed(name: &str) -> bool {
    Command::new("pacman").args(["-T", name]).stdout(Stdio::null()).stderr(Stdio::null()).status().map(|s| s.success()).unwrap_or(false)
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
