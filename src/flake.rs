use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn is_flake_root(dir: &Path) -> bool {
    dir.join("flake.nix").is_file()
}

fn absolutize(p: &Path) -> PathBuf {
    if p.is_absolute() {
        p.to_path_buf()
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join(p)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FlakeSource {
    Flag,
    Env,
    Walkup,
}

impl FlakeSource {
    pub fn label(&self) -> &'static str {
        match self {
            FlakeSource::Flag => "--flake",
            FlakeSource::Env => "XIN_FLAKE",
            FlakeSource::Walkup => "walk-up",
        }
    }
}

pub struct ResolvedFlake {
    pub root: PathBuf,
    pub source: FlakeSource,
}

/// Flake path from `XIN_FLAKE` (set declaratively by the NixOS module's
/// `programs.xin.flake`, or exported manually). Empty means unset.
pub fn env_flake() -> Option<PathBuf> {
    let v = std::env::var("XIN_FLAKE").ok()?;
    let v = v.trim();
    (!v.is_empty()).then(|| expand_home(v))
}

pub fn expand_home(p: &str) -> PathBuf {
    let home = std::env::var("HOME").unwrap_or_default();
    if p == "~" {
        PathBuf::from(home)
    } else if let Some(rest) = p.strip_prefix("~/") {
        PathBuf::from(home).join(rest)
    } else {
        PathBuf::from(p)
    }
}

pub fn find_candidate() -> Option<PathBuf> {
    let mut dir = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    loop {
        if is_flake_root(&dir) {
            return Some(dir);
        }
        if !dir.pop() {
            break;
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(bin) = exe.parent() {
            if bin.file_name().map(|n| n == "bin").unwrap_or(false) {
                if let Some(pkg) = bin.parent().map(Path::to_path_buf) {
                    if is_flake_root(&pkg) {
                        return Some(pkg);
                    }
                }
            }
        }
    }
    None
}

pub fn resolve_with(
    explicit: Option<&Path>,
    env: Option<PathBuf>,
    candidate: Option<PathBuf>,
) -> Result<ResolvedFlake, String> {
    if let Some(p) = explicit {
        let root = absolutize(p);
        if is_flake_root(&root) {
            return Ok(ResolvedFlake {
                root,
                source: FlakeSource::Flag,
            });
        }
        return Err(format!("--flake {} has no flake.nix", root.display()));
    }
    if let Some(env) = env {
        let root = absolutize(&env);
        if is_flake_root(&root) {
            return Ok(ResolvedFlake {
                root,
                source: FlakeSource::Env,
            });
        }
        return Err(format!(
            "XIN_FLAKE {} has no flake.nix (fix XIN_FLAKE/programs.xin.flake or pass --flake)",
            root.display()
        ));
    }
    if let Some(candidate) = candidate {
        if is_flake_root(&candidate) {
            return Ok(ResolvedFlake {
                root: candidate,
                source: FlakeSource::Walkup,
            });
        }
    }
    Err("no flake specified; pass --flake <path>, set XIN_FLAKE \
         (or programs.xin.flake), or run inside a flake"
        .into())
}

pub fn resolve_flake(explicit: Option<&Path>) -> Result<ResolvedFlake, String> {
    resolve_with(explicit, env_flake(), find_candidate())
}

pub fn parse_host_names(json: &str) -> Vec<String> {
    match serde_json::from_str::<Vec<String>>(json) {
        Ok(mut v) => {
            v.sort();
            v.dedup();
            v
        }
        Err(_) => Vec::new(),
    }
}

/// Host names are the keys of the flake's `nixosConfigurations`
/// output — the one place every NixOS flake must declare them.
/// `attrNames` does not force the configuration bodies, so this is
/// cheap. Any failure (no such output, broken flake) yields empty.
pub fn discover_hosts(root: &Path) -> Vec<String> {
    let out = Command::new("nix")
        .args([
            "eval",
            "--json",
            ".#nixosConfigurations",
            "--apply",
            "cfg: builtins.attrNames cfg",
        ])
        .current_dir(root)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output();
    match out {
        Ok(o) if o.status.success() => parse_host_names(&String::from_utf8_lossy(&o.stdout)),
        _ => Vec::new(),
    }
}

pub fn hostname() -> Option<String> {
    let s = std::fs::read_to_string("/proc/sys/kernel/hostname").ok()?;
    let name = s.trim().to_string();
    (!name.is_empty()).then_some(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_root(tag: &str) -> PathBuf {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.subsec_nanos())
            .unwrap_or(0);
        let dir =
            std::env::temp_dir().join(format!("xin-test-{}-{tag}-{n}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn touch(root: &Path, rel: &str) {
        let path = root.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "").unwrap();
    }

    fn fixture(tag: &str) -> PathBuf {
        let root = temp_root(tag);
        touch(&root, "flake.nix");
        touch(&root, "hosts/desktop/default.nix");
        root
    }

    #[test]
    fn parse_host_names_sorts_dedups_and_tolerates_garbage() {
        assert_eq!(
            parse_host_names(r#"["sandbox","desktop","desktop"]"#),
            vec!["desktop", "sandbox"]
        );
        assert!(parse_host_names("not json").is_empty());
        assert!(parse_host_names("{}").is_empty());
        assert!(parse_host_names("[]").is_empty());
    }

    #[test]
    fn resolve_explicit_validates_flake() {
        let root = fixture("resolve");
        assert_eq!(resolve_flake(Some(&root)).unwrap().root, root);
        let bad = root.join("nope");
        assert!(resolve_flake(Some(&bad)).is_err());
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn resolve_order_flag_env_walkup() {
        let root = fixture("a");
        let other = fixture("b");
        let r = resolve_with(Some(&root), Some(other.clone()), Some(other.clone())).unwrap();
        assert_eq!((r.root, r.source), (root.clone(), FlakeSource::Flag));
        let r = resolve_with(None, Some(other.clone()), Some(root.clone())).unwrap();
        assert_eq!((r.root, r.source), (other.clone(), FlakeSource::Env));
        let r = resolve_with(None, None, Some(root.clone())).unwrap();
        assert_eq!((r.root, r.source), (root.clone(), FlakeSource::Walkup));
        let e = resolve_with(None, None, None).err().unwrap();
        assert!(e.contains("--flake"), "{e}");
        for d in [&root, &other] {
            std::fs::remove_dir_all(d).ok();
        }
    }

    #[test]
    fn resolve_stale_env_is_an_error_not_a_fallback() {
        let root = fixture("stale");
        let stale = root.join("gone");
        let e = resolve_with(None, Some(stale), Some(root.clone()))
            .err()
            .unwrap();
        assert!(e.contains("XIN_FLAKE"), "{e}");
        std::fs::remove_dir_all(&root).ok();
    }
}
