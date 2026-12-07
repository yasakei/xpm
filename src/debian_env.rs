//! On-demand Debian environments. APT owns package files and dependency edges.
use crate::{convert::Package, ui, Cli};
use anyhow::{bail, ensure, Context, Result};
use clap::Subcommand;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::IsTerminal,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

#[derive(Subcommand)]
pub enum Action {
    /// Keep the environment running for services or repeated commands
    Start { suite: String },
    /// Stop the environment and retain its filesystem
    Stop { suite: String },
    /// List explicitly installed xpm packages in the environment
    List { suite: String },
    /// Run a command inside the environment
    Run {
        suite: String,
        #[arg(required = true, trailing_var_arg = true, allow_hyphen_values = true)]
        command: Vec<String>,
    },
}

const INSTALL: &str = r#"
set -eu
dir=$4
cleanup() {
    apt-get clean
    rm -rf /var/lib/apt/lists/*
}
trap cleanup EXIT
name=$1
version=$2
mode=$3
target="$name${version:+=$version}"
set --
if [ -f "$dir/0.deb" ]; then
    chmod 755 "$dir"
    # APT prefers the first source for a version appearing in several repositories.
    # Index our exact input first so it cannot fetch a second copy from a mirror.
    for deb in "$dir"/*.deb; do
        chmod 644 "$deb"
        dpkg-deb -f "$deb" >> "$dir/Packages"
        printf 'Filename: ./%s\nSize: %s\nSHA256: %s\n\n' "${deb##*/}" \
            "$(stat -c %s "$deb")" "$(sha256sum "$deb" | cut -d' ' -f1)" >> "$dir/Packages"
    done
    printf 'deb [trusted=yes] file:%s ./\n' "$dir" > "$dir/local.list"
    if [ -f /etc/apt/sources.list ]; then cat /etc/apt/sources.list >> "$dir/local.list"; fi
    set -- -o "Dir::Etc::sourcelist=$dir/local.list"
fi
apt-get "$@" -o APT::Update::Error-Mode=any update -qq
if [ "$mode" = file ]; then set -- "$@" --reinstall; fi
apt-get "$@" -y --no-remove --no-install-recommends install "$target"
actual=$(dpkg-query -W -f='${Status} ${Version}' "$name")
case "$actual" in "install ok installed "*) ;; *) echo "$name failed to install" >&2; exit 1;; esac
[ -z "$version" ] || [ "$actual" = "install ok installed $version" ] || { echo "Unexpected installed package: $actual" >&2; exit 1; }
apt-mark manual "$name" >/dev/null
mkdir -p /var/lib/xpm/installed
touch "/var/lib/xpm/installed/$name"
"#;

const REMOVE: &str = r#"
set -eu
for pkg do
    test -f "/var/lib/xpm/installed/$pkg" || { echo "$pkg is not an xpm install in this environment" >&2; exit 1; }
done
plan=$(apt-get -s --autoremove remove "$@")
for removed in $(printf '%s\n' "$plan" | awk '$1 == "Remv" {print $2}'); do
    if test -f "/var/lib/xpm/installed/$removed"; then
        case " $* " in
            *" $removed "*) ;;
            *) echo "Removing these packages would also remove $removed" >&2; exit 1 ;;
        esac
    fi
done
apt-get -y --autoremove remove "$@"
for pkg do rm -f "/var/lib/xpm/installed/$pkg"; done
"#;

#[derive(PartialEq)]
enum Use {
    Install,
    Remove,
    Command,
}

struct Environment {
    name: String,
    suite: String,
    platform: &'static str,
    dir: PathBuf,
}

fn docker() -> Command {
    Command::new("docker")
}

fn checked(cmd: &mut Command) -> Result<()> {
    let status = cmd
        .status()
        .context("run Docker (install Docker and start its daemon)")?;
    ensure!(status.success(), "Docker command exited with {status}");
    Ok(())
}

fn output(cmd: &mut Command) -> Result<String> {
    let out = cmd
        .output()
        .context("run Docker (install Docker and start its daemon)")?;
    ensure!(
        out.status.success(),
        "Docker: {}",
        String::from_utf8_lossy(&out.stderr).trim()
    );
    Ok(String::from_utf8(out.stdout)?.trim().to_owned())
}

