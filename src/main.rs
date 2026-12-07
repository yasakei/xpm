mod aur;
mod compat;
mod convert;
mod debian_env;
mod modules;
mod pacman_cmd;
mod registry;
mod release;
mod source;
mod spec;
mod ui;
mod wine;

use anyhow::{Context, Result};
use clap::{Args, CommandFactory, Parser, Subcommand};
use registry::{record_manifest, ManifestEntry, Registry};
use spec::Spec;
use std::path::PathBuf;

#[derive(Parser)]
#[command(name = "xpm", version, about = "Install and build packages on Arch Linux")]
struct Cli {

    /// Install package names, URLs, or local files
    #[arg(short = 'S', num_args = 0.., value_name = "SPEC")]
    install: Vec<String>,

    /// Search for packages
    #[arg(short = 's', num_args = 0.., value_name = "QUERY")]
    search: Vec<String>,

    /// Show package information
    #[arg(short = 'i', num_args = 0.., value_name = "SPEC", add = clap_complete::engine::ArgValueCandidates::new(installed_pkg_candidates))]
    info: Vec<String>,

    /// Remove installed packages
    #[arg(short = 'R', num_args = 0.., value_name = "PKG", add = clap_complete::engine::ArgValueCandidates::new(installed_pkg_candidates))]
    remove: Vec<String>,

    /// Refresh pacman databases
    #[arg(short = 'y', long = "refresh", action = clap::ArgAction::SetTrue)]
    refresh: bool,
    /// Upgrade installed Arch packages
    #[arg(short = 'u', long = "sysupgrade", action = clap::ArgAction::SetTrue)]
    sysupgrade: bool,

    #[command(subcommand)]
    cmd: Option<Cmd>,

    /// Accept installation and build prompts
    #[arg(long, global = true)]
    noconfirm: bool,

    /// Show the planned operation
    #[arg(long, global = true)]
    dry_run: bool,

    /// Git clone depth (0 for full history)
    #[arg(long, global = true, default_value_t = 1)]
    depth: u32,

    /// Choose when to color terminal output
    #[arg(long, global = true, default_value = "auto")]
    color: ui::ColorWhen,

    /// Resolve install targets from the AUR
    #[arg(long)] aur: bool,
    /// Resolve a Debian or Ubuntu registry entry
    #[arg(long)] debian: Option<Option<String>>,
    /// Resolve a Fedora registry entry
    #[arg(long)] fedora: Option<Option<String>>,
    /// Build from a repository or release
    #[arg(long, value_name = "SPEC")] source: Option<String>,
    /// Select a foreign distribution release
    #[arg(long)] release: Option<String>,
    /// Show chroot build guidance
    #[arg(long)] chroot: bool,
    /// Show foreign dependency mappings and payload paths
    #[arg(long, global = true)] review_scripts: bool,

    /// Use private compatibility libraries for unresolved foreign dependencies
    #[arg(long, visible_alias = "with-module", global = true)] with_modules: bool,

    /// Install or remove packages in a shared Debian environment (release codename)
    #[arg(long, value_name = "SUITE", conflicts_with_all = ["review_scripts", "aur", "fedora", "debian", "source", "refresh", "sysupgrade", "search", "info"])]
    debian_env: Option<String>,

    /// Supply a dependency DEB (private library natively, any APT dependency with --debian-env)
    #[arg(long, global = true, value_name = "FILE")] module_deb: Vec<PathBuf>,

    /// Remove dependencies no longer required
    #[arg(long)] recursive: bool,

    /// Remove configuration files without saving backups
    #[arg(long)] nosave: bool,

    /// Also remove packages that depend on the target
    #[arg(long)] cascade: bool,

    /// Remove a target only if nothing requires it
    #[arg(long)] unneeded: bool,

    /// Keep downloaded sources and build directories
    #[arg(long, global = true)]
    keep: bool,

    /// Refresh cached downloads and rebuild
    #[arg(short = 'f', long, global = true)]
    force: bool,
}

#[derive(Subcommand)]
enum Cmd {

    /// Fetch a repository or release and prepare an Arch build
    FromSource(FromSrc),

    /// Convert a Debian, RPM, or Alpine package for pacman
    Xconvert(Xconv),

    /// List packages recorded by xpm
    Xlist(Xlist),

    /// Clear the xpm cache
    Clean(Clean),

    /// Run commands and manage shared Debian environments
    Env { #[command(subcommand)] action: debian_env::Action },

    /// Measure package resolution time
    Bench(Bench),

    /// Measure mirror latency
    Mirrors,

    /// Generate shell completions
    Completions(CompletionsArgs),
}

#[derive(Args)]
struct FromSrc {
    url: String,
    #[arg(long)] chroot: bool,
    #[arg(long)] reproducible: bool,
    #[arg(long)] dry_run: bool,
    #[arg(long)] build: bool,
}
#[derive(Args)]
struct Xconv {
    file: PathBuf,
    #[arg(short, long)] out: Option<PathBuf>,
}
#[derive(Args)]
struct Xlist {
    #[arg(long)] foreign: bool,
}
#[derive(Args)]
struct Clean {
    #[arg(long)] cache: bool,
}
#[derive(Args)]
struct Bench {
    pkg: Option<String>,
}
#[derive(Args)]
struct CompletionsArgs {
    #[arg(value_enum)]
    shell: clap_complete::aot::Shell,
}

fn installed_pkg_candidates() -> Vec<clap_complete::engine::CompletionCandidate> {
    let out = std::process::Command::new("pacman").args(["-Qq"]).output();
    match out {
        Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout)
            .lines()
            .map(|l| l.trim().to_string())
            .filter(|s| !s.is_empty())
            .map(clap_complete::engine::CompletionCandidate::new)
            .collect(),
        _ => vec![],
    }
}

fn pkg_rank(p: &PathBuf) -> u128 {
    std::fs::metadata(p)
        .and_then(|m| m.modified())
        .map(|t| t.elapsed().map(|e| u128::MAX - e.as_millis()).unwrap_or(0))
        .unwrap_or(0)
}

fn pick_pkg(built: &[PathBuf]) -> &PathBuf {
    fn is_debug(p: &PathBuf) -> bool {
        p.file_name().map(|s| s.to_string_lossy().contains("-debug-")).unwrap_or(false)
    }
    built.iter().filter(|p| !is_debug(p)).max_by_key(|p| pkg_rank(p)).or_else(|| built.iter().max_by_key(|p| pkg_rank(p))).unwrap()
}

fn cache_dir() -> PathBuf {
    let h = std::env::var("HOME").unwrap_or_else(|_| "/tmp".into());
    PathBuf::from(h).join(".cache/xpm")
}

fn config_keep_cache() -> bool {
    let mut paths = vec![];
    if let Ok(h) = std::env::var("HOME") {
        paths.push(PathBuf::from(h).join(".config/xpm/config.toml"));
    }
    paths.push(PathBuf::from("/etc/xpm.toml"));
    paths.push(PathBuf::from("/etc/xpm/config.toml"));
    for p in paths {
        if let Ok(s) = std::fs::read_to_string(&p) {
            if let Ok(v) = toml::from_str::<toml::Value>(&s) {
                if v.get("keep_cache").and_then(|x| x.as_bool()) == Some(true) {
                    return true;
                }
                if v.get("cache").and_then(|c| c.get("keep")).and_then(|x| x.as_bool()) == Some(true) {
                    return true;
                }

                if v.get("build").and_then(|c| c.get("keep")).and_then(|x| x.as_bool()) == Some(true) {
                    return true;
                }
            }
        }
    }
    false
}

