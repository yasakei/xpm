use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;

const DEP_MAP_EMBED: &str = include_str!("../registry/dep-map.toml");
const INDEX_EMBED: &str = include_str!("../registry/index.json");

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
struct DepMapFile {
    version: u32,
    debian: HashMap<String, String>,
    fedora: HashMap<String, String>,
    alpine: HashMap<String, String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ForeignEntry {
    pub os: String,
    pub release: String,
    pub name: String,
    pub version: String,
    pub arch: String,
    pub pool: String,
    pub sha256: String,
    pub depends: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct IndexFile {
    version: u32,
    defaults: IndexDefaults,
    foreign: Vec<ForeignEntry>,
}

#[derive(Debug, Deserialize)]
struct IndexDefaults {
    debian_release: String,
    fedora_release: String,
}

pub struct Registry {
    pub dep_map_version: u32,
    pub index_version: u32,
    debian: HashMap<String, String>,
    fedora: HashMap<String, String>,
    alpine: HashMap<String, String>,
    pub foreign: Vec<ForeignEntry>,
    pub debian_default: String,
    pub fedora_default: String,
}

impl Registry {
    pub fn load() -> Result<Self> {
        let mut map: DepMapFile = toml::from_str(DEP_MAP_EMBED)?;
        let path = "/etc/xpm/dep-map.toml";
        match std::fs::read_to_string(path) {
            Ok(local) => {
                let custom: DepMapFile =
                    toml::from_str(&local).context("parse /etc/xpm/dep-map.toml")?;
                map.debian.extend(custom.debian);
                map.fedora.extend(custom.fedora);
                map.alpine.extend(custom.alpine);
                map.version = map.version.max(custom.version);
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            Err(e) => return Err(e).context(path),
        }
        let idx: IndexFile = serde_json::from_str(INDEX_EMBED).context("parse registry index")?;
        Ok(Self {
            dep_map_version: map.version,
            index_version: idx.version,
            debian: map.debian,
            fedora: map.fedora,
            alpine: map.alpine,
            foreign: idx.foreign,
            debian_default: idx.defaults.debian_release,
            fedora_default: idx.defaults.fedora_release,
        })
    }

    pub fn translate_all(&self, os: &str, deps: &[String]) -> Vec<(String, String, bool)> {
        let table = match os {
            "fedora" => &self.fedora,
            "alpine" => &self.alpine,
            _ => &self.debian,
        };
        let mut cache = HashMap::new();
        deps.iter()
            .map(|dep| {
                let rich_or = dep
                    .strip_prefix('(')
                    .and_then(|s| s.strip_suffix(')'))
                    .filter(|s| os == "fedora" && s.contains(" or ") && !s.contains(['(', ')']));
                let choices = rich_or.unwrap_or(dep);
                let alternatives: Vec<_> = choices
                    .split(if rich_or.is_some() { " or " } else { "|" })
                    .map(|s| {
                        let base = s
                            .trim()
                            .split([' ', '(', '>', '<', '='])
                            .next()
                            .unwrap_or("");
                        base.strip_suffix(":any")
                            .or_else(|| base.strip_suffix(":native"))
                            .unwrap_or(base)
                    })
                    .collect();
                let mapped = table
                    .get(dep)
                    .or_else(|| alternatives.iter().find_map(|s| table.get(*s)))
                    .filter(|name| crate::convert::valid_name(name))
                    .cloned()
                    .or_else(|| {
                        alternatives.iter().find_map(|&base| {
                            cache
                                .entry(base.to_owned())
                                .or_insert_with(|| arch_provider(base))
                                .clone()
                        })
                    });
                let known = mapped.is_some();
                (
                    dep.clone(),
                    mapped.unwrap_or_else(|| alternatives[0].to_owned()),
                    known,
                )
            })
            .collect()
    }

    pub fn lookup_foreign(
        &self,
        os: &str,
        release: Option<&str>,
        name: &str,
    ) -> Option<ForeignEntry> {
        let rel_want = release.map(|s| s.to_string()).unwrap_or_else(|| {
            if os == "fedora" {
                self.fedora_default.clone()
            } else {
                self.debian_default.clone()
            }
        });

        self.foreign
            .iter()
            .find(|e| e.os == os && e.name == name && e.release == rel_want)
            .or_else(|| self.foreign.iter().find(|e| e.os == os && e.name == name))
            .cloned()
    }

    pub fn search_foreign(&self, q: &str) -> Vec<&ForeignEntry> {
        self.foreign.iter().filter(|e| e.name.contains(q)).collect()
    }
}

fn arch_provider(dep: &str) -> Option<String> {
    let soname = dep.strip_prefix("so:").unwrap_or(dep);
    let path = if dep.starts_with('/') {
        PathBuf::from(dep)
    } else if let Some(cmd) = dep
        .strip_prefix("cmd:")
        .filter(|s| crate::convert::valid_name(s))
    {
        PathBuf::from("/usr/bin").join(cmd)
    } else if soname.contains(".so") && crate::convert::valid_name(soname) {
        PathBuf::from("/usr/lib").join(soname)
    } else {
        return (crate::convert::valid_name(dep)
            && (crate::pacman_cmd::official_installed(dep)
                || crate::pacman_cmd::official_exists(dep)))
        .then(|| dep.to_owned());
    };
    let out = std::process::Command::new("pacman")
        .arg("-Qqo")
        .arg("--")
        .arg(path)
        .output()
        .ok()?;
    let name = std::str::from_utf8(&out.stdout).ok()?.trim();
    (out.status.success() && crate::convert::valid_name(name)).then(|| name.to_owned())
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Manifest {
    pub installed: Vec<ManifestEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ManifestEntry {
    pub spec: String,
    pub origin: String,
    pub version: String,
    pub arch_pkg: String,
    pub url: String,
}

pub fn manifest_path() -> PathBuf {
    let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".into());
    PathBuf::from(home).join(".local/share/xpm/manifest.json")
}

pub fn load_manifest() -> Manifest {
    let p = manifest_path();
    std::fs::read_to_string(&p)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn record_manifest(e: ManifestEntry) -> Result<()> {
    let p = manifest_path();
    let dir = p.parent().context("missing manifest directory")?;
    std::fs::create_dir_all(dir)?;
    let lock = std::fs::File::open(dir)?;
    lock.lock()?;
    let mut m: Manifest = match std::fs::read(&p) {
        Ok(data) => {
            serde_json::from_slice(&data).with_context(|| format!("parse {}", p.display()))?
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Manifest::default(),
        Err(e) => return Err(e.into()),
    };
    m.installed.retain(|x| x.arch_pkg != e.arch_pkg);
    m.installed.push(e);
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    serde_json::to_writer_pretty(&mut tmp, &m)?;
    tmp.persist(&p)?;
    Ok(())
}