impl Environment {
    fn new(suite: &str) -> Result<Self> {
        ensure!(
            !suite.is_empty()
                && suite.bytes().all(|c| c.is_ascii_lowercase())
                && !matches!(
                    suite,
                    "latest" | "stable" | "oldstable" | "oldoldstable" | "testing" | "unstable"
                ),
            "use a Debian release codename such as bookworm or trixie"
        );
        let arch = std::env::consts::ARCH;
        let platform = match arch {
            "x86_64" => "linux/amd64",
            "aarch64" => "linux/arm64",
            _ => bail!("managed Debian environments currently support x86_64 and aarch64"),
        };
        let data = std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| std::env::var_os("HOME").map(|p| PathBuf::from(p).join(".local/share")))
            .context("missing user data directory")?;
        let dir = data
            .join("xpm/environments")
            .join(format!("{suite}-{arch}"));
        let namespace = format!("{:x}", Sha256::digest(dir.as_os_str().as_encoded_bytes()));
        let name = format!("xpm-{suite}-{arch}-{}", &namespace[..16]);
        Ok(Self {
            name,
            suite: suite.into(),
            platform,
            dir,
        })
    }

    fn lock(&self) -> Result<File> {
        fs::create_dir_all(&self.dir)?;
        let lock = File::open(&self.dir)?;
        lock.lock()?;
        Ok(lock)
    }

    fn running(&self, create: bool) -> Result<bool> {
        let filter = format!("name=^/{}$", self.name);
        let found = output(docker().args(["container", "ls", "-aq", "--filter", &filter]))?;
        if found.is_empty() {
            ensure!(create, "no xpm environment for Debian {}", self.suite);
            let image = format!("docker.io/library/debian:{}-slim", self.suite);
            let label = format!("io.xpm.environment={}", self.name);
            output(docker().args([
                "create",
                "--platform",
                self.platform,
                "--label",
                &label,
                "--name",
                &self.name,
                "--init",
                &image,
                "sleep",
                "infinity",
            ]))?;
            return Ok(false);
        }
        let state = output(docker().args([
            "inspect",
            "--type",
            "container",
            "--format",
            r#"{{index .Config.Labels "io.xpm.environment"}} {{.State.Running}}"#,
            &self.name,
        ]))?;
        let (owner, running) = state
            .split_once(' ')
            .context("invalid Docker inspect response")?;
        ensure!(
            owner == self.name,
            "Docker container {} is not managed by xpm",
            self.name
        );
        Ok(running == "true")
    }

    fn start(&self) -> Result<()> {
        output(docker().args(["start", &self.name])).map(|_| ())
    }

    fn stop(&self) -> Result<()> {
        output(docker().args(["stop", &self.name])).map(|_| ())
    }

    fn with_running(&self, usage: Use, op: impl FnOnce() -> Result<()>) -> Result<()> {
        let lock = self.lock()?;
        let was_running = self.running(usage == Use::Install)?;
        // Commands in an explicitly started environment may run in parallel.
        if was_running && usage == Use::Command {
            drop(lock);
        }
        if !was_running {
            self.start()?;
        }
        let result = op();
        if !was_running {
            if let Err(err) = self.stop() {
                if result.is_ok() {
                    return Err(err);
                }
                ui::warn(&format!("Could not stop {}: {err:#}", self.name));
            }
        }
        result
    }

    fn script(&self, script: &str) -> Command {
        let mut cmd = docker();
        cmd.args([
            "exec",
            "-i",
            "-e",
            "DEBIAN_FRONTEND=noninteractive",
            "-e",
            "LC_ALL=C",
            &self.name,
            "sh",
            "-ec",
            script,
            "xpm",
        ]);
        cmd
    }
}

fn package_name(name: &str) -> bool {
    name.as_bytes()
        .first()
        .is_some_and(u8::is_ascii_alphanumeric)
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"+.-".contains(&b))
}