fn keep_cache(cli: &Cli) -> bool {
    if cli.keep {
        return true;
    }
    if std::env::var("XPM_KEEP_CACHE").map(|v| v == "1" || v.to_lowercase() == "true").unwrap_or(false) {
        return true;
    }
    config_keep_cache()
}

fn maybe_clean(path: &std::path::Path, cli: &Cli, label: &str) {
    if keep_cache(cli) {
        ui::hint(&format!("keep cache: {label} kept at {}", path.display()));
        return;
    }
    match std::fs::remove_dir_all(path) {
        Ok(_) => ui::ok(&format!("cache auto-cleaned ({label})")),
        Err(e) => ui::hint(&format!("cache clean skipped ({label}): {e}")),
    }
}

fn git_head(dir: &std::path::Path) -> Option<String> {
    std::process::Command::new("git").args(["-C"]).arg(dir).args(["rev-parse", "HEAD"]).output().ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
}

fn built_rev(build_dir: &std::path::Path, pkgdir_name: &str) -> Option<String> {
    if let Ok(s) = std::fs::read_to_string(build_dir.join(".xpm-built-rev")) {
        let s = s.trim().to_string();
        if !s.is_empty() {
            return Some(s);
        }
    }
    git_head(&build_dir.join("src").join(pkgdir_name))
}

fn reuse_cached_build(dest: &std::path::Path, build_dir: &std::path::Path, pkgdir_name: &str, pb: &str) -> Option<PathBuf> {

    fn strip_pkgver(pb: &str) -> String {
        pb.lines().filter(|l| !l.starts_with("pkgver=")).collect::<Vec<_>>().join("\n")
    }
    let existing = std::fs::read_to_string(build_dir.join("PKGBUILD")).ok()?;
    if strip_pkgver(&existing) != strip_pkgver(pb) {
        return None;
    }
    let now = git_head(dest)?;
    if built_rev(build_dir, pkgdir_name).as_deref() != Some(now.as_str()) {
        return None;
    }
    let pkgs: Vec<PathBuf> = std::fs::read_dir(build_dir).ok()?
        .filter_map(|e| e.ok().map(|x| x.path()))
        .filter(|p| p.extension().map(|x| x == "zst").unwrap_or(false))
        .collect();
    if pkgs.is_empty() {
        return None;
    }
    Some(pick_pkg(&pkgs).clone())
}

fn preprocess_argv() -> Vec<String> {

    fn expand_r_cluster(a: &str) -> Option<Vec<String>> {
        let rest = a.strip_prefix("-R")?;
        if rest.is_empty() || !rest.chars().all(|c| "nsuc".contains(c)) {
            return None;
        }

        let mut out = vec![];
        for c in rest.chars() {
            out.push(match c {
                's' => "--recursive".to_string(),
                'n' => "--nosave".to_string(),
                'c' => "--cascade".to_string(),
                'u' => "--unneeded".to_string(),
                _ => unreachable!(),
            });
        }
        out.push("-R".to_string());
        Some(out)
    }
    let mut out = vec![std::env::args().next().unwrap_or("xpm".into())];
    let mut args = std::env::args().skip(1).peekable();
    while let Some(a) = args.next() {
        if a == "--" || a == "env" && args.peek().is_some_and(|s| s == "run") {
            out.push(a);
            out.extend(args);
            break;
        }
        if let Some(expanded) = expand_r_cluster(&a) {
            out.extend(expanded);
            continue;
        }
        match a.as_str() {
            "-Ss" => out.push("-s".into()),
            "-Si" => out.push("-i".into()),
            "-Syu" | "-Sy u" => {
                out.push("-y".into());
                out.push("-u".into());
            }
            "-Sy" => out.push("-y".into()),
            "-Su" => out.push("-u".into()),
            _ => out.push(a),
        }
    }
    out
}

fn main() -> std::process::ExitCode {
    match run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(err) => {
            ui::err_msg(&format!("{err:#}"));
            std::process::ExitCode::FAILURE
        }
    }
}

