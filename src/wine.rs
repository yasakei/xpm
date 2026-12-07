use crate::{keep_cache, pacman_cmd, ui, with_cached_download, Cli};
use anyhow::{ensure, Context, Result};
use std::{fs, io, path::Path, process::Command};

pub fn install(input: &str, remote: bool, cli: &Cli) -> Result<()> {
    let filename = if remote {
        crate::source::asset_filename(input)
    } else {
        Path::new(input)
            .file_name()
            .context("missing installer name")?
            .to_string_lossy()
            .into_owned()
    };
    if cli.dry_run {
        let action = if remote { "download and run" } else { "run" };
        ui::hint(&format!("Would {action} {filename} with Wine"));
        return Ok(());
    }
    ensure!(
        !pacman_cmd::is_root(),
        "Run the Wine installer as your regular user"
    );
    if !remote {
        ensure!(
            Path::new(input).is_file(),
            "Windows installer file not found: {input}"
        );
    }
    if !ui::confirm(&format!("Run {filename} with Wine?"), cli.noconfirm) {
        ui::hint("Wine installer skipped");
        return Ok(());
    }
    let run = |file: &Path| {
        let path = file
            .canonicalize()
            .with_context(|| format!("open {}", file.display()))?;
        let dir = path.parent().context("missing installer directory")?;
        let launch = || Command::new("wine").arg(&path).current_dir(dir).status();
        let status = match launch() {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                ensure!(
                    ui::confirm("Install Wine with pacman?", cli.noconfirm),
                    "Wine is required. Install it with xpm -S wine"
                );
                let mut args = vec!["-S".to_owned(), "--needed".to_owned()];
                if cli.noconfirm {
                    args.push("--noconfirm".into());
                }
                args.push("wine".into());
                pacman_cmd::pacman(&args, false)?;
                launch().context("start wine after installing it")?
            }
            other => other.context("start wine")?,
        };
        ensure!(
            status.success(),
            "Wine installer {} exited with {status}",
            path.display()
        );
        ui::ok(&format!("Wine finished running {filename}"));
        Ok(())
    };
    if remote {
        with_cached_download(input, "wine", cli, |file| {
            run(file).with_context(|| format!("installer kept at {}", file.display()))?;
            if !keep_cache(cli) {
                fs::remove_file(file)?;
            }
            Ok(())
        })
    } else {
        run(Path::new(input))
    }
}