fn install(
    env: &Environment,
    name: &str,
    version: Option<&str>,
    file: Option<&Path>,
    cli: &Cli,
) -> Result<()> {
    ensure!(package_name(name), "invalid Debian package name {name:?}");
    let suite = &env.suite;
    if cli.dry_run {
        ui::hint(&format!("Would install {name} with APT in Debian {suite}"));
        return Ok(());
    }
    env.with_running(Use::Install, || {
        let dir = output(docker().args(["exec", &env.name, "mktemp", "-d", "/tmp/xpm-XXXXXXXX"]))?;
        ensure!(
            dir.strip_prefix("/tmp/xpm-")
                .is_some_and(|s| s.len() == 8 && s.bytes().all(|b| b.is_ascii_alphanumeric())),
            "invalid staging path from Docker"
        );
        let stage_and_install = || -> Result<()> {
            for (i, path) in file
                .into_iter()
                .chain(cli.module_deb.iter().map(PathBuf::as_path))
                .enumerate()
            {
                let path = path
                    .canonicalize()
                    .with_context(|| format!("open {}", path.display()))?;
                ensure!(path.is_file(), "expected a DEB file at {}", path.display());
                // Stream from the client so the Docker daemon never needs access to host paths.
                checked(
                    env.script(r#"cat > "$1""#)
                        .arg(format!("{dir}/{i}.deb"))
                        .stdin(File::open(path)?),
                )?;
            }
            checked(
                env.script(INSTALL)
                    .args([
                        name,
                        version.unwrap_or(""),
                        if file.is_some() { "file" } else { "repo" },
                        &dir,
                    ])
                    .stdin(Stdio::null()),
            )
        };
        let result = stage_and_install();
        let cleanup = checked(docker().args(["exec", &env.name, "rm", "-rf", "--", &dir]));
        result.and(cleanup)
    })?;
    ui::ok(&format!("Installed {name} in Debian {suite}"));
    ui::hint(&format!(
        "Run: xpm env run {suite} -- COMMAND   Remove: xpm -R {name} --debian-env {suite}"
    ));
    Ok(())
}

pub fn install_file(
    suite: &str,
    pkg: &Package,
    file: &Path,
    downloaded: bool,
    cli: &Cli,
) -> Result<()> {
    ensure!(pkg.os == "debian", "expected a Debian binary package");
    ensure!(
        pkg.arch == "any" || pkg.arch == std::env::consts::ARCH,
        "{} targets {}, this machine is {}",
        pkg.name,
        pkg.arch,
        std::env::consts::ARCH
    );
    install(
        &Environment::new(suite)?,
        &pkg.name,
        Some(&pkg.upstream_version),
        Some(file),
        cli,
    )?;
    if downloaded && !cli.dry_run && !crate::keep_cache(cli) {
        fs::remove_file(file).context("clean cached Debian archive after installation")?;
    }
    Ok(())
}

pub fn install_targets(suite: &str, cli: &Cli) -> Result<()> {
    let env = Environment::new(suite)?;
    for raw in &cli.install {
        if raw.starts_with("https://") || raw.starts_with("http://") {
            let filename = crate::source::asset_filename(raw);
            ensure!(
                crate::convert::kind_of(Path::new(&filename)) == "debian",
                "expected a .deb URL"
            );
            if cli.dry_run {
                ui::hint(&format!(
                    "Would fetch {filename} and install it with APT in Debian {suite}"
                ));
                continue;
            }
            crate::with_cached_download(raw, "foreign", cli, |path| {
                install_file(suite, &Package::read(path)?, path, true, cli)
            })?;
        } else if crate::convert::kind_of(Path::new(raw)) == "debian" {
            let file = Path::new(raw);
            install_file(suite, &Package::read(file)?, file, false, cli)?;
        } else {
            let (name, version) = match raw.split_once('=') {
                Some((name, version)) => {
                    ensure!(
                        !version.is_empty()
                            && version
                                .bytes()
                                .all(|b| b.is_ascii_alphanumeric() || b".+~:-".contains(&b)),
                        "invalid Debian version"
                    );
                    (name, Some(version))
                }
                None => (raw.as_str(), None),
            };
            install(&env, name, version, None, cli)?;
        }
    }
    Ok(())
}

pub fn remove(suite: &str, cli: &Cli) -> Result<()> {
    let env = Environment::new(suite)?;
    ensure!(
        cli.remove.iter().all(|p| package_name(p)),
        "pass Debian package names to -R"
    );
    ensure!(
        !cli.cascade && !cli.nosave && !cli.unneeded,
        "Debian removal preserves configuration and other explicitly installed apps"
    );
    if cli.dry_run {
        ui::hint(&format!(
            "Would remove {} and unused dependencies from Debian {suite}",
            cli.remove.join(", ")
        ));
        return Ok(());
    }
    if ui::confirm(
        &format!(
            "Remove {} and unused dependencies from Debian {suite}?",
            cli.remove.join(", ")
        ),
        cli.noconfirm,
    ) {
        env.with_running(Use::Remove, || {
            checked(env.script(REMOVE).args(&cli.remove))
        })?;
    }
    Ok(())
}

pub fn manage(action: &Action, dry: bool) -> Result<()> {
    let suite = match action {
        Action::Start { suite }
        | Action::Stop { suite }
        | Action::Run { suite, .. }
        | Action::List { suite } => suite,
    };
    let env = Environment::new(suite)?;
    if dry {
        ui::hint(&format!(
            "Would use Debian {suite} environment {}",
            env.name
        ));
        return Ok(());
    }
    match action {
        Action::Start { .. } | Action::Stop { .. } => {
            let _lock = env.lock()?;
            let running = env.running(false)?;
            if matches!(action, Action::Start { .. }) && !running {
                env.start()?;
            }
            if matches!(action, Action::Stop { .. }) && running {
                env.stop()?;
            }
            Ok(())
        }
        Action::List { .. } => {
            env.with_running(Use::Command, || {
                checked(&mut env.script(
                    "if test -d /var/lib/xpm/installed; then ls -1 /var/lib/xpm/installed; fi",
                ))
            })
        }
        Action::Run { command, .. } => env.with_running(Use::Command, || {
            let mut cmd = docker();
            cmd.args(["exec", "-i"]);
            if std::io::stdin().is_terminal() && std::io::stdout().is_terminal() {
                cmd.arg("-t");
            }
            checked(cmd.arg(&env.name).args(command))
        }),
    }
}

// Only suggest an automatic release choice for explicit Debian revision markers.
pub fn suggested_suite(version: &str) -> Option<&'static str> {
    let revision = version.rsplit_once('-')?.1;
    [
        ("deb11u", "bullseye"),
        ("deb12u", "bookworm"),
        ("deb13u", "trixie"),
    ]
    .into_iter()
    .find_map(|(marker, suite)| {
        let (_, update) = revision.rsplit_once(marker)?;
        (!update.is_empty() && update.bytes().all(|b| b.is_ascii_digit())).then_some(suite)
    })
}