fn run() -> Result<()> {

    clap_complete::env::CompleteEnv::with_factory(Cli::command).complete();
    let cli = Cli::parse_from(preprocess_argv());
    ui::init_colors(cli.color);
    if let Some(suite) = &cli.debian_env {
        anyhow::ensure!(cli.cmd.is_none() && (cli.install.is_empty() != cli.remove.is_empty()),
            "use --debian-env SUITE with either -S or -R");
        if !cli.remove.is_empty() {
            return debian_env::remove(suite, &cli);
        }
        return debian_env::install_targets(suite, &cli);
    }
    let reg = Registry::load()?;

    if cli.refresh || cli.sysupgrade {
        if cli.refresh && cli.sysupgrade {
            return pacman_cmd::pacman(&["-Syu".to_string()], cli.dry_run);
        } else if cli.refresh {
            return pacman_cmd::pacman(&["-Sy".to_string()], cli.dry_run);
        } else {
            return pacman_cmd::pacman(&["-Su".to_string()], cli.dry_run);
        }
    }
    if !cli.search.is_empty() {
        return do_search(&cli.search.join(" "), &reg);
    }
    if !cli.info.is_empty() {
        for spec in &cli.info {
            do_info(spec, &reg)?;
        }
        return Ok(());
    }
    if !cli.remove.is_empty() {

        let mut args = vec!["-R".to_string()];
        if cli.noconfirm {
            args.push("--noconfirm".into());
        }
        for (flag, on) in [("--recursive", cli.recursive), ("--nosave", cli.nosave), ("--cascade", cli.cascade), ("--unneeded", cli.unneeded)] {
            if on {
                args.push(flag.into());
            }
        }
        let mut targets = Vec::new();
        for r in &cli.remove {
            let bare = match spec::parse(r) {
                Ok(Spec::Official { name, .. }) | Ok(Spec::Aur { name, .. }) => name,
                Ok(Spec::Debian { name, .. }) | Ok(Spec::Fedora { name, .. }) => format!("xpm-foreign-{name}"),
                Ok(Spec::Url { url, .. }) if release::is_release(&url) => format!("{}-xpm", release::package_name(&url)?),
                Ok(s @ (Spec::Github { .. } | Spec::Bitbucket { .. } | Spec::Codeberg { .. } | Spec::Sourcehut { .. } | Spec::Gitlab { .. } | Spec::Url { .. })) => {
                    format!("{}-xpm", source::dirname(&s))
                }
                Ok(Spec::LocalFile { path }) => anyhow::bail!("can't remove a file path `{path}` — pass the installed package name"),
                Ok(Spec::Wine { .. }) => anyhow::bail!("Use `wine uninstaller` in the same WINEPREFIX to remove a Windows application"),
                Err(_) => r.clone(),
            };
            if bare != *r {
                ui::hint(&format!("`{r}` -> removing `{bare}`"));
            }
            targets.push(bare);
        }
        let expanded = cli.cascade || cli.recursive;
        let planned = if expanded { modules::removal_plan(&args, &targets) } else { targets.clone() };
        let unused_modules = modules::removable(&planned);
        args.extend(targets);
        if expanded && !cli.dry_run {
            pacman_cmd::pacman(&args, false)?;
            return modules::prune(&unused_modules);
        }
        args.extend(unused_modules);
        return pacman_cmd::pacman(&args, cli.dry_run);
    }
    if !cli.install.is_empty() || cli.aur || cli.debian.is_some() || cli.fedora.is_some() || cli.source.is_some() {

        let mut specs = cli.install.clone();

        if specs.is_empty() {
            if let Some(Some(v)) = cli.debian.clone() {
                specs.push(v);
            } else if let Some(Some(v)) = cli.fedora.clone() {
                specs.push(v);
            }
        }
        if cli.aur {
            specs = specs.into_iter().map(|s| format!("aur:{s}")).collect();
        } else if cli.debian.is_some() {
            let rel = cli.release.clone().unwrap_or_else(|| reg.debian_default.clone());
            specs = specs.into_iter().map(|s| format!("deb:{rel}/{s}")).collect();
        } else if cli.fedora.is_some() {
            let rel = cli.release.clone().unwrap_or_else(|| reg.fedora_default.clone());
            specs = specs.into_iter().map(|s| format!("fedora:{rel}/{s}")).collect();
        } else if let Some(src) = &cli.source {
            specs = vec![src.clone()];
        }
        if specs.is_empty() {
            anyhow::bail!("no packages specified (try `xpm -S <spec>` or `xpm --help`)");
        }
        return do_install(&specs, &reg, &cli);
    }
    match &cli.cmd {
        Some(Cmd::Env { action }) => debian_env::manage(action, cli.dry_run),
        Some(Cmd::FromSource(a)) => from_source(&a.url, a.chroot || cli.chroot, a.reproducible, cli.dry_run || a.dry_run, a.build, &cli, &reg),
        Some(Cmd::Xconvert(a)) => xconvert(&a.file, a.out.as_deref(), &a.file.to_string_lossy(), None, &reg, &cli),
        Some(Cmd::Xlist(a)) => xlist(a.foreign),
        Some(Cmd::Clean(_)) => {
            let d = cache_dir();
            ui::info(&format!("clean {}", d.display()));
            if !cli.dry_run {
                let _ = std::fs::remove_dir_all(&d);
                ui::ok("cache cleared");
            } else {
                ui::hint("dry-run: nothing deleted");
            }
            Ok(())
        }
        Some(Cmd::Bench(a)) => bench(a.pkg.as_deref().unwrap_or("curl")),
        Some(Cmd::Completions(a)) => {
            let mut cmd = Cli::command();
            clap_complete::aot::generate(a.shell, &mut cmd, "xpm", &mut std::io::stdout());
            Ok(())
        }
        Some(Cmd::Mirrors) => {
            use colored::Colorize;
            let (mirrors, ms) = ui::spin("ranking mirrors…", pacman_cmd::rank_mirrors);
            let mirrors = mirrors?;
            for (u, ms) in mirrors {
                let lat = if ms < 300 {
                    format!("{ms:>5}ms").green().bold().to_string()
                } else if ms < 1500 {
                    format!("{ms:>5}ms").yellow().to_string()
                } else {
                    format!("{ms:>5}ms").red().to_string()
                };
                println!("{lat}  {u}");
            }
            ui::hint(&format!("ranked in {ms}ms"));
            Ok(())
        }
        None => {
            ui::info("Run `xpm -S <package, file, or URL>` to install. Use `xpm --help` for all commands.");
            Ok(())
        }
    }
}

fn do_search(q: &str, reg: &Registry) -> Result<()> {
    use colored::Colorize;

    if let Some(rest) = q.strip_prefix("aur:").or_else(|| q.strip_prefix('%')) {
        ui::info(&format!("{} search: {rest}", ui::badge("aur")));
        let (res, ms) = ui::spin("querying AUR…", || aur::search(rest));
        let res = res?;
        ui::ok(&format!("{} results in {ms}ms", res.len().min(20)));
        for p in res.iter().take(20) {
            println!("{}/{} {} {} votes={}", "aur".yellow().bold(), p.name.cyan(), p.version.green(), ui::badge("aur"), p.votes.unwrap_or(0));
            if let Some(d) = &p.description {
                println!("    {}", d.dimmed());
            }
        }
        return Ok(());
    }
    if q.starts_with("deb:") || q.starts_with('$') {
        let name = q.trim_start_matches("deb:").trim_start_matches('$');
        ui::info(&format!("{} registry search: {name}", ui::badge("deb->arch")));
        for e in reg.search_foreign(name) {
            println!("deb/{}/{} {} {}", e.release.dimmed(), e.name.cyan(), e.version.green(), ui::badge("deb->arch"));
        }
        return Ok(());
    }
    if q.starts_with("fedora:") || q.starts_with('#') {
        let name = q.trim_start_matches("fedora:").trim_start_matches('#');
        ui::info(&format!("{} registry search: {name}", ui::badge("rpm->arch")));
        for e in reg.search_foreign(name) {
            println!("fedora/{}/{} {} {}", e.release.dimmed(), e.name.cyan(), e.version.green(), ui::badge("rpm->arch"));
        }
        return Ok(());
    }
    ui::info(&format!("{} official search: {q}", ui::badge("repo")));
    pacman_cmd::search(q)?;

    let f = reg.search_foreign(q);
    if !f.is_empty() {
        println!("-- {} --", "foreign equivalents".bold());
        for e in f {
            println!("{}:{}/{} {} [{}->arch]", e.os, e.release.dimmed(), e.name.cyan(), e.version.green(), e.os);
        }
    }
    match aur::search(q) {
        Ok(r) if !r.is_empty() => {
            use colored::Colorize;
            println!("-- {} --", "aur (top 5)".bold());
            for p in r.iter().take(5) {
                println!("{}/{} {} {}", "aur".yellow().bold(), p.name.cyan(), p.version.green(), ui::badge("aur"));
            }
        }
        _ => {}
    }
    Ok(())
}

