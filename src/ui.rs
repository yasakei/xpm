use anyhow::{Context, Result};
use colored::Colorize;
use std::time::Instant;

fn mp() -> &'static indicatif::MultiProgress {
    static MP: std::sync::OnceLock<indicatif::MultiProgress> = std::sync::OnceLock::new();
    MP.get_or_init(indicatif::MultiProgress::new)
}

pub fn badge(origin: &str) -> String {
    let label = match origin {
        "repo" => "arch",
        "deb->arch" | "debian->arch" => "deb",
        "rpm->arch" | "fedora->arch" => "rpm",
        "alpine->arch" => "apk",
        _ => origin,
    };
    label.cyan().to_string()
}

pub fn ok(msg: &str) {
    println!("{}  {msg}", "  done".green().bold());
}

pub fn info(msg: &str) {
    println!("{}  {msg}", "   xpm".cyan().bold());
}

pub fn warn(msg: &str) {
    eprintln!("{}  {msg}", "  warn".yellow().bold());
}

pub fn err_msg(msg: &str) {
    eprintln!("{}  {msg}", " error".red().bold());
}

pub fn hint(msg: &str) {
    println!("        {}", msg.dimmed());
}

pub fn spin<T>(msg: &str, f: impl FnOnce() -> T) -> (T, u128) {
    let pb = mp().add(indicatif::ProgressBar::new_spinner());
    pb.set_style(
        indicatif::ProgressStyle::with_template("    {spinner}   {msg}")
            .unwrap()
            .tick_strings(&["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"]),
    );
    pb.set_message(msg.to_string());
    pb.enable_steady_tick(std::time::Duration::from_millis(60));
    let t0 = Instant::now();
    let v = f();
    let ms = t0.elapsed().as_millis();
    pb.finish_and_clear();
    (v, ms)
}

pub fn fetch_url(url: &str, dest: &std::path::Path, label: &str) -> Result<u64> {
    let resp = ureq::get(url)
        .set("User-Agent", concat!("xpm/", env!("CARGO_PKG_VERSION")))
        .call()
        .map_err(|e| anyhow::anyhow!("download failed: {e}"))?;
    let total: Option<u64> = resp.header("Content-Length").and_then(|v| v.parse().ok());
    let name = if label.is_empty() {
        dest.file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| url.to_string())
    } else {
        label.to_string()
    };
    let pb = mp().add(indicatif::ProgressBar::new(total.unwrap_or(0)));
    if total.is_some() {
        pb.set_style(
            indicatif::ProgressStyle::with_template(
                "        {msg}  [{bar:16}] {percent:>3}%  {bytes}/{total_bytes}",
            )
            .unwrap()
            .progress_chars("=> "),
        );
    } else {
        pb.set_style(
            indicatif::ProgressStyle::with_template(
                "        {spinner} {msg}  {bytes}  {bytes_per_sec}",
            )
            .unwrap()
            .tick_strings(&["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"]),
        );
    }
    pb.set_message(name);
    pb.enable_steady_tick(std::time::Duration::from_millis(100));
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent).context("create download dir")?;
    }
    let mut out = std::fs::File::create(dest).context("create download file")?;
    let mut reader = pb.wrap_read(resp.into_reader());
    let n = std::io::copy(&mut reader, &mut out).context("stream download")?;
    pb.finish_and_clear();
    if let Some(expected) = total {
        anyhow::ensure!(
            n == expected,
            "incomplete download: received {n} of {expected} bytes"
        );
    }
    Ok(n)
}

pub fn confirm(prompt: &str, noconfirm: bool) -> bool {
    if noconfirm {
        return true;
    }
    use std::io::{IsTerminal, Write};
    if !std::io::stdin().is_terminal() {
        return false;
    }
    eprint!(
        "{}  {} {} ",
        "     ?".cyan().bold(),
        prompt,
        "[Y/n]".dimmed()
    );
    let _ = std::io::stderr().flush();
    let mut answer = String::new();
    match std::io::stdin().read_line(&mut answer) {
        Ok(0) | Err(_) => false,
        Ok(_) => matches!(
            answer.trim().to_ascii_lowercase().as_str(),
            "" | "y" | "yes"
        ),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum ColorWhen {
    Auto,
    Always,
    Never,
}

pub fn init_colors(when: ColorWhen) {
    match when {
        ColorWhen::Always => colored::control::set_override(true),
        ColorWhen::Never => colored::control::set_override(false),
        ColorWhen::Auto => {}
    }
}

pub fn kb(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes}B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1}KiB", bytes as f64 / 1024.0)
    } else {
        format!("{:.1}MiB", bytes as f64 / 1024.0 / 1024.0)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn wrap_read_counts_downloaded_bytes() {
        let data = vec![7u8; 1024 * 100];
        let pb = indicatif::ProgressBar::hidden();
        pb.set_length(data.len() as u64);
        let mut reader = pb.wrap_read(&data[..]);
        let mut out = Vec::new();
        let n = std::io::copy(&mut reader, &mut out).unwrap();
        assert_eq!(n, data.len() as u64);
        assert_eq!(out.len(), data.len());
        assert_eq!(pb.position(), data.len() as u64);
    }
}
