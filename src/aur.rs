use anyhow::{Context, Result};
use serde::Deserialize;

#[derive(Debug, Deserialize)]
struct RpcSearch {
    results: Vec<AurPkg>,
}

#[derive(Debug, Deserialize, Clone)]
pub struct AurPkg {
    #[serde(rename = "Name")]
    pub name: String,
    #[serde(rename = "Version")]
    pub version: String,
    #[serde(rename = "Description")]
    pub description: Option<String>,
    #[serde(rename = "URL")]
    pub url: Option<String>,
    #[serde(rename = "NumVotes")]
    pub votes: Option<u64>,
    #[serde(rename = "Popularity")]
    pub popularity: Option<f64>,
    #[serde(rename = "Depends")]
    pub depends: Option<Vec<String>>,
    #[serde(rename = "MakeDepends")]
    pub makedepends: Option<Vec<String>>,
}

pub fn rpc_get(url: &str) -> Result<String> {
    ureq::get(url)
        .set("User-Agent", concat!("xpm/", env!("CARGO_PKG_VERSION")))
        .call()
        .map_err(|e| anyhow::anyhow!("AUR RPC failed: {e}"))?
        .into_string()
        .map_err(|e| e.into())
}

pub fn search(query: &str) -> Result<Vec<AurPkg>> {
    let url = format!("https://aur.archlinux.org/rpc/v5/search/{}", query);
    let body = rpc_get(&url)?;
    let r: RpcSearch = serde_json::from_str(&body).context("parse AUR search")?;
    Ok(r.results)
}

pub fn info(pkgs: &[String]) -> Result<Vec<AurPkg>> {
    let q: Vec<String> = pkgs.iter().flat_map(|p| ["arg[]=".to_string(), p.clone()]).collect();

    let mut url = "https://aur.archlinux.org/rpc/v5/info?".to_string();
    for (i, p) in pkgs.iter().enumerate() {
        if i > 0 {
            url.push('&');
        }
        url.push_str("arg[]=");
        url.push_str(p);
    }
    let _ = q;
    let body = rpc_get(&url)?;
    let r: RpcSearch = serde_json::from_str(&body).context("parse AUR info")?;
    Ok(r.results)
}

pub fn clone_url(name: &str) -> String {
    format!("https://aur.archlinux.org/{name}.git")
}

pub fn parse_srcinfo(src: &str) -> (String, String, Vec<String>, Vec<String>) {
    let mut base = String::new();
    let mut ver = String::new();
    let mut deps = vec![];
    let mut mkdeps = vec![];
    for line in src.lines() {
        let line = line.trim();
        if let Some(v) = line.strip_prefix("pkgbase =") {
            base = v.trim().to_string();
        } else if line.starts_with("pkgver =") && ver.is_empty() {
            ver = line["pkgver =".len()..].trim().to_string();
        } else if let Some(v) = line.strip_prefix("depends =") {
            deps.push(v.trim().to_string());
        } else if let Some(v) = line.strip_prefix("makedepends =") {
            mkdeps.push(v.trim().to_string());
        }
    }
    (base, ver, deps, mkdeps)
}

pub fn ensure_clone(name: &str, dir: &std::path::Path, depth: u32) -> Result<std::path::PathBuf> {
    let dest = dir.join(name);
    if dest.join(".git").exists() {

        let mut args = vec!["pull", "--ff-only"];
        let depth_s;
        if depth > 0 {
            depth_s = depth.to_string();
            args.push("--depth");
            args.push(&depth_s);
        }
        let st = std::process::Command::new("git").args(["-C"]).arg(&dest).args(&args).output()?;
        if !st.status.success() {
            eprintln!("[aur] git pull warning: {}", String::from_utf8_lossy(&st.stderr));
        }
    } else if depth > 0 {
        let st = std::process::Command::new("git")
            .args(["clone", "--depth", &depth.to_string(), &clone_url(name)])
            .arg(&dest)
            .output()
            .context("git clone AUR")?;
        if !st.status.success() {
            anyhow::bail!("git clone failed: {}", String::from_utf8_lossy(&st.stderr));
        }
    } else {
        let st = std::process::Command::new("git")
            .args(["clone", &clone_url(name)])
            .arg(&dest)
            .output()
            .context("git clone AUR")?;
        if !st.status.success() {
            anyhow::bail!("git clone failed: {}", String::from_utf8_lossy(&st.stderr));
        }
    }
    Ok(dest)
}