fn do_info(raw: &str, reg: &Registry) -> Result<()> {
    use colored::Colorize;
    let s = spec::parse(raw)?;
    println!("[{}] {}", ui::badge(s.origin()), s.short_name().bold());
    match s {
        Spec::Wine { .. } => {
            ui::info("Windows executable · runs with Wine in your current WINEPREFIX");
            Ok(())
        }
        Spec::Official { name, .. } => pacman_cmd::pacman(&["-Si".to_string(), name], false),
        Spec::Aur { name, .. } => {
            let (res, ms) = ui::spin("querying AUR…", || aur::info(&[name.clone()]));
            for p in res? {
                println!("{} {}", "Name:".bold(), p.name.cyan());
                println!("{} {}", "Version:".bold(), p.version.green());
                println!("{} {}  popularity {:.2}", "Votes:".bold(), p.votes.unwrap_or(0), p.popularity.unwrap_or(0.0));
                println!("{} {:?}", "Deps:".bold(), p.depends);
                println!("{} {:?}", "MakeDeps:".bold(), p.makedepends);
                println!("{} {:?}", "URL:".bold(), p.url);
                if let Some(d) = &p.description {
                    println!("{} {}", "Desc:".bold(), d.dimmed());
                }
                ui::hint(&format!("fetched in {ms}ms — install with `xpm -S aur:{}`", p.name));
            }
            Ok(())
        }
        Spec::Debian { release, name, .. } => {
            let os = "debian";
            match reg.lookup_foreign(os, release.as_deref(), &name) {
                Some(e) => {
                    println!("{} {}/{} {}", os.dimmed(), e.release.dimmed(), e.name.cyan(), e.version.green());
                    println!("{} {}", "pool:".bold(), e.pool.dimmed());
                    println!("{} {:?}", "depends:".bold(), e.depends);
                    show_mapped(reg, os, &e.depends);
                    Ok(())
                }
                None => anyhow::bail!("no registry entry for deb:{name} (try --refresh upstream or xconvert a local .deb)"),
            }
        }
        Spec::Fedora { release, name, .. } => {
            let os = "fedora";
            match reg.lookup_foreign(os, release.as_deref(), &name) {
                Some(e) => {
                    println!("{} {}/{} {}", os.dimmed(), e.release.dimmed(), e.name.cyan(), e.version.green());
                    println!("{} {}", "pool:".bold(), e.pool.dimmed());
                    println!("{} {:?}", "depends:".bold(), e.depends);
                    show_mapped(reg, os, &e.depends);
                    Ok(())
                }
                None => anyhow::bail!("no registry entry for fedora:{name}"),
            }
        }
        Spec::Url { url: ref path, .. } | Spec::LocalFile { ref path } if release::is_release(path) => {
            println!("package: {}-xpm\nbuild: makepkg", release::package_name(path)?);
            Ok(())
        }
        Spec::LocalFile { path } if convert::kind_of(std::path::Path::new(&path)) != "unknown" => {
            let package = convert::Package::read(std::path::Path::new(&path)).with_context(|| format!("inspect {path}"))?;
            ui::info(&format!("{} {}  [{} · {}]", package.name, package.upstream_version, package.os, package.arch));
            show_mapped(reg, package.os, &package.deps);
            Ok(())
        }
        other => {

            if raw.contains('/') && !raw.contains(':') && !raw.starts_with('@') && !raw.starts_with("http") && !raw.starts_with("git@") && !raw.starts_with("ssh://") {
                ui::hint(&format!("`{raw}` assumed as github (`gh:{raw}`) — use the `gh:` prefix to be explicit."));
            }
            println!("source: {}\nclone: {}\nbuild: detected on fetch — run `xpm from-source {}` (or `xpm -S {} --dry-run` for plan only)", other.display_name(), source::clone_url(&other)?, raw, raw);
            Ok(())
        }
    }
}

fn show_mapped(reg: &Registry, os: &str, deps: &[String]) {
    use colored::Colorize;
    println!("-- {} (dep-map v{}, index v{}) --", "dep map".bold(), reg.dep_map_version, reg.index_version);
    for (f, a, known) in reg.translate_all(os, deps) {
        let tag = if known { "known".green().to_string() } else { "needs mapping".yellow().to_string() };
        println!("  {} -> {} [{tag}]", f.dimmed(), a.cyan());
    }
}

fn do_install(raws: &[String], reg: &Registry, cli: &Cli) -> Result<()> {
    let specs = raws
        .iter()
        .map(|raw| Ok((raw, spec::parse(raw)?)))
        .collect::<Result<Vec<_>>>()?;
    if specs.len() > 1 {
        ui::info(&format!("Processing {} packages", specs.len()));
    }
    let mut failures = Vec::new();
    for (raw, spec) in specs {
        if let Err(err) = install_one(raw, &spec, reg, cli) {
            if raws.len() == 1 {
                return Err(err);
            }
            ui::err_msg(&format!("{raw}: {err:#}"));
            failures.push(raw.as_str());
        }
    }
    if !failures.is_empty() {
        anyhow::bail!(
            "{} of {} packages failed ({})",
            failures.len(),
            raws.len(),
            failures.join(", ")
        );
    }
    Ok(())
}

fn install_one(raw: &str, s: &Spec, reg: &Registry, cli: &Cli) -> Result<()> {
    match s {
        Spec::Wine { installer, remote } => wine::install(installer, *remote, cli),
        Spec::Official { name, version } => {
            let mut args = vec!["-S".to_string()];
            if cli.noconfirm {
                args.push("--noconfirm".into());
            }
            args.push(if let Some(v) = version { format!("{name}={v}") } else { name.clone() });

            if raw.contains('/') {
                ui::hint(&format!("`{raw}` looked like a repo — did you mean `gh:{raw}`? installing as official name instead."));
            }
            pacman_cmd::pacman(&args, cli.dry_run)
        }
        Spec::Aur { name, .. } => install_aur(name, cli),
        Spec::Debian { release, name, version } => install_foreign(reg, "debian", release.clone(), name.clone(), version.clone(), cli),
        Spec::Fedora { release, name, version } => install_foreign(reg, "fedora", release.clone(), name.clone(), version.clone(), cli),
        Spec::LocalFile { path } if release::is_release(path) => {
            from_source(path, cli.chroot, false, cli.dry_run, true, cli, reg)
        }
        Spec::LocalFile { path } if source::url_kind(path) == source::UrlKind::ArchPkg => {
            pacman_cmd::install_file(std::path::Path::new(path), cli.noconfirm, cli.dry_run)
        }
        Spec::LocalFile { path } => xconvert(std::path::Path::new(path), None, raw, None, reg, cli),
        Spec::Github { .. } | Spec::Bitbucket { .. } | Spec::Gitlab { .. } | Spec::Codeberg { .. } | Spec::Sourcehut { .. } | Spec::Url { .. } => {
            if raw.contains('/') && !raw.contains(':') && !raw.starts_with('@') && !raw.starts_with("http") && !raw.starts_with("git@") && !raw.starts_with("ssh://") {
                ui::hint(&format!("`{raw}` assumed as github (`gh:{raw}`) — use the `gh:` prefix to be explicit."));
            }
            from_source(raw, cli.chroot, false, cli.dry_run, !cli.dry_run, cli, reg)
        }
    }
}

fn install_aur(name: &str, cli: &Cli) -> Result<()> {
    use colored::Colorize;
    ui::info(&format!("{} info {name}", ui::badge("aur")));
    let (res, ms) = ui::spin("querying AUR…", || aur::info(&[name.to_string()]));
    let pkgs = res?;
    let p = pkgs.into_iter().next().with_context(|| format!("AUR package `{name}` not found"))?;
    println!(
        "{} {} {} votes={} popularity={:.2}",
        ui::badge("aur"),
        p.name.cyan().bold(),
        p.version.green(),
        p.votes.unwrap_or(0),
        p.popularity.unwrap_or(0.0)
    );
    let dir = cache_dir().join("aur");
    std::fs::create_dir_all(&dir)?;
    let (dest, clone_ms) = ui::spin(&format!("cloning {name}…"), || aur::ensure_clone(name, &dir, cli.depth));
    let dest = dest?;
    ui::ok(&format!("cloned {} in {clone_ms}ms (RPC {ms}ms)", dest.display()));

    let srcinfo = std::fs::read_to_string(dest.join(".SRCINFO")).unwrap_or_default();
    let (base, ver, deps, mkdeps) = aur::parse_srcinfo(&srcinfo);
    println!("{} pkgbase={} pkgver={}", "→".cyan().bold(), base.cyan(), ver.green());
    if !deps.is_empty() {
        println!("  {} {:?}", "depends:".bold(), deps);
    }
    if !mkdeps.is_empty() {
        println!("  {} {:?}", "makedepends:".bold(), mkdeps);
    }
    ui::hint(&format!("review: less {}/PKGBUILD", dest.display()));
    if pacman_cmd::is_root() {
        ui::warn("running as root: makepkg refuses root — stopping after clone+review (by design). Re-run as a user to build.");
        record_manifest(ManifestEntry {
            spec: format!("aur:{name}"),
            origin: "aur".into(),
            version: p.version,
            arch_pkg: format!("{name} (cloned, unbuilt — root guard)"),
            url: aur::clone_url(name),
        })?;
        return Ok(());
    }
    if cli.dry_run {
        ui::hint("dry-run: not building");
        return Ok(());
    }
    if !ui::confirm(&format!("build {name} with makepkg -s?"), cli.noconfirm) {
        ui::hint(&format!("skipped build. Manual: cd {} && makepkg -s", dest.display()));
        return Ok(());
    }
    ui::info("building (live makepkg output below)…");
    let st = std::process::Command::new("makepkg").args(makepkg_args(cli)).current_dir(&dest).status()?;
    if !st.success() {
        anyhow::bail!("makepkg failed — inspect output above");
    }

    let built: Vec<PathBuf> = std::fs::read_dir(&dest)?
        .filter_map(|e| e.ok().map(|x| x.path()))
        .filter(|p| p.extension().map(|x| x == "zst").unwrap_or(false))
        .collect();
    if built.is_empty() {
        anyhow::bail!("makepkg succeeded but no .pkg.tar.zst found in {}", dest.display());
    }
    let newest = pick_pkg(&built);
    ui::ok(&format!("built {} ({})", newest.display(), ui::kb(std::fs::metadata(newest)?.len())));
    record_manifest(ManifestEntry {
        spec: format!("aur:{name}"),
        origin: "aur".into(),
        version: p.version,
        arch_pkg: newest.display().to_string(),
        url: aur::clone_url(name),
    })?;
    if ui::confirm(&format!("install {} with pacman -U? (needs sudo)", newest.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default()), cli.noconfirm) {
        pacman_cmd::pacman(&["-U".to_string(), newest.display().to_string()], false)?;
        ui::ok(&format!("installed {name}"));
        maybe_clean(&dest, cli, "AUR checkout");
    } else {
        ui::hint(&format!("install later: sudo pacman -U {}", newest.display()));
    }
    Ok(())
}

fn install_foreign(
    reg: &Registry,
    os: &str,
    release: Option<String>,
    name: String,
    version: Option<String>,
    cli: &Cli,
) -> Result<()> {
    let e = reg
        .lookup_foreign(os, release.as_deref(), &name)
        .with_context(|| {
            format!("{os}:{name} is absent from the xpm registry. Pass a package URL or local file")
        })?;
    if let Some(pin) = version {
        anyhow::ensure!(
            pin == e.version,
            "requested {name} {pin}; the registry contains {}",
            e.version
        );
    }
    if cli.dry_run {
        ui::info(&format!(
            "Would convert {} {} from {}",
            e.name, e.version, e.pool
        ));
        return Ok(());
    }
    install_foreign_url(&e.pool, &format!("{os}:{}", e.name), reg, cli)
}

fn makepkg_args(cli: &Cli) -> Vec<&'static str> {

    let _ = cli;
    vec!["-s", "--noconfirm", "-f"]
}

fn run_makepkg_and_offer(build_dir: &std::path::Path, pb_text: &str, dest: &std::path::Path, name: &str, spec: &str, origin: &str, version: &str, url: &str, cli: &Cli) -> Result<()> {
    std::fs::create_dir_all(build_dir)?;
    std::fs::write(build_dir.join("PKGBUILD"), pb_text)?;
    ui::info(&format!("building {} in {} (live makepkg output below)…", name, build_dir.display()));
    let st = std::process::Command::new("makepkg").args(makepkg_args(cli)).current_dir(build_dir).status()?;
    if !st.success() {
        anyhow::bail!("makepkg failed in {} — see output above. Sources kept at {} for inspection", build_dir.display(), dest.display());
    }
    let built: Vec<PathBuf> = std::fs::read_dir(build_dir)?
        .filter_map(|e| e.ok().map(|x| x.path()))
        .filter(|p| p.extension().map(|x| x == "zst").unwrap_or(false))
        .collect();
    if built.is_empty() {
        anyhow::bail!("makepkg succeeded but no .pkg.tar.zst found in {}", build_dir.display());
    }

    if let Some(head) = git_head(dest) {
        let _ = std::fs::write(build_dir.join(".xpm-built-rev"), head);
    }
    let newest = pick_pkg(&built);
    ui::ok(&format!("built {} ({})", newest.display(), ui::kb(std::fs::metadata(newest)?.len())));
    record_manifest(ManifestEntry {
        spec: spec.to_string(),
        origin: origin.to_string(),
        version: version.to_string(),
        arch_pkg: newest.display().to_string(),
        url: url.to_string(),
    })?;
    if ui::confirm(&format!("install {} with pacman -U? (needs sudo)", newest.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default()), cli.noconfirm) {
        pacman_cmd::pacman(&["-U".to_string(), newest.display().to_string()], false)?;
        ui::ok(&format!("installed {name}-xpm"));
        maybe_clean(dest, cli, "source checkout");
        maybe_clean(build_dir, cli, "build dir");
    } else {
        ui::hint(&format!("install later: sudo pacman -U {}", newest.display()));
        maybe_clean(dest, cli, "source checkout");
        ui::hint(&format!("build kept at {} (use --keep to always keep sources)", build_dir.display()));
    }
    Ok(())
}

fn install_arch_asset(url: &str, raw: &str, cli: &Cli) -> Result<()> {
    let dl = cache_dir().join("foreign");
    std::fs::create_dir_all(&dl)?;
    let asset = source::asset_filename(url);
    let dest = dl.join(&asset);
    if !dest.exists() {
        let t0 = std::time::Instant::now();
        convert::download_pool(url, &dest)?;
        ui::ok(&format!("downloaded {} in {}ms", ui::kb(std::fs::metadata(&dest)?.len()), t0.elapsed().as_millis()));
    } else {
        ui::info(&format!("reusing cached {}", dest.display()));
    }

    pacman_cmd::pacman(&["-Qip".to_string(), dest.display().to_string()], false).with_context(|| format!("{} is not a valid Arch package", dest.display()))?;
    let version = source::asset_name_version(url).and_then(|(_, v)| v).unwrap_or_else(|| "?".into());
    record_manifest(ManifestEntry {
        spec: raw.to_string(),
        origin: "pkg".into(),
        version,
        arch_pkg: dest.display().to_string(),
        url: url.to_string(),
    })?;
    if ui::confirm(&format!("install {asset} with pacman -U? (needs sudo)"), cli.noconfirm) {
        pacman_cmd::pacman(&["-U".to_string(), dest.display().to_string()], false)?;
        ui::ok(&format!("installed {asset}"));
        if keep_cache(cli) {
            ui::hint(&format!("keep cache: file kept at {}", dest.display()));
        } else {
            let _ = std::fs::remove_file(&dest);
            ui::ok("cache auto-cleaned (downloaded package)");
        }
    } else {
        ui::hint(&format!("install later: sudo pacman -U {}", dest.display()));
    }
    Ok(())
}

fn install_foreign_url(url: &str, raw: &str, reg: &Registry, cli: &Cli) -> Result<()> {
    with_cached_download(url, "foreign", cli, |dest| xconvert(dest, None, raw, Some(url), reg, cli))
}

fn with_cached_download<T>(
    url: &str, category: &str, cli: &Cli, use_file: impl FnOnce(&std::path::Path) -> Result<T>,
) -> Result<T> {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut hash = DefaultHasher::new();
    url.hash(&mut hash);
    let dl = cache_dir()
        .join(category)
        .join(format!("{:016x}", hash.finish()));
    std::fs::create_dir_all(&dl)?;
    let lock = std::fs::File::open(&dl)?;
    lock.lock()?;
    let dest = dl.join(source::asset_filename(url));
    if !dest.is_file() || cli.force {
        ui::info(&format!("Downloading {}", source::asset_filename(url)));
        convert::download_pool(url, &dest)?;
    } else {
        ui::hint(&format!("Using cached {}", dest.display()));
    }
    use_file(&dest)
}

fn from_source(raw: &str, chroot: bool, reproducible: bool, dry_run: bool, build: bool, cli: &Cli, reg: &Registry) -> Result<()> {
    use colored::Colorize;
    let s = spec::parse(raw)?;
    let url = match &s {
        Spec::LocalFile { path } if release::is_release(path) => path.clone(),
        _ => source::clone_url(&s).with_context(|| format!("`{raw}` is not a source spec (try gh:user/repo or a full URL)"))?,
    };
    let urlkind = match &s {
        Spec::Url { .. } | Spec::LocalFile { .. } => source::url_kind(&url),
        _ => source::UrlKind::Git,
    };
    let local = matches!(s, Spec::LocalFile { .. });
    let badge = match urlkind {
        source::UrlKind::Git | source::UrlKind::Tarball => ui::badge("src"),
        source::UrlKind::AppImage => ui::badge("bin"),
        source::UrlKind::ArchPkg => ui::badge("pkg"),
        source::UrlKind::ForeignPkg => ui::badge("file"),
    };

    match &s {
        Spec::Url { .. } | Spec::LocalFile { .. } => ui::info(&format!("{badge} {}", s.short_name().cyan().bold())),
        _ => ui::info(&format!("{badge} {} {} {}", s.display_name().cyan().bold(), "->".dimmed(), url.dimmed())),
    }
    if dry_run {
        match urlkind {
            source::UrlKind::Git => {
                ui::hint(&format!("detect+synthesize only (dry-run, no clone). chroot={chroot} reproducible={reproducible}"));
                ui::hint(&format!("would clone to ~/.cache/xpm/src/{} then detect (meson/cmake/cargo/go) + write PKGBUILD.xpm-synthesized", source::dirname(&s)));
            }
            source::UrlKind::Tarball | source::UrlKind::AppImage => {
                let input = if local { "use the local file" } else { "download the release once" };
                ui::hint(&format!("dry-run: would {input} and package {} with makepkg", release::package_name(&url)?));
            }
            source::UrlKind::ArchPkg => {
                ui::hint("dry-run: would download the Arch package + offer pacman -U");
            }
            source::UrlKind::ForeignPkg => {
                ui::hint("dry-run: would download the foreign package + convert to an Arch equivalent (see `xpm xconvert`)");
            }
        }
        return Ok(());
    }

    if matches!(urlkind, source::UrlKind::Tarball | source::UrlKind::AppImage) {
        return release::install(&url, local, build, cli);
    }
    if matches!(urlkind, source::UrlKind::ArchPkg) {
        return install_arch_asset(&url, raw, cli);
    }
    if matches!(urlkind, source::UrlKind::ForeignPkg) {
        return install_foreign_url(&url, raw, reg, cli);
    }
    let root = cache_dir().join("src");
    std::fs::create_dir_all(&root)?;
    let depth = cli.depth;
    let t0 = std::time::Instant::now();

    let depth_note = if depth == 0 { "full history".to_string() } else { format!("--depth={depth}") };
    ui::hint(&format!("clone {depth_note} (override: `--depth N`, 0 = full)"));
    let (checkout, _) = ui::spin("fetching source…", || source::fetch(&s, &root, depth));
    let dest = checkout?;
    let fetch_ms = t0.elapsed().as_millis();
    ui::ok(&format!("fetched {} in {fetch_ms}ms", dest.display()));
    let proot = source::payload_root(&dest);
    let sys = source::detect(&proot);
    println!("{} build system: {} — {}", "→".cyan().bold(), sys_name(&sys).yellow().bold(), source::build_hint(&sys).dimmed());

    let name = source::dirname(&s);
    let ver = source::guess_version(&proot);

    if matches!(sys, source::BuildSys::Unknown) {
        let entries = source::plan_bin(&proot, &name);
        if entries.is_empty() {
            anyhow::bail!("no known build file in {} (need PKGBUILD/meson/CMake/Cargo/go/configure/Makefile) and no prebuilt binaries found — inspect {}", dest.display(), dest.display());
        }
        let asset = source::asset_filename(&url);
        let prefix = proot.strip_prefix(&dest).ok().map(|p| {
            let s = p.to_string_lossy().to_string();
            if s.is_empty() { String::new() } else { format!("{s}/") }
        }).unwrap_or_default();
        let binpb = source::synthesize_bin_pkgbuild(&name, &ver, &url, &asset, &prefix, &entries);
        std::fs::write(dest.join("PKGBUILD.xpm-synthesized"), &binpb)?;
        ui::ok(&format!("wrote {}/PKGBUILD.xpm-synthesized (binary install plan: {} files, provides {})", dest.display(), entries.len(), name));
        if !build {
            ui::hint(&format!("fetched only (no --build): review {}/PKGBUILD.xpm-synthesized, then re-run with --build", dest.display()));
            record_manifest(ManifestEntry {
                spec: raw.to_string(),
                origin: "bin".into(),
                version: source::git_ref(&s).unwrap_or_else(|| ver.clone()),
                arch_pkg: format!("{name}-xpm (fetched, unbuilt)"),
                url,
            })?;
            return Ok(());
        }
        if pacman_cmd::is_root() {
            ui::warn("running as root — not building (makepkg refuses root). Inspect + build as user.");
            record_manifest(ManifestEntry {
                spec: raw.to_string(),
                origin: "bin".into(),
                version: source::git_ref(&s).unwrap_or_else(|| ver.clone()),
                arch_pkg: format!("{name}-xpm (fetched, unbuilt — root guard)"),
                url,
            })?;
            return Ok(());
        }
        if !ui::confirm(&format!("wrap {} prebuilt files from {name}-{ver} into {name}-xpm?", entries.len()), cli.noconfirm) {
            ui::hint(&format!("skipped wrap. Review: less {}/PKGBUILD.xpm-synthesized", dest.display()));
            return Ok(());
        }
        let build_dir = cache_dir().join("build").join(&name);
        return run_makepkg_and_offer(&build_dir, &binpb, &dest, &name, raw, "bin", &ver, &url, cli);
    }
    let mut pb = source::synthesize_pkgbuild(&name, &ver, &url, &sys);

    if matches!(sys, source::BuildSys::Meson) && proot.join("Cargo.toml").exists() && !pb.contains("'cargo'") {
        pb = pb.replacen("makedepends=(", "makedepends=('cargo' ", 1);
    }
    std::fs::write(dest.join("PKGBUILD.xpm-synthesized"), &pb)?;
    ui::ok(&format!("wrote {}/PKGBUILD.xpm-synthesized (real Arch wrapper — never raw `make install`)", dest.display()));
    if reproducible {
        ui::hint("reproducible: SOURCE_DATE_EPOCH would be pinned at build");
    }
    if chroot {
        ui::hint("chroot: build with `extra-x86_64-build` / systemd-nspawn as nobody (needs devtools)");
    }

    if !build {
        ui::hint(&format!("fetched only (no --build): review {}/PKGBUILD.xpm-synthesized, then re-run with --build", dest.display()));
        record_manifest(ManifestEntry {
            spec: raw.to_string(),
            origin: "src".into(),
            version: source::git_ref(&s).unwrap_or_else(|| "HEAD".into()),
            arch_pkg: format!("{name}-xpm (fetched, unbuilt)"),
            url,
        })?;
        return Ok(());
    }
    if pacman_cmd::is_root() {
        ui::warn("running as root — not building (makepkg refuses root). Inspect + build as user.");
        record_manifest(ManifestEntry {
            spec: raw.to_string(),
            origin: "src".into(),
            version: source::git_ref(&s).unwrap_or_else(|| "HEAD".into()),
            arch_pkg: format!("{name}-xpm (cloned, unbuilt — root guard)"),
            url,
        })?;
        return Ok(());
    }

    if matches!(sys, source::BuildSys::Pkgbuild) {
        if !ui::confirm("upstream PKGBUILD found — build with makepkg -s?", cli.noconfirm) {
            ui::hint(&format!("skipped build. Manual: cd {} && makepkg -s", dest.display()));
            return Ok(());
        }
        ui::info("building (live makepkg output below)…");
        let st = std::process::Command::new("makepkg").args(makepkg_args(cli)).current_dir(&dest).status()?;
        if !st.success() {
            anyhow::bail!("makepkg failed — inspect output above (missing deps? review PKGBUILD in {})", dest.display());
        }
        ui::ok("built — install with `sudo pacman -U *.pkg.tar.zst`");
        record_manifest(ManifestEntry {
            spec: raw.to_string(),
            origin: "src".into(),
            version: source::git_ref(&s).unwrap_or_else(|| "HEAD".into()),
            arch_pkg: format!("{name}-xpm"),
            url: url.clone(),
        })?;

        return Ok(());
    }

    let build_dir = cache_dir().join("build").join(&name);
    let pkgdir_name = format!("{name}-xpm");

    if !cli.force {
        if let Some(cached) = reuse_cached_build(&dest, &build_dir, &pkgdir_name, &pb) {
        ui::ok(&format!("cached build {} is up to date — skipping rebuild", cached.display()));
        record_manifest(ManifestEntry {
            spec: raw.to_string(),
            origin: "src".into(),
            version: source::git_ref(&s).unwrap_or_else(|| ver.clone()),
            arch_pkg: cached.display().to_string(),
            url: url.clone(),
        })?;
        if ui::confirm(&format!("install {} with pacman -U? (needs sudo)", cached.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default()), cli.noconfirm) {
            pacman_cmd::pacman(&["-U".to_string(), cached.display().to_string()], false)?;
            ui::ok(&format!("installed {name}-xpm"));
            maybe_clean(&dest, cli, "source checkout");
            maybe_clean(&build_dir, cli, "build dir");
        } else {
            ui::hint(&format!("install later: sudo pacman -U {}", cached.display()));
            maybe_clean(&dest, cli, "source checkout");
        }
        return Ok(());
        }
    }
    if !ui::confirm(&format!("build {name}-{ver} with makepkg -s? (synthesized PKGBUILD)"), cli.noconfirm) {
        ui::hint(&format!("skipped build. Review: less {}/PKGBUILD.xpm-synthesized", dest.display()));
        return Ok(());
    }
    let version = source::git_ref(&s).unwrap_or_else(|| ver.clone());
    run_makepkg_and_offer(&build_dir, &pb, &dest, &name, raw, "src", &version, &url, cli)
}

fn sys_name(s: &source::BuildSys) -> &'static str {
    match s {
        source::BuildSys::Pkgbuild => "PKGBUILD",
        source::BuildSys::Cargo => "cargo",
        source::BuildSys::Go => "go",
        source::BuildSys::Cmake => "cmake",
        source::BuildSys::Meson => "meson",
        source::BuildSys::Autoconf => "autoconf",
        source::BuildSys::Make => "make",
        source::BuildSys::Unknown => "unknown",
    }
}

fn xconvert(
    file: &std::path::Path,
    out: Option<&std::path::Path>,
    spec: &str,
    remote: Option<&str>,
    reg: &Registry,
    cli: &Cli,
) -> Result<()> {
    let package = convert::Package::read(file).with_context(|| {
        if remote.is_some() {
            format!(
                "inspect cached {} (use --force to download again)",
                file.display()
            )
        } else {
            format!("inspect {}", file.display())
        }
    })?;
    anyhow::ensure!(
        cli.module_deb.is_empty() || package.os == "debian",
        "--module-deb can link private libraries to Debian packages"
    );
    ui::info(&format!(
        "{} {}  [{} → Arch · {}]",
        package.name, package.upstream_version, package.os, package.arch
    ));
    compat::warn_older_package(&package);
    let mapped = reg.translate_all(package.os, &package.deps);
    let mut deps = std::collections::BTreeSet::new();
    let mut unresolved = Vec::new();
    let catalog = if package.os == "debian"
        && (!cli.module_deb.is_empty() || mapped.iter().any(|(_, _, known)| !known))
    {
        modules::catalog(&cli.module_deb)?
    } else {
        Vec::new()
    };
    let mut candidates = std::collections::BTreeMap::new();
    for (original, arch, known) in &mapped {
        if cli.review_scripts {
            println!("    {original} → {arch}");
        }
        if let Some(module) = modules::select(&catalog, original, &package.arch, *known) {
            candidates.insert(module.id(), module);
        } else if *known {
            deps.insert(arch.clone());
        } else {
            unresolved.push(original.as_str());
        }
    }
    let private: Vec<_> = candidates.values().copied().collect();
    let module_names = private
        .iter()
        .map(|m| m.name.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    if !private.is_empty() {
        ui::info(&format!(
            "Private compatibility modules available: {module_names}"
        ));
    }
    let older_libraries: std::collections::BTreeSet<_> = mapped
        .iter()
        .filter(|(_, _, known)| !known && package.arch == std::env::consts::ARCH)
        .filter_map(|(dep, _, _)| {
            compat::newer_library(package.os, dep, std::path::Path::new("/usr/lib"))
        })
        .collect();
    for detail in &older_libraries {
        ui::warn(detail);
    }
    if !unresolved.is_empty() {
        let hint = if package.os == "debian" {
            let suite = debian_env::suggested_suite(&package.upstream_version);
            if cli.with_modules && cli.module_deb.is_empty() && !cli.install.is_empty()
                && !cli.dry_run && !cli.noconfirm && !cli.review_scripts
            {
                if let Some(suite) = suite {
                    ui::warn(&format!("Missing native dependencies: {}", unresolved.join(", ")));
                    if ui::confirm(&format!("Install {} with APT in the shared Debian {suite} environment?", package.name), false) {
                        return debian_env::install_file(suite, &package, file, remote.is_some(), cli);
                    }
                }
            }
            format!("Supply private libraries with --module-deb FILE, or install with APT using xpm -S {} --debian-env {}", remote.unwrap_or(spec), suite.unwrap_or("SUITE"))
        } else if older_libraries.is_empty() {
            format!("For dependencies with a compatible Arch equivalent, add it to [{}] in /etc/xpm/dep-map.toml", package.os)
        } else {
            "Use a build for your Arch libraries, or run this package in its original distribution"
                .to_owned()
        };
        anyhow::bail!(
            "Cannot resolve {} for {}. {hint}",
            unresolved.join(", "),
            package.name
        );
    }
    if !private.is_empty() && !cli.with_modules && cli.module_deb.is_empty() {
        if cli.dry_run {
            ui::hint("Would offer to link private modules before building");
        } else if cli.noconfirm
            || !ui::confirm(
                "Link private modules to this package? (shared with other xpm packages)",
                false,
            )
        {
            anyhow::bail!("This build requires {module_names}. Retry with --with-modules to use the private libraries");
        }
    }
    deps.extend(candidates.keys().cloned());
    let pkgname = format!("xpm-foreign-{}", package.name);
    if cli.dry_run {
        ui::hint(&format!("Would build {}", package.filename(&pkgname)));
        return Ok(());
    }
    let outdir = match (out, remote) {
        (Some(out), _) => out.to_owned(),
        (None, Some(_)) => file
            .parent()
            .context("missing download directory")?
            .join("converted"),
        (None, None) => cache_dir().join("converted").join(&package.name),
    };
    let prepare = |stage: &std::path::Path| modules::link(stage, &private);
    let built = if cli.review_scripts {
        package.assemble(file, &outdir, &deps, &pkgname, prepare, |files| {
            for path in files {
                println!("    /{path}");
            }
            ui::confirm("Build the reviewed package?", cli.noconfirm)
        })
    } else {
        ui::spin("Building Arch package", || {
            package.assemble(file, &outdir, &deps, &pkgname, prepare, |_| true)
        })
        .0
    };
    let Some(pkg) = built.with_context(|| format!("convert {}", file.display()))? else {
        return Ok(());
    };
    ui::ok(&format!(
        "Built {}  ({})",
        package.filename(&pkgname),
        ui::kb(pkg.metadata()?.len())
    ));
    let built_modules = modules::archives(&private, &catalog, &outdir.join("modules"), reg, cli)?;
    let (new_ids, mut archives): (Vec<_>, Vec<_>) = built_modules.into_iter().unzip();
    archives.push(pkg.clone());
    if ui::confirm("Install with pacman?", cli.noconfirm) {
        let mut affected = modules::removable(std::slice::from_ref(&pkgname));
        affected.extend(new_ids);
        let result = pacman_cmd::install_files(&archives, cli.noconfirm, false)
            .and_then(|()| {
                pacman_cmd::verify_installed(&pkgname, &package.arch_version())?;
                modules::verify_links(&pkgname, candidates.keys())
            })
            .with_context(|| {
                format!(
                    "install {} with pacman (package kept at {})",
                    package.name,
                    pkg.display()
                )
            });
        let cleanup = modules::prune(&affected);
        result?;
        cleanup?;
        record_manifest(ManifestEntry {
            spec: spec.into(),
            origin: format!("{}->arch", package.os),
            version: package.upstream_version,
            arch_pkg: pkg.display().to_string(),
            url: remote
                .map(str::to_owned)
                .unwrap_or_else(|| file.display().to_string()),
        })?;
        if remote.is_some() && !keep_cache(cli) {
            std::fs::remove_file(file)?;
            maybe_clean(&outdir, cli, "converted package");
        }
    } else {
        ui::hint(&format!(
            "Install later with sudo pacman -U {}",
            archives
                .iter()
                .map(|p| source::shell_quote(&p.to_string_lossy()))
                .collect::<Vec<_>>()
                .join(" ")
        ));
    }
    Ok(())
}

fn xlist(foreign_only: bool) -> Result<()> {
    use colored::Colorize;
    let m = registry::load_manifest();
    if m.installed.is_empty() {
        ui::hint(&format!("manifest empty ({}) — install something first", registry::manifest_path().display()));
        return Ok(());
    }
    for e in &m.installed {
        if foreign_only && !e.origin.contains("->arch") {
            continue;
        }
        println!("[{}] {} {} {}", ui::badge(&e.origin), e.spec.cyan(), e.version.green(), format!("({})", e.arch_pkg).dimmed());
    }
    ui::ok(&format!("{} entries", m.installed.len()));
    Ok(())
}

fn bench(pkg: &str) -> Result<()> {
    use colored::Colorize;
    ui::info(&format!("resolve `{}` xpm-plan vs pacman -Si (5 runs each)", pkg.cyan()));
    let (xpm_ms, total_x) = ui::spin("benchmarking xpm resolve…", || {
        let mut v = vec![];
        for _ in 0..5 {
            let t0 = std::time::Instant::now();
            let _ = spec::parse(pkg);
            let _ = Registry::load();
            let _ = pacman_cmd::official_exists(pkg);
            v.push(t0.elapsed().as_millis());
        }
        v
    });
    let (pm_ms, total_p) = ui::spin("benchmarking pacman…", || {
        let mut v = vec![];
        for _ in 0..5 {
            let t0 = std::time::Instant::now();
            let _ = pacman_cmd::official_exists(pkg);
            v.push(t0.elapsed().as_millis());
        }
        v
    });
    let avg = |v: &[u128]| v.iter().sum::<u128>() / v.len().max(1) as u128;
    println!("{} pre-resolve avg: {}ms {xpm_ms:?} (wall {total_x}ms)", ui::badge("src"), avg(&xpm_ms));
    println!("{} -Si avg:         {}ms {pm_ms:?} (wall {total_p}ms)", ui::badge("repo"), avg(&pm_ms));
    ui::hint("This benchmark measures package resolution time.");
    Ok(())
}
