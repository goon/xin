mod nix;
mod repo;
mod search;
mod ui;

use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;

use ui::{fit, panel, Paint};

struct CmdSpec {
    name: &'static str,
    group: &'static str,
    usage: &'static str,
    desc: &'static str,
}

const GROUPS: &[&str] = &["SYSTEM", "REPO", "PACKAGES", "HOSTS", "GENERAL"];

const SPECS: &[CmdSpec] = &[
    CmdSpec {
        name: "build",
        group: "SYSTEM",
        usage: "build [host] [options] [-- nix args]",
        desc: "build system configuration",
    },
    CmdSpec {
        name: "boot",
        group: "SYSTEM",
        usage: "boot [host] [options] [-- nix args]",
        desc: "build + set boot default",
    },
    CmdSpec {
        name: "switch",
        group: "SYSTEM",
        usage: "switch [host] [options] [-- nix args]",
        desc: "build + activate + boot default",
    },
    CmdSpec {
        name: "test",
        group: "SYSTEM",
        usage: "test [host] [options] [-- nix args]",
        desc: "build + activate (not boot default)",
    },
    CmdSpec {
        name: "update",
        group: "SYSTEM",
        usage: "update [host] [input...] [options]",
        desc: "update flake inputs, then switch",
    },
    CmdSpec {
        name: "generations",
        group: "SYSTEM",
        usage: "generations [--json]",
        desc: "list system generations",
    },
    CmdSpec {
        name: "rollback",
        group: "SYSTEM",
        usage: "rollback [--to N] [options]",
        desc: "roll back to previous generation",
    },
    CmdSpec {
        name: "clean",
        group: "SYSTEM",
        usage: "clean [--keep N] [--keep-since DUR] [--dry]",
        desc: "delete old generations, keep 5",
    },
    CmdSpec {
        name: "check",
        group: "SYSTEM",
        usage: "check [--all] [nix args]",
        desc: "nix flake check (+ evaluate all hosts)",
    },
    CmdSpec {
        name: "fmt",
        group: "SYSTEM",
        usage: "fmt [args]",
        desc: "nix fmt",
    },
    CmdSpec {
        name: "dir",
        group: "SYSTEM",
        usage: "dir",
        desc: "open a shell in the flake",
    },
    CmdSpec {
        name: "repo",
        group: "REPO",
        usage: "repo [show|path|set [path]|unset]",
        desc: "show or set the declared repo path",
    },
    CmdSpec {
        name: "search",
        group: "PACKAGES",
        usage: "search [term] [--json] [--limit N]",
        desc: "interactive package browser (--json for scripts)",
    },
    CmdSpec {
        name: "run",
        group: "PACKAGES",
        usage: "run <pkg> [args]",
        desc: "nix run nixpkgs#<pkg>",
    },
    CmdSpec {
        name: "shell",
        group: "PACKAGES",
        usage: "shell <pkg>...",
        desc: "nix shell nixpkgs#<pkg>...",
    },
    CmdSpec {
        name: "hosts",
        group: "HOSTS",
        usage: "hosts [--json]",
        desc: "list hosts (nixosConfigurations)",
    },
    CmdSpec {
        name: "doctor",
        group: "HOSTS",
        usage: "doctor",
        desc: "check paths, tools and hosts",
    },
    CmdSpec {
        name: "completion",
        group: "GENERAL",
        usage: "completion <bash|zsh|fish>",
        desc: "print shell completions",
    },
    CmdSpec {
        name: "help",
        group: "GENERAL",
        usage: "--help, -h",
        desc: "show this help",
    },
    CmdSpec {
        name: "version",
        group: "GENERAL",
        usage: "--version, -V",
        desc: "print version",
    },
];

fn spec_by_name(name: &str) -> Option<&'static CmdSpec> {
    SPECS.iter().find(|s| s.name == name)
}

fn pfx() -> String {
    let p = Paint::new(true);
    format!("{}{}xin{}", p.bold(), p.error, p.reset)
}

fn err_line(msg: &str) {
    eprintln!("{}: {}", pfx(), msg);
}

fn usage_line_err(line: &str) -> i32 {
    eprintln!("usage: {line}");
    2
}

fn help_lines(p: &Paint, err: bool, width: usize) -> Vec<String> {
    let (b, r) = (p.bold(), p.reset);
    let inner = width.saturating_sub(4);
    let mut lines: Vec<String> = Vec::new();
    if !err {
        for l in p.header().split('\n') {
            lines.push(fit(l, width, r));
        }
        lines.push(String::new());
    }
    let colw = SPECS
        .iter()
        .map(|s| s.usage.chars().count())
        .max()
        .unwrap_or(0);
    let indent = 2 + colw + 1;
    let mut body: Vec<String> = Vec::new();
    for group in GROUPS {
        let rows: Vec<&CmdSpec> = SPECS.iter().filter(|s| s.group == *group).collect();
        if rows.is_empty() {
            continue;
        }
        let dashes = inner.saturating_sub(group.len() + 1);
        body.push(format!("{}{} {}{}", p.faint, group, "─".repeat(dashes), r));
        for spec in rows {
            let spec_part = format!("  {b}{}{:<colw$}{r}", p.primary, spec.usage, r = p.reset);
            if inner >= indent + 24 {
                body.extend(ui::wrap_desc(
                    spec_part,
                    2 + colw,
                    indent,
                    spec.desc,
                    inner,
                    r,
                ));
            } else {
                body.push(fit(&spec_part, inner, r));
                body.extend(ui::wrap_desc("  ".into(), 2, 2, spec.desc, inner, r));
            }
        }
    }
    body.push(String::new());
    body.extend(ui::wrap_desc(
        format!("{}examples:{}", p.faint, r),
        9,
        9,
        "xin switch · xin hosts · xin doctor",
        inner,
        r,
    ));
    lines.extend(panel(p, "USAGE", "", &body, width));
    lines
}

fn usage(err: bool) -> i32 {
    let p = Paint::new(err);
    let fd = if err {
        libc::STDERR_FILENO
    } else {
        libc::STDOUT_FILENO
    };
    let width = ui::term_width_fd(fd).clamp(20, 80);
    let out = help_lines(&p, err, width).join("\n") + "\n";
    ui::print_guarded(&out, err);
    if err {
        2
    } else {
        0
    }
}

fn levenshtein(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut cur = vec![0usize; b.len() + 1];
    for i in 1..=a.len() {
        cur[0] = i;
        for j in 1..=b.len() {
            let cost = if a[i - 1] == b[j - 1] { 0 } else { 1 };
            cur[j] = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + cost);
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    prev[b.len()]
}

fn did_you_mean(word: &str) -> Option<&'static str> {
    let mut best: Option<(&str, usize)> = None;
    for spec in SPECS {
        let d = levenshtein(word, spec.name);
        if best.is_none_or(|(_, bd)| d < bd) {
            best = Some((spec.name, d));
        }
    }
    match best {
        Some((name, d)) if d <= 2 => Some(name),
        _ => None,
    }
}

fn choose_declared(input: &str, candidate: Option<&Path>) -> Result<PathBuf, String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        candidate
            .map(|c| c.to_path_buf())
            .ok_or_else(|| "empty answer and no detected flake".to_string())
    } else {
        repo::validate_repo(&repo::expand_home(trimmed))
    }
}

fn prompt_declare(candidate: Option<&Path>) -> Result<PathBuf, String> {
    let candidate = candidate.map(|c| c.to_path_buf());
    loop {
        match &candidate {
            Some(c) => eprint!(
                "xin: no repo declared yet\nDetected flake: {} [Enter to accept, or type a path]: ",
                c.display()
            ),
            None => eprint!("xin: no repo declared yet\nPath to your NixOS flake: "),
        }
        let _ = std::io::stderr().flush();
        let mut line = String::new();
        let n = std::io::stdin()
            .read_line(&mut line)
            .map_err(|e| e.to_string())?;
        if n == 0 {
            return Err("declaration aborted; save one with xin repo set <path>".into());
        }
        match choose_declared(&line, candidate.as_deref()) {
            Ok(root) => {
                repo::save_repo(&root)?;
                return Ok(root);
            }
            Err(e) => {
                eprintln!("\n{}: {} (try again, Ctrl-C to abort)", pfx(), e);
            }
        }
    }
}

fn needs_declaration(explicit: Option<&Path>) -> bool {
    explicit.is_none() && repo::load_saved_repo().is_none() && repo::load_system_repo().is_none()
}

fn need_repo(explicit: Option<&Path>, allow_prompt: bool) -> Result<repo::ResolvedRepo, String> {
    let res = repo::resolve_repo(explicit);
    let undeclared = match &res {
        Ok(r) => r.source == repo::RepoSource::Walkup,
        Err(_) => true,
    };
    if !(undeclared && needs_declaration(explicit)) {
        return res;
    }
    let candidate = match &res {
        Ok(r) => Some(r.root.clone()),
        Err(_) => repo::find_candidate(),
    };
    if allow_prompt && std::io::stdin().is_terminal() {
        let root = prompt_declare(candidate.as_deref())?;
        return Ok(repo::ResolvedRepo {
            root,
            source: repo::RepoSource::Saved,
        });
    }
    Err(match &candidate {
        Some(c) => format!(
            "no repo declared yet (detected {}); run xin repo set <path> or xin repo set {}",
            c.display(),
            c.display()
        ),
        None => format!(
            "no repo declared yet; run xin repo set <path> to save one to {}",
            repo::saved_repo_file().display()
        ),
    })
}

fn resolve_or_err(explicit: Option<&Path>) -> Result<PathBuf, i32> {
    need_repo(explicit, true).map(|r| r.root).map_err(|e| {
        err_line(&e);
        1
    })
}

fn validate_host(hosts: &[String], host: &str) -> Result<(), i32> {
    if host.is_empty() || host.contains('/') || !hosts.iter().any(|h| h == host) {
        err_line(&format!(
            "host '{host}' not found. Available hosts: {}",
            hosts.join(", ")
        ));
        return Err(1);
    }
    Ok(())
}

fn require_host(hosts: &[String], requested: Option<String>) -> Result<String, i32> {
    match requested {
        Some(h) => {
            validate_host(hosts, &h)?;
            Ok(h)
        }
        None => repo::hostname()
            .filter(|h| hosts.iter().any(|x| x == h))
            .ok_or_else(|| {
                err_line(&format!(
                    "could not determine hostname or it is not a nixosConfiguration. Available hosts: {}",
                    hosts.join(", ")
                ));
                1
            }),
    }
}

fn status_lines(
    p: &Paint,
    root_res: &Result<repo::ResolvedRepo, String>,
    width: usize,
) -> Vec<String> {
    let r = p.reset;
    let mut panels: Vec<Vec<String>> = Vec::new();

    let repo_lines: Vec<String> = match root_res {
        Ok(resolved) => {
            let root = &resolved.root;
            let mut lines = vec![
                format!("{}{}{}", p.primary, root.display(), r),
                format!("{}source{} {}", p.faint, r, resolved.source.label()),
            ];
            match nix::git_info(root) {
                Some((branch, dirty)) => {
                    let dot = if dirty {
                        format!("{}●{}", p.warn, r)
                    } else {
                        format!("{}●{}", p.success, r)
                    };
                    let state = if dirty { "dirty" } else { "clean" };
                    lines.push(format!("{dot} branch {branch} · {state}"));
                }
                None => lines.push(format!("{}not a git checkout{}", p.faint, r)),
            }
            match nix::list_system_generations()
                .into_iter()
                .find(|g| g.current)
            {
                Some(cur) => lines.push(format!(
                    "{}generation{} {} · {}",
                    p.faint, r, cur.number, cur.nixos_version
                )),
                None => lines.push(format!("{}no generations found{}", p.faint, r)),
            }
            lines
        }
        Err(e) => vec![
            format!("{}✗ {}{}", p.error, e, r),
            format!(
                "{}hint{} declare it with xin repo set <path>, or pass --repo <path>",
                p.faint, r
            ),
        ],
    };
    panels.push(panel(p, "01 · REPO", "", &repo_lines, width));

    if let Ok(resolved) = root_res {
        let root = &resolved.root;
        let hosts = repo::discover_hosts(root);
        let host_lines: Vec<String> = if hosts.is_empty() {
            vec![format!(
                "{}✗ no nixosConfigurations found in flake at {}{}",
                p.error,
                root.display(),
                r
            )]
        } else {
            match repo::hostname() {
                Some(h) if hosts.contains(&h) => vec![
                    format!("{}●{} {h} (this machine)", p.success, r),
                    format!("{}hosts:{} {}", p.faint, r, hosts.join(", ")),
                ],
                Some(h) => vec![
                    format!("{}○{} {h} — not a nixosConfiguration here", p.warn, r),
                    format!("{}hosts:{} {}", p.faint, r, hosts.join(", ")),
                ],
                None => vec![format!("{}hosts:{} {}", p.faint, r, hosts.join(", "))],
            }
        };
        panels.push(panel(p, "02 · HOST", "", &host_lines, width));
    }

    let tool_lines: Vec<String> = ["nix", "rom", "dix", "git"]
        .iter()
        .map(|name| match nix::which(name) {
            Some(path) => format!("{}✓{} {:<5} {}", p.success, r, name, path.display()),
            None => format!("{}✗{} {:<5} missing", p.error, r, name),
        })
        .collect();
    panels.push(panel(p, "03 · TOOLS", "", &tool_lines, width));

    let inner = width.saturating_sub(4);
    let inv = |cmd: &str| format!("{}xin{} {b}{}{cmd}{r}", p.faint, r, p.primary, b = p.bold());
    let pairs: [(&str, &str); 6] = [
        ("switch [host]", "test [host]"),
        ("build [host]", "boot [host]"),
        ("search [term]", "run <pkg>"),
        ("hosts", "doctor"),
        ("check --all", "clean"),
        ("repo", "--help"),
    ];
    let cmd_lines: Vec<String> = if inner >= 50 {
        let left_w = pairs.iter().map(|(l, _)| 4 + l.len()).max().unwrap_or(0);
        pairs
            .iter()
            .map(|(l, rr)| {
                let left = inv(l);
                if rr.is_empty() {
                    left
                } else {
                    format!("{}   {}", fit(&left, left_w, r), inv(rr))
                }
            })
            .collect()
    } else {
        pairs
            .iter()
            .flat_map(|(l, rr)| std::iter::once(l).chain(std::iter::once(rr)))
            .filter(|s| !s.is_empty())
            .map(|s| inv(s))
            .collect()
    };
    panels.push(panel(p, "04 · COMMANDS", "", &cmd_lines, width));

    let mut out: Vec<String> = Vec::new();
    for (i, l) in p.header().split('\n').enumerate() {
        let _ = i;
        out.push(fit(l, width, r));
    }
    out.push(String::new());
    for (i, panel_lines) in panels.iter().enumerate() {
        if i > 0 {
            out.push(String::new());
        }
        out.extend(panel_lines.iter().cloned());
    }
    out
}

/// How activation would escalate: "root", an elevation program path, or None.
fn elevation_status() -> Option<String> {
    if unsafe { libc::geteuid() } == 0 {
        return Some("root".into());
    }
    let path = std::env::var_os("PATH")?;
    nix::find_elevation_in(&path).map(|p| p.to_string_lossy().into_owned())
}

fn cmd_status_json(explicit: Option<&Path>) -> i32 {
    let resolved = repo::resolve_repo(explicit);
    let (repo_v, hosts, git_v, error_v, code) = match &resolved {
        Ok(r) => (
            serde_json::json!({"root": r.root.to_string_lossy(), "source": r.source.label()}),
            repo::discover_hosts(&r.root),
            match nix::git_info(&r.root) {
                Some((branch, dirty)) => {
                    serde_json::json!({"branch": branch, "dirty": dirty})
                }
                None => serde_json::Value::Null,
            },
            serde_json::Value::Null,
            0,
        ),
        Err(e) => (
            serde_json::Value::Null,
            Vec::new(),
            serde_json::Value::Null,
            serde_json::json!(e),
            1,
        ),
    };
    let gen_v = nix::list_system_generations()
        .into_iter()
        .find(|g| g.current)
        .map(|g| serde_json::json!({"number": g.number, "nixosVersion": g.nixos_version}));
    let mut tools = serde_json::Map::new();
    for t in ["nix", "rom", "dix", "git"] {
        let v = match nix::which(t) {
            Some(p) => serde_json::json!(p.to_string_lossy()),
            None => serde_json::Value::Null,
        };
        tools.insert(t.into(), v);
    }
    let v = serde_json::json!({
        "repo": repo_v,
        "error": error_v,
        "hostname": repo::hostname(),
        "hosts": hosts,
        "git": git_v,
        "generation": gen_v,
        "tools": tools,
        "elevation": elevation_status(),
    });
    println!("{v}");
    code
}

fn cmd_status(explicit: Option<&Path>) -> i32 {
    let p = Paint::new(false);
    let width = ui::term_width_fd(libc::STDOUT_FILENO).clamp(20, 80);
    let res = need_repo(explicit, true);
    let code = if res.is_err() { 1 } else { 0 };
    let lines = status_lines(&p, &res, width);
    ui::print_guarded(&(lines.join("\n") + "\n"), false);
    code
}

fn cmd_hosts(root: &Path, args: &[String], p: &Paint) -> i32 {
    let mut json = false;
    for a in args {
        match a.as_str() {
            "--json" => json = true,
            "-h" | "--help" => {
                println!("usage: xin hosts [--json]");
                return 0;
            }
            other => return usage_line_err(&format!("xin hosts: unknown option {other}")),
        }
    }
    let hosts = repo::discover_hosts(root);
    if json {
        println!(
            "{}",
            serde_json::to_string(&hosts).unwrap_or_else(|_| "[]".into())
        );
        return 0;
    }
    let width = ui::term_width_fd(libc::STDOUT_FILENO).clamp(20, 80);
    let current = repo::hostname();
    let lines: Vec<String> = if hosts.is_empty() {
        vec![format!(
            "{}✗ no nixosConfigurations found in flake at {}{}",
            p.error,
            root.display(),
            p.reset
        )]
    } else {
        hosts
            .iter()
            .map(|h| {
                if Some(h) == current.as_ref() {
                    format!(
                        "{}●{} {}{} (this machine){}",
                        p.success,
                        p.reset,
                        p.bold(),
                        h,
                        p.reset
                    )
                } else {
                    format!("  {h}")
                }
            })
            .collect()
    };
    let title = "HOSTS".to_string();
    let right = format!("{} hosts", hosts.len());
    let out = panel(p, &title, &right, &lines, width);
    ui::print_guarded(&(out.join("\n") + "\n"), false);
    if hosts.is_empty() {
        1
    } else {
        0
    }
}
fn cmd_repo(explicit: Option<&Path>, args: &[String], p: &Paint) -> i32 {
    let sub = args.first().map(String::as_str).unwrap_or("show");
    let r = p.reset;
    match sub {
        "-h" | "--help" => {
            println!("usage: xin repo [show|path|set [path]|unset]");
            0
        }
        "show" => {
            if args.len() > 1 {
                return usage_line_err("xin repo [show|path|set [path]|unset]");
            }
            let resolved = repo::resolve_repo(explicit);
            let mut lines: Vec<String> = Vec::new();
            let right = match &resolved {
                Ok(res) => {
                    lines.push(format!("{}{}{}", p.primary, res.root.display(), r));
                    lines.push(format!("{}source{} {}", p.faint, r, res.source.label()));
                    res.source.label().to_string()
                }
                Err(e) => {
                    lines.push(format!("{}✗ {}{}", p.error, e, r));
                    "undeclared".into()
                }
            };
            match repo::load_saved_repo() {
                Some(saved) => lines.push(format!("{}saved{} {}", p.faint, r, saved.display())),
                None => lines.push(format!(
                    "{}saved{} none — {}",
                    p.faint,
                    r,
                    repo::saved_repo_file().display()
                )),
            }
            lines.push(format!(
                "{}update:{} xin repo set <path> · clear: xin repo unset",
                p.faint, r
            ));
            let width = ui::term_width_fd(libc::STDOUT_FILENO).clamp(20, 80);
            let out = panel(p, "REPO", &right, &lines, width);
            ui::print_guarded(&(out.join("\n") + "\n"), false);
            if resolved.is_err() {
                1
            } else {
                0
            }
        }
        "path" => {
            if args.len() > 1 {
                return usage_line_err("xin repo path");
            }
            match repo::resolve_repo(explicit) {
                Ok(res) => {
                    println!("{}", res.root.display());
                    0
                }
                Err(e) => {
                    err_line(&e);
                    1
                }
            }
        }
        "set" => {
            if args.len() > 2 {
                return usage_line_err("xin repo set [path]");
            }
            let root = match args.get(1) {
                Some(path) => match repo::validate_repo(&repo::expand_home(path)) {
                    Ok(root) => root,
                    Err(e) => {
                        err_line(&e);
                        return 1;
                    }
                },
                None => {
                    if !std::io::stdin().is_terminal() {
                        err_line("repo set needs a path (stdin is not a terminal)");
                        return 1;
                    }
                    match prompt_declare(repo::find_candidate().as_deref()) {
                        Ok(root) => root,
                        Err(e) => {
                            err_line(&e);
                            return 1;
                        }
                    }
                }
            };
            match repo::save_repo(&root) {
                Ok(file) => {
                    println!(
                        "{}✓{} saved repo {} ({})",
                        p.success,
                        r,
                        root.display(),
                        file.display()
                    );
                    0
                }
                Err(e) => {
                    err_line(&e);
                    1
                }
            }
        }
        "unset" => {
            if args.len() > 1 {
                return usage_line_err("xin repo unset");
            }
            match repo::clear_saved_repo() {
                Ok(true) => {
                    println!(
                        "{}✓{} cleared saved repo ({})",
                        p.success,
                        r,
                        repo::saved_repo_file().display()
                    );
                    0
                }
                Ok(false) => {
                    println!("{}no saved repo declaration to clear{}", p.faint, r);
                    0
                }
                Err(e) => {
                    err_line(&e);
                    1
                }
            }
        }
        other => {
            err_line(&format!(
                "unknown repo subcommand '{other}'. Valid: show, path, set, unset"
            ));
            2
        }
    }
}

fn cmd_doctor(explicit: Option<&Path>, p: &Paint) -> i32 {
    let mut rows: Vec<(u8, &str, String)> = Vec::new();
    for tool in ["nix", "rom", "dix", "git"] {
        match nix::which(tool) {
            Some(path) => rows.push((0, tool, path.display().to_string())),
            // rom/dix are bundled with packaged xin; absence only breaks
            // pretty output/diffs, falling back to plain nix behaviour.
            None if tool == "rom" || tool == "dix" => {
                rows.push((1, tool, "not found (bundled with packaged xin)".into()))
            }
            None => rows.push((2, tool, "not found on PATH".into())),
        }
    }
    match elevation_status() {
        Some(e) => rows.push((0, "elevate", e)),
        None => rows.push((2, "elevate", "no doas/sudo/run0/pkexec on PATH".into())),
    }
    let resolved = need_repo(explicit, false);
    let mut failures = 0usize;
    match &resolved {
        Ok(resolved) => {
            let root = &resolved.root;
            rows.push((
                0,
                "repo",
                format!("{} ({})", root.display(), resolved.source.label()),
            ));
            match repo::load_saved_repo() {
                Some(saved) => rows.push((
                    0,
                    "saved",
                    format!(
                        "{} ({})",
                        saved.display(),
                        repo::saved_repo_file().display()
                    ),
                )),
                None => rows.push((
                    0,
                    "saved",
                    format!("not declared ({})", repo::saved_repo_file().display()),
                )),
            }
            match repo::load_system_repo() {
                Some(system) => rows.push((
                    0,
                    "system",
                    format!(
                        "{} ({})",
                        system.display(),
                        repo::system_repo_file().display()
                    ),
                )),
                None => rows.push((
                    0,
                    "system",
                    format!("not declared ({})", repo::system_repo_file().display()),
                )),
            }
            let hosts = repo::discover_hosts(root);
            if hosts.is_empty() {
                rows.push((
                    2,
                    "hosts",
                    format!("no nixosConfigurations in flake at {}", root.display()),
                ));
            } else {
                rows.push((0, "hosts", hosts.join(", ")));
            }
            match nix::git_info(root) {
                Some((branch, dirty)) => {
                    if dirty {
                        rows.push((1, "git", "working tree has uncommitted changes".into()));
                    } else {
                        rows.push((0, "git", format!("clean ({branch})")));
                    }
                }
                None => rows.push((1, "git", "not a git checkout".into())),
            }
        }
        Err(e) => {
            rows.push((2, "repo", e.clone()));
            if repo::load_saved_repo().is_some() {
                rows.push((2, "saved", "stale declaration".into()));
            }
        }
    }
    for (status, _, _) in &rows {
        if *status == 2 {
            failures += 1;
        }
    }
    let r = p.reset;
    let lines: Vec<String> = rows
        .iter()
        .map(|(status, label, detail)| {
            let (glyph, code) = match status {
                0 => ("✓", &p.success),
                1 => ("!", &p.warn),
                _ => ("✗", &p.error),
            };
            format!("{} {} {:<8} {}", p.wrap(code, glyph), r, label, detail)
        })
        .collect();
    let width = ui::term_width_fd(libc::STDOUT_FILENO).clamp(20, 80);
    let warnings = rows.iter().filter(|(s, _, _)| *s == 1).count();
    let right = match (failures, warnings) {
        (0, 0) => "all good".to_string(),
        (0, w) => format!("{w} warning(s)"),
        (f, 0) => format!("{f} failing"),
        (f, w) => format!("{f} failing · {w} warning(s)"),
    };
    let out = panel(p, "DOCTOR", &right, &lines, width);
    ui::print_guarded(&(out.join("\n") + "\n"), false);
    if failures > 0 {
        err_line(&format!("doctor found {failures} issue(s)"));
        1
    } else {
        println!("{}✓{} doctor: no issues", p.success, r);
        0
    }
}
fn cmd_check(root: &Path, args: &[String], p: &Paint) -> i32 {
    let mut all = false;
    let mut passthrough: Vec<String> = Vec::new();
    for a in args {
        match a.as_str() {
            "-a" | "--all" => all = true,
            "-h" | "--help" => {
                println!("usage: xin check [--all] [nix args]");
                return 0;
            }
            other => passthrough.push(other.to_string()),
        }
    }
    println!(
        "{} checking flake in {}…",
        p.wrap(&p.primary, "xin"),
        root.display()
    );
    let _ = std::io::stdout().flush();
    let mut argv: Vec<String> = vec!["flake".into(), "check".into()];
    argv.extend(passthrough);
    let refs: Vec<&str> = argv.iter().map(String::as_str).collect();
    let code = match nix::run_status("nix", &refs, root) {
        Ok(c) => c,
        Err(e) => {
            err_line(&e);
            return 1;
        }
    };
    if code != 0 {
        return code;
    }
    if all {
        let hosts = repo::discover_hosts(root);
        if hosts.is_empty() {
            err_line(&format!(
                "no nixosConfigurations found in flake at {}",
                root.display()
            ));
            return 1;
        }
        for host in &hosts {
            print!("  evaluating {host}…");
            let _ = std::io::stdout().flush();
            let start = Instant::now();
            match nix::eval_drvpath(root, host) {
                Ok(()) => println!(
                    " {}✓{} ({:.1}s)",
                    p.success,
                    p.reset,
                    start.elapsed().as_secs_f64()
                ),
                Err(e) => {
                    println!();
                    err_line(&e);
                    return 1;
                }
            }
        }
    }
    println!("{}✓{} flake check passed", p.success, p.reset);
    0
}

fn host_sugar(args: &[String], hosts: &[String]) -> Option<(String, Vec<String>)> {
    let first = args.first()?;
    if first.starts_with('-') || !hosts.iter().any(|h| h == first) {
        return None;
    }
    if args
        .iter()
        .any(|a| a == "-H" || a == "--hostname" || a.starts_with("--hostname="))
    {
        return None;
    }
    Some((first.clone(), args[1..].to_vec()))
}

fn exec_or_err(program: &str, args: Vec<String>, cwd: &Path) -> i32 {
    let e = nix::exec(program, &args, cwd);
    err_line(&e);
    1
}

#[derive(Debug)]
struct SysArgs {
    host: Option<String>,
    ask: bool,
    dry: bool,
    no_diff: bool,
    diff_full: bool,
    plain: bool,
    specialisation: Option<String>,
    update_all: bool,
    update_inputs: Vec<String>,
    passthrough: Vec<String>,
}

const ONE_VAL_FLAGS: &[&str] = &[
    "-j",
    "--max-jobs",
    "--cores",
    "--log-format",
    "--builders",
    "-I",
    "--include",
];
const TWO_VAL_FLAGS: &[&str] = &["--option", "--override-input"];
const NO_VAL_FLAGS: &[&str] = &[
    "--impure",
    "-L",
    "--print-build-logs",
    "-t",
    "--show-trace",
    "--refresh",
    "--offline",
    "--no-net",
    "--fallback",
    "-k",
    "--keep-going",
    "-K",
    "--keep-failed",
    "--repair",
    "--accept-flake-config",
    "--use-substitutes",
    "-Q",
    "--no-build-output",
    "--recreate-lock-file",
    "--no-update-lock-file",
    "--no-write-lock-file",
    "--no-use-registries",
    "--commit-lock-file",
    "--install-bootloader",
];

fn parse_system_args(cmd: &str, args: &[String], hosts: &[String]) -> Result<SysArgs, String> {
    let mut out = SysArgs {
        host: None,
        ask: false,
        dry: false,
        no_diff: false,
        diff_full: false,
        plain: false,
        specialisation: None,
        update_all: false,
        update_inputs: Vec::new(),
        passthrough: Vec::new(),
    };
    let rest: Vec<String> = match host_sugar(args, hosts) {
        Some((host, rest)) => {
            out.host = Some(host);
            rest
        }
        None => args.to_vec(),
    };
    let mut i = 0;
    while i < rest.len() {
        let tok = &rest[i];
        let next = |out: &SysArgs, i: usize, flag: &str| -> Result<String, String> {
            let _ = out;
            rest.get(i + 1)
                .cloned()
                .ok_or_else(|| format!("{flag} needs a value"))
        };
        match tok.as_str() {
            "--" => {
                out.passthrough.extend(rest[i + 1..].iter().cloned());
                break;
            }
            "-a" | "--ask" => out.ask = true,
            "-n" | "--dry" => out.dry = true,
            "--no-diff" => out.no_diff = true,
            "--diff-full" => out.diff_full = true,
            "--plain" | "--no-rom" => out.plain = true,
            "-u" | "--update" => out.update_all = true,
            "-H" | "--hostname" => out.host = Some(next(&out, i, tok.as_str())?),
            "-s" | "--specialisation" => out.specialisation = Some(next(&out, i, tok.as_str())?),
            "-U" | "--update-input" => out.update_inputs.push(next(&out, i, tok.as_str())?),
            "--json" | "--pretty" | "--no-pretty" => {
                return Err(format!(
                    "{tok} is not supported (output-format flags replace --print-out-paths)"
                ))
            }
            _ => {
                if let Some(v) = tok.strip_prefix("--hostname=") {
                    out.host = Some(v.to_string());
                    i += 1;
                    continue;
                }
                if let Some(v) = tok.strip_prefix("--specialisation=") {
                    out.specialisation = Some(v.to_string());
                    i += 1;
                    continue;
                }
                if let Some(v) = tok.strip_prefix("--update-input=") {
                    out.update_inputs.push(v.to_string());
                    i += 1;
                    continue;
                }
                if let Some(v) = tok.strip_prefix("--diff=") {
                    match v {
                        "full" => out.diff_full = true,
                        "never" | "no" | "off" => out.no_diff = true,
                        "auto" | "always" => {}
                        other => return Err(format!("unknown --diff value '{other}'")),
                    }
                    i += 1;
                    continue;
                }
                if tok.starts_with('-') {
                    if let Some((k, _)) = tok.split_once('=') {
                        if ONE_VAL_FLAGS.contains(&k) {
                            out.passthrough.push(tok.clone());
                            i += 1;
                            continue;
                        }
                    }
                    if tok.len() > 2 && tok.starts_with("-j") {
                        out.passthrough.push(tok.clone());
                        i += 1;
                        continue;
                    }
                    if ONE_VAL_FLAGS.contains(&tok.as_str()) {
                        let v = next(&out, i, tok.as_str())?;
                        out.passthrough.push(tok.clone());
                        out.passthrough.push(v);
                        i += 2;
                        continue;
                    }
                    if TWO_VAL_FLAGS.contains(&tok.as_str()) {
                        let v1 = next(&out, i, tok.as_str())?;
                        let v2 = rest
                            .get(i + 2)
                            .cloned()
                            .ok_or_else(|| format!("{tok} needs two values"))?;
                        out.passthrough.push(tok.clone());
                        out.passthrough.push(v1);
                        out.passthrough.push(v2);
                        i += 3;
                        continue;
                    }
                    if NO_VAL_FLAGS.contains(&tok.as_str()) {
                        out.passthrough.push(tok.clone());
                        i += 1;
                        continue;
                    }
                    return Err(format!(
                        "unknown option {tok} (pass nix build args after --)"
                    ));
                }
                if cmd == "update" {
                    out.update_inputs.push(tok.clone());
                } else {
                    return Err(format!("unexpected argument '{tok}'"));
                }
            }
        }
        // flags with values consumed the following token(s)
        i += match tok.as_str() {
            "-H" | "--hostname" | "-s" | "--specialisation" | "-U" | "--update-input" => 2,
            _ => 1,
        };
    }
    if let Some(s) = &out.specialisation {
        if s.is_empty() || s.contains('/') || s == ".." || s == "." {
            return Err(format!("invalid specialisation '{s}'"));
        }
    }
    if cmd == "update" && out.update_inputs.is_empty() {
        out.update_all = true;
    }
    Ok(out)
}

fn confirm_ask(prompt: &str) -> bool {
    if !std::io::stdin().is_terminal() {
        eprintln!("{prompt} (stdin is not a terminal; refusing)");
        return false;
    }
    eprint!("{prompt} [y/N] ");
    let _ = std::io::stderr().flush();
    let mut line = String::new();
    if std::io::stdin().read_line(&mut line).is_err() {
        return false;
    }
    matches!(line.trim().to_ascii_lowercase().as_str(), "y" | "yes")
}

fn print_diff(old: &Path, new: &Path, full: bool, p: &Paint) {
    let r = p.reset;
    let code = if let Some(dix) = nix::which("dix") {
        // dix prints its own <<< / >>> headers.
        let mut argv: Vec<String> = vec!["diff".into()];
        if full {
            argv.push("--full".into());
        }
        argv.push(old.to_string_lossy().into_owned());
        argv.push(new.to_string_lossy().into_owned());
        let prog = dix.to_string_lossy().into_owned();
        let refs: Vec<&str> = argv.iter().map(String::as_str).collect();
        nix::run_status(&prog, &refs, Path::new(".")).unwrap_or(2)
    } else {
        eprintln!("{}: dix not found; using nix store diff-closures", pfx());
        println!("{}<<<{} {}", p.bold(), r, old.display());
        println!("{}>>>{} {}", p.bold(), r, new.display());
        let argv = [
            "store".to_string(),
            "diff-closures".to_string(),
            old.to_string_lossy().into_owned(),
            new.to_string_lossy().into_owned(),
        ];
        match nix::run_status(
            "nix",
            &argv.iter().map(String::as_str).collect::<Vec<_>>(),
            Path::new("."),
        ) {
            Ok(c) => c,
            Err(e) => {
                err_line(&e);
                2
            }
        }
    };
    if code != 0 {
        eprintln!("{}: warning: diff failed (exit {code}), continuing", pfx());
    }
}

fn activation_target(built: &Path, spec: Option<&str>) -> Result<PathBuf, String> {
    match spec {
        None => Ok(built.to_path_buf()),
        Some(name) => {
            let t = built.join("specialisation").join(name);
            if t.join("bin/switch-to-configuration").is_file() {
                Ok(t)
            } else {
                Err(format!("specialisation '{name}' not found in built system"))
            }
        }
    }
}

fn activate(elev: &nix::Elevation, toplevel: &Path, mode: &str, cwd: &Path) -> i32 {
    let program = toplevel.join("bin/switch-to-configuration");
    if !program.is_file() {
        err_line(&format!(
            "{} has no bin/switch-to-configuration",
            toplevel.display()
        ));
        return 1;
    }
    match nix::run_elevated(elev, &program, &[mode.to_string()], cwd) {
        Ok(c) => c,
        Err(e) => {
            err_line(&e);
            1
        }
    }
}

fn build_program(parsed: &SysArgs) -> bool {
    // true = rom, false = plain nix
    !parsed.plain && nix::which("rom").is_some()
}

fn run_dry_build(root: &Path, host: &str, parsed: &SysArgs) -> i32 {
    let attr = nix::toplevel_attr(host);
    let (prog, mut argv): (&str, Vec<String>) = if build_program(parsed) {
        (
            "rom",
            vec![
                "build".into(),
                attr.clone(),
                "--".into(),
                "--dry-run".into(),
            ],
        )
    } else {
        (
            "nix",
            vec!["build".into(), attr.clone(), "--dry-run".into()],
        )
    };
    argv.extend(parsed.passthrough.iter().cloned());
    let refs: Vec<&str> = argv.iter().map(String::as_str).collect();
    match nix::run_status(prog, &refs, root) {
        Ok(c) => c,
        Err(e) => {
            err_line(&e);
            1
        }
    }
}

fn build_toplevel(root: &Path, host: &str, parsed: &SysArgs, p: &Paint) -> Result<PathBuf, i32> {
    let attr = nix::toplevel_attr(host);
    println!("{} building {}…", p.wrap(&p.primary, "xin"), host);
    let _ = std::io::stdout().flush();
    let (prog, argv): (&str, Vec<String>) = if build_program(parsed) {
        ("rom", nix::rom_build_args(&attr, &parsed.passthrough))
    } else {
        ("nix", nix::nix_build_args(&attr, &parsed.passthrough))
    };
    match nix::run_capture_stdout(prog, &argv, root) {
        Ok((0, out)) => {
            let text = String::from_utf8_lossy(&out);
            match text.lines().map(str::trim).find(|l| !l.is_empty()) {
                Some(first) => Ok(PathBuf::from(first)),
                None => {
                    err_line("build produced no output path");
                    Err(1)
                }
            }
        }
        Ok((code, _)) => Err(code),
        Err(e) => {
            err_line(&e);
            Err(1)
        }
    }
}

fn activation_blocked(host: &str, hostname: Option<&str>) -> bool {
    matches!(hostname, Some(hn) if hn != host)
}

fn cmd_system(root: &Path, cmd: &str, args: &[String]) -> i32 {
    let p = Paint::new(false);
    match cmd {
        "generations" => return cmd_generations(args, &p),
        "rollback" => return cmd_rollback(args, &p),
        "clean" => return cmd_clean(args, &p),
        _ => {}
    }
    let hosts = repo::discover_hosts(root);
    let parsed = match parse_system_args(cmd, args, &hosts) {
        Ok(v) => v,
        Err(e) => {
            err_line(&e);
            return usage_line_err(&format!("xin {cmd} [host] [options] [-- nix args]"));
        }
    };
    let host = match require_host(&hosts, parsed.host.clone()) {
        Ok(h) => h,
        Err(code) => return code,
    };
    // Activating another host's closure on this machine is never right.
    let hn = repo::hostname();
    if cmd != "build" && !parsed.dry && activation_blocked(&host, hn.as_deref()) {
        err_line(&format!(
            "host '{host}' is not this machine (hostname '{}'); refusing to activate — use xin build {host} to build only",
            hn.as_deref().unwrap_or_default()
        ));
        return 1;
    }
    if let Some((_, dirty)) = nix::git_info(root) {
        if dirty {
            err_line("warning: working tree has uncommitted changes; build may not match HEAD");
        }
    }
    let mode = if cmd == "update" { "switch" } else { cmd };
    if cmd == "build" && parsed.dry {
        return run_dry_build(root, &host, &parsed);
    }
    if parsed.update_all || !parsed.update_inputs.is_empty() {
        if parsed.update_inputs.len() == 1 && is_input_name(&parsed.update_inputs[0]) {
            if let Err(e) = check_input(root, &parsed.update_inputs) {
                err_line(&e);
                return 1;
            }
        }
        let mut argv: Vec<String> = vec!["flake".into(), "update".into()];
        if !parsed.update_inputs.is_empty() {
            argv.extend(parsed.update_inputs.iter().cloned());
        }
        let refs: Vec<&str> = argv.iter().map(String::as_str).collect();
        match nix::run_status("nix", &refs, root) {
            Ok(0) => {}
            Ok(c) => return c,
            Err(e) => {
                err_line(&e);
                return 1;
            }
        }
    }
    let built = match build_toplevel(root, &host, &parsed, &p) {
        Ok(b) => b,
        Err(c) => return c,
    };
    let target = match activation_target(&built, parsed.specialisation.as_deref()) {
        Ok(t) => t,
        Err(e) => {
            err_line(&e);
            return 1;
        }
    };
    if !parsed.no_diff {
        print_diff(
            Path::new("/run/current-system"),
            &target,
            parsed.diff_full,
            &p,
        );
    }
    if cmd == "build" {
        println!("{}✓{} built {}", p.success, p.reset, target.display());
        return 0;
    }
    if parsed.dry {
        println!(
            "{}✓{} dry run: would {mode} {} ({})",
            p.success,
            p.reset,
            host,
            target.display()
        );
        return 0;
    }
    if parsed.ask && !confirm_ask(&format!("activate {host} ({mode})")) {
        err_line("aborted");
        return 1;
    }
    let elev = match nix::prepare_elevation() {
        Ok(e) => e,
        Err(e) => {
            err_line(&e);
            return 1;
        }
    };
    // switch/boot persist via a new profile generation; test must not.
    // Register the base toplevel, not a specialisation subpath.
    if matches!(mode, "switch" | "boot") {
        match nix::set_system_profile(&elev, &built, root) {
            Ok(0) => {}
            Ok(c) => return c,
            Err(e) => {
                err_line(&e);
                return 1;
            }
        }
    }
    activate(&elev, &target, mode, root)
}

fn cmd_generations(args: &[String], p: &Paint) -> i32 {
    let mut json = false;
    for a in args {
        match a.as_str() {
            "--json" => json = true,
            "-h" | "--help" => {
                println!("usage: xin generations [--json]");
                return 0;
            }
            other => return usage_line_err(&format!("xin generations: unknown option {other}")),
        }
    }
    let gens = nix::list_system_generations();
    if json {
        let arr: Vec<serde_json::Value> = gens
            .iter()
            .map(|g| {
                serde_json::json!({
                    "generation": g.number,
                    "date": nix::format_local(g.modified),
                    "nixosVersion": g.nixos_version,
                    "current": g.current,
                    "path": g.target.to_string_lossy(),
                })
            })
            .collect();
        println!(
            "{}",
            serde_json::to_string(&arr).unwrap_or_else(|_| "[]".into())
        );
        return if gens.is_empty() { 1 } else { 0 };
    }
    let width = ui::term_width_fd(libc::STDOUT_FILENO).clamp(20, 80);
    let inner = width.saturating_sub(4);
    let r = p.reset;
    let lines: Vec<String> = if gens.is_empty() {
        vec![format!(
            "{}✗ no generations found under {}{}",
            p.error,
            nix::system_profile_dir().display(),
            r
        )]
    } else {
        gens.iter()
            .map(|g| {
                let marker = if g.current {
                    format!("{}●{} ", p.success, r)
                } else {
                    "  ".to_string()
                };
                let ver = if g.nixos_version.is_empty() {
                    String::new()
                } else {
                    format!(" · {}", g.nixos_version)
                };
                let cur = if g.current { " (current)" } else { "" };
                fit(
                    &format!(
                        "{marker}#{:<}  {}{ver}{cur}",
                        g.number,
                        nix::format_local(g.modified)
                    ),
                    inner,
                    r,
                )
            })
            .collect()
    };
    let out = panel(
        p,
        "GENERATIONS",
        &format!("{} generations", gens.len()),
        &lines,
        width,
    );
    ui::print_guarded(&(out.join("\n") + "\n"), false);
    if gens.is_empty() {
        1
    } else {
        0
    }
}

fn cmd_rollback(args: &[String], p: &Paint) -> i32 {
    let mut to: Option<u64> = None;
    let mut ask = false;
    let mut dry = false;
    let mut no_diff = false;
    let mut diff_full = false;
    let mut spec: Option<String> = None;
    let mut i = 0;
    while i < args.len() {
        let tok = args[i].as_str();
        let take_next = |i: usize, flag: &str| -> Result<String, i32> {
            args.get(i + 1).cloned().ok_or_else(|| {
                err_line(&format!("{flag} needs a value"));
                usage_line_err("xin rollback [--to N] [options]")
            })
        };
        match tok {
            "-h" | "--help" => {
                println!("usage: xin rollback [--to N] [--ask] [--dry] [--no-diff]");
                return 0;
            }
            "-a" | "--ask" => ask = true,
            "-n" | "--dry" => dry = true,
            "--no-diff" => no_diff = true,
            "--diff-full" => diff_full = true,
            "-t" | "--to" => {
                let v = match take_next(i, tok) {
                    Ok(v) => v,
                    Err(c) => return c,
                };
                match v.parse::<u64>() {
                    Ok(n) => {
                        to = Some(n);
                        i += 1;
                    }
                    Err(_) => {
                        err_line(&format!("invalid generation '{v}'"));
                        return 2;
                    }
                }
            }
            "-s" | "--specialisation" => {
                let v = match take_next(i, tok) {
                    Ok(v) => v,
                    Err(c) => return c,
                };
                spec = Some(v);
                i += 1;
            }
            _ => {
                if let Some(v) = tok.strip_prefix("--to=") {
                    match v.parse::<u64>() {
                        Ok(n) => to = Some(n),
                        Err(_) => {
                            err_line(&format!("invalid generation '{v}'"));
                            return 2;
                        }
                    }
                } else if let Some(v) = tok.strip_prefix("--specialisation=") {
                    spec = Some(v.to_string());
                } else {
                    err_line(&format!("xin rollback: unknown option {tok}"));
                    return usage_line_err("xin rollback [--to N] [options]");
                }
            }
        }
        i += 1;
    }
    let gens = nix::list_system_generations();
    if gens.is_empty() {
        err_line("no system generations found");
        return 1;
    }
    let current = gens.iter().find(|g| g.current);
    let target = match to {
        Some(n) => gens.iter().find(|g| g.number == n),
        None => match current {
            Some(cur) => gens
                .iter()
                .filter(|g| g.number < cur.number)
                .max_by_key(|g| g.number),
            None => gens.iter().max_by_key(|g| g.number),
        },
    };
    let Some(target) = target else {
        err_line("no previous generation to roll back to");
        return 1;
    };
    let target_path = match activation_target(&target.target, spec.as_deref()) {
        Ok(t) => t,
        Err(e) => {
            err_line(&e);
            return 1;
        }
    };
    if !no_diff {
        let old = current
            .map(|c| c.target.clone())
            .unwrap_or_else(|| PathBuf::from("/run/current-system"));
        print_diff(&old, &target_path, diff_full, p);
    }
    if dry {
        println!(
            "{}✓{} dry run: would roll back to generation {} ({})",
            p.success,
            p.reset,
            target.number,
            target_path.display()
        );
        return 0;
    }
    if ask && !confirm_ask(&format!("roll back to generation {}?", target.number)) {
        err_line("aborted");
        return 1;
    }
    let elev = match nix::prepare_elevation() {
        Ok(e) => e,
        Err(e) => {
            err_line(&e);
            return 1;
        }
    };
    match nix::switch_system_generation(&elev, target.number, Path::new(".")) {
        Ok(0) => {}
        Ok(c) => return c,
        Err(e) => {
            err_line(&e);
            return 1;
        }
    }
    activate(&elev, &target_path, "switch", Path::new("."))
}

fn cmd_clean(args: &[String], p: &Paint) -> i32 {
    let mut keep: usize = 5;
    let mut keep_since: Option<u64> = None;
    let mut dry = false;
    let mut ask = false;
    let mut i = 0;
    while i < args.len() {
        let tok = args[i].as_str();
        match tok {
            "-h" | "--help" => {
                println!("usage: xin clean [--keep N] [--keep-since DUR] [--dry] [--ask]");
                return 0;
            }
            "-n" | "--dry" => dry = true,
            "-a" | "--ask" => ask = true,
            "--keep" => {
                let Some(v) = args.get(i + 1) else {
                    return usage_line_err("xin clean --keep needs a value");
                };
                match v.parse::<usize>() {
                    Ok(n) => keep = n,
                    Err(_) => {
                        err_line(&format!("invalid --keep value '{v}'"));
                        return 2;
                    }
                }
                i += 1;
            }
            "--keep-since" => {
                let Some(v) = args.get(i + 1) else {
                    return usage_line_err("xin clean --keep-since needs a value");
                };
                match nix::parse_duration(v) {
                    Ok(d) => keep_since = Some(d),
                    Err(e) => {
                        err_line(&e);
                        return 2;
                    }
                }
                i += 1;
            }
            _ => {
                if let Some(v) = tok.strip_prefix("--keep=") {
                    match v.parse::<usize>() {
                        Ok(n) => keep = n,
                        Err(_) => {
                            err_line(&format!("invalid --keep value '{v}'"));
                            return 2;
                        }
                    }
                } else if let Some(v) = tok.strip_prefix("--keep-since=") {
                    match nix::parse_duration(v) {
                        Ok(d) => keep_since = Some(d),
                        Err(e) => {
                            err_line(&e);
                            return 2;
                        }
                    }
                } else {
                    return usage_line_err(&format!("xin clean: unknown option {tok}"));
                }
            }
        }
        i += 1;
    }
    let profiles = nix::discover_clean_profiles();
    let now = nix::epoch_secs(std::time::SystemTime::now());
    let mut plans: Vec<(nix::CleanProfile, Vec<nix::Generation>)> = Vec::new();
    let mut total = 0usize;
    for prof in profiles {
        let del = nix::plan_deletions(&prof.generations, keep, keep_since, now);
        total += del.len();
        plans.push((prof, del));
    }
    let width = ui::term_width_fd(libc::STDOUT_FILENO).clamp(20, 80);
    let inner = width.saturating_sub(4);
    let r = p.reset;
    let mut lines: Vec<String> = Vec::new();
    for (prof, del) in &plans {
        lines.push(format!(
            "{}{}/{} ({} generations){}",
            p.bold(),
            prof.dir.display(),
            prof.base,
            prof.generations.len(),
            r
        ));
        let mut desc: Vec<&nix::Generation> = prof.generations.iter().collect();
        desc.sort_by_key(|g| std::cmp::Reverse(g.number));
        for g in desc {
            let marked = del.iter().any(|d| d.number == g.number);
            let tag = if marked { "DEL" } else { "OK " };
            lines.push(fit(
                &format!(
                    "  {tag} #{}  {}  {}",
                    g.number,
                    nix::format_local(g.modified),
                    g.target.display()
                ),
                inner,
                r,
            ));
        }
        lines.push(String::new());
    }
    if lines.last() == Some(&String::new()) {
        lines.pop();
    }
    if plans.is_empty() {
        lines.push(format!("{}no profiles found to clean{}", p.faint, r));
    }
    let out = panel(
        p,
        "CLEAN",
        &format!("keep {keep} · delete {total}"),
        &lines,
        width,
    );
    ui::print_guarded(&(out.join("\n") + "\n"), false);
    if dry {
        println!("{}✓{} dry run: nothing deleted", p.success, r);
        return 0;
    }
    if total > 0 && ask && !confirm_ask(&format!("delete {total} generation(s)")) {
        err_line("aborted");
        return 1;
    }
    let needs_elev = plans
        .iter()
        .any(|(prof, del)| !del.is_empty() && prof.dir.starts_with("/nix/var/nix/profiles"));
    let elev = if needs_elev {
        match nix::prepare_elevation() {
            Ok(e) => e,
            Err(e) => {
                err_line(&e);
                return 1;
            }
        }
    } else {
        nix::Elevation::Root
    };
    for (prof, del) in &plans {
        // Re-check currency at deletion time: a switch in the meantime
        // must not lose its generation.
        let paths: Vec<PathBuf> = del
            .iter()
            .filter(|g| !nix::is_current_now(&prof.dir, &prof.base, g))
            .map(|g| g.link.clone())
            .collect();
        if paths.is_empty() {
            continue;
        }
        if prof.dir.starts_with("/nix/var/nix/profiles") {
            match nix::remove_files_elevated(&elev, &paths) {
                Ok(0) => {}
                Ok(c) => {
                    err_line(&format!("removing {} failed (exit {c})", prof.base));
                    return c;
                }
                Err(e) => {
                    err_line(&e);
                    return 1;
                }
            }
        } else {
            for path in &paths {
                if let Err(e) = std::fs::remove_file(path) {
                    err_line(&format!("cannot remove {}: {e}", path.display()));
                    return 1;
                }
            }
        }
    }
    println!("{} collecting garbage…", p.wrap(&p.primary, "xin"));
    let _ = std::io::stdout().flush();
    match nix::run_status("nix-collect-garbage", &[], Path::new(".")) {
        Ok(0) => {
            println!("{}✓{} clean complete", p.success, r);
            0
        }
        Ok(c) => c,
        Err(e) => {
            err_line(&e);
            1
        }
    }
}

fn cmd_fmt(root: &Path, args: &[String], p: &Paint) -> i32 {
    let mut argv: Vec<String> = vec!["fmt".into()];
    argv.extend(args.iter().cloned());
    let refs: Vec<&str> = argv.iter().map(String::as_str).collect();
    match nix::run_status("nix", &refs, root) {
        Ok(0) => {
            println!("{}✓{} format complete", p.success, p.reset);
            0
        }
        Ok(code) => code,
        Err(e) => {
            err_line(&e);
            1
        }
    }
}

fn is_input_name(arg: &str) -> bool {
    !arg.starts_with('-') && !arg.starts_with('.') && !arg.contains(['#', ':', '/'])
}

fn nearest<'a>(word: &str, options: &'a [String]) -> Option<&'a str> {
    let mut best: Option<(&str, usize)> = None;
    for o in options {
        let d = levenshtein(word, o);
        if best.is_none_or(|(_, bd)| d < bd) {
            best = Some((o, d));
        }
    }
    match best {
        Some((name, d)) if d <= 3 => Some(name),
        _ => None,
    }
}

fn check_input(root: &Path, rest: &[String]) -> Result<(), String> {
    let [input] = rest else { return Ok(()) };
    if !is_input_name(input) {
        return Ok(());
    }
    let mut known = nix::flake_inputs(root);
    if known.is_empty() || known.iter().any(|k| k == input) {
        return Ok(());
    }
    known.sort();
    let hint = nearest(input, &known)
        .map(|n| format!(" — did you mean '{n}'?"))
        .unwrap_or_default();
    Err(format!(
        "unknown flake input '{input}'{hint} (valid: {})",
        known.join(", ")
    ))
}

fn pkg_ref(pkg: &str) -> String {
    if pkg.contains('#') || pkg.contains(':') || pkg.starts_with('.') || pkg.starts_with('/') {
        pkg.to_string()
    } else {
        format!("nixpkgs#{pkg}")
    }
}

fn cmd_run(root: Option<&Path>, args: &[String]) -> i32 {
    let Some(pkg) = args.first() else {
        return usage_line_err("xin run <pkg> [args]");
    };
    let mut argv = vec!["run".to_string()];
    argv.extend(nix::inputs_from_args(root));
    argv.push(pkg_ref(pkg));
    argv.push("--".into());
    argv.extend(args[1..].iter().cloned());
    exec_or_err("nix", argv, root.unwrap_or(Path::new(".")))
}

fn cmd_shell_cmd(root: Option<&Path>, args: &[String]) -> i32 {
    if args.is_empty() {
        return usage_line_err("xin shell <pkg>...");
    }
    let mut argv = vec!["shell".to_string()];
    argv.extend(nix::inputs_from_args(root));
    argv.extend(args.iter().map(|a| pkg_ref(a)));
    exec_or_err("nix", argv, root.unwrap_or(Path::new(".")))
}

/// Repo root if one is declared/resolvable, else None (bare `nix`
/// semantics). An explicit --repo or a stale declaration still errors.
fn resolve_optional(explicit: Option<&Path>) -> Result<Option<PathBuf>, i32> {
    match repo::resolve_repo(explicit) {
        Ok(r) => Ok(Some(r.root)),
        Err(e) => {
            if explicit.is_some()
                || repo::load_saved_repo().is_some()
                || repo::load_system_repo().is_some()
            {
                err_line(&e);
                Err(1)
            } else {
                Ok(None)
            }
        }
    }
}

fn cmd_dir(root: &Path, p: &Paint) -> i32 {
    println!("{} entering {}…", p.wrap(&p.primary, "xin"), root.display());
    let _ = std::io::stdout().flush();
    let shell = std::env::var("SHELL")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "sh".into());
    exec_or_err(&shell, Vec::new(), root)
}

/// Extra completable words per subcommand (flags and value enums).
fn completion_words(cmd: &str) -> &'static str {
    match cmd {
        "build" | "boot" | "switch" | "test" | "update" => {
            "-a --ask -n --dry --no-diff --diff-full --plain --no-rom -H --hostname \
             -s --specialisation -U --update-input -u --update -j --max-jobs --cores \
             --builders --option --override-input -I --include --impure -L \
             --print-build-logs -t --show-trace --refresh --offline --no-net \
             --fallback -k --keep-going -K --keep-failed --repair \
             --accept-flake-config --use-substitutes -Q --no-build-output -h --help"
        }
        "generations" | "hosts" => "--json -h --help",
        "search" => "--json -j --limit --refresh -h --help",
        "rollback" => {
            "-a --ask -n --dry --no-diff --diff-full -t --to -s --specialisation -h --help"
        }
        "clean" => "--keep --keep-since -n --dry -a --ask -h --help",
        "check" => "-a --all -h --help",
        "repo" => "show path set unset -h --help",
        "completion" => "bash zsh fish -h --help",
        _ => "-h --help",
    }
}

fn completion_bash() -> String {
    let cmds: Vec<&str> = SPECS.iter().map(|s| s.name).collect();
    let mut out = String::from(
        "# bash completion for xin (generated by `xin completion bash`)\n\
         _xin() {\n    \
         local cur words\n    \
         COMPREPLY=()\n    \
         cur=\"${COMP_WORDS[COMP_CWORD]}\"\n    \
         if [[ $COMP_CWORD -eq 1 ]]; then\n        \
         COMPREPLY=( $(compgen -W \"",
    );
    out.push_str(&cmds.join(" "));
    out.push_str(" --help --version -h -V --repo\" -- \"$cur\") )\n        return\n    fi\n    case \"${COMP_WORDS[1]}\" in\n");
    for s in SPECS {
        out.push_str(&format!(
            "        {}) words=\"{}\" ;;\n",
            s.name,
            completion_words(s.name)
        ));
    }
    out.push_str("        *) words=\"\" ;;\n    esac\n    COMPREPLY=( $(compgen -W \"$words\" -- \"$cur\") )\n}\ncomplete -F _xin xin\n");
    out
}

fn completion_zsh() -> String {
    let mut out = String::from("#compdef xin\n_xin() {\n    local -a _cmds=(\n");
    for s in SPECS {
        out.push_str(&format!(
            "        '{}:{}'\n",
            s.name,
            s.desc.replace('\'', "")
        ));
    }
    out.push_str("    )\n    _arguments '1:command:->cmds' '*::arg:->args'\n    case $state in\n    cmds) _describe 'command' _cmds ;;\n    args)\n        case $words[1] in\n");
    for s in SPECS {
        out.push_str(&format!(
            "            {}) compadd -- {} ;;\n",
            s.name,
            completion_words(s.name)
        ));
    }
    out.push_str("        esac\n        ;;\n    esac\n}\n_xin \"$@\"\n");
    out
}

fn completion_fish() -> String {
    let cmds: Vec<&str> = SPECS.iter().map(|s| s.name).collect();
    let mut out = String::from("# fish completion for xin (generated by `xin completion fish`)\n");
    out.push_str(&format!(
        "complete -c xin -f -n '__fish_use_subcommand' -a '{} --help --version -h -V --repo'\n",
        cmds.join(" ")
    ));
    for s in SPECS {
        out.push_str(&format!(
            "complete -c xin -n '__fish_seen_subcommand_from {}' -a '{}'\n",
            s.name,
            completion_words(s.name)
        ));
    }
    out
}

fn cmd_completion(args: &[String]) -> i32 {
    let script: Option<String> = match args {
        [shell] if shell == "bash" => Some(completion_bash()),
        [shell] if shell == "zsh" => Some(completion_zsh()),
        [shell] if shell == "fish" => Some(completion_fish()),
        [h] if h == "-h" || h == "--help" => {
            println!("usage: xin completion <bash|zsh|fish>");
            return 0;
        }
        _ => None,
    };
    match script {
        Some(s) => {
            print!("{s}");
            let _ = std::io::stdout().flush();
            0
        }
        None => usage_line_err("xin completion <bash|zsh|fish>"),
    }
}

fn run() -> i32 {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut explicit: Option<PathBuf> = None;
    let mut idx = 0;
    while idx < args.len() {
        if args[idx] == "--repo" {
            let Some(v) = args.get(idx + 1) else {
                err_line("--repo needs a path");
                return 2;
            };
            explicit = Some(PathBuf::from(v));
            idx += 2;
        } else if let Some(v) = args[idx].strip_prefix("--repo=") {
            explicit = Some(PathBuf::from(v));
            idx += 1;
        } else {
            break;
        }
    }
    let rest = &args[idx..];
    let p = Paint::new(false);
    let Some(cmd) = rest.first() else {
        return cmd_status(explicit.as_deref());
    };
    if cmd == "--json" {
        return if rest.len() == 1 {
            cmd_status_json(explicit.as_deref())
        } else {
            usage_line_err("xin --json")
        };
    }
    let cargs: Vec<String> = rest[1..].to_vec();
    match cmd.as_str() {
        "--help" | "-h" | "help" => match cargs.first().and_then(|c| spec_by_name(c)) {
            Some(spec) => {
                println!("usage: xin {}\n\n{}", spec.usage, spec.desc);
                0
            }
            None => usage(false),
        },
        "--version" | "-V" | "version" => {
            println!("xin {}", env!("CARGO_PKG_VERSION"));
            0
        }
        "completion" => cmd_completion(&cargs),
        "build" | "boot" | "switch" | "test" | "update" => {
            match resolve_or_err(explicit.as_deref()) {
                Ok(root) => cmd_system(&root, cmd, &cargs),
                Err(code) => code,
            }
        }
        // generations/rollback/clean act on this machine's profiles and
        // must work without a declared repo (e.g. xin clean as root).
        "generations" | "rollback" | "clean" => cmd_system(Path::new("."), cmd, &cargs),
        "check" => match resolve_or_err(explicit.as_deref()) {
            Ok(root) => cmd_check(&root, &cargs, &p),
            Err(code) => code,
        },
        "fmt" => match resolve_or_err(explicit.as_deref()) {
            Ok(root) => cmd_fmt(&root, &cargs, &p),
            Err(code) => code,
        },
        "dir" => {
            if !cargs.is_empty() {
                return usage_line_err("xin dir");
            }
            match resolve_or_err(explicit.as_deref()) {
                Ok(root) => cmd_dir(&root, &p),
                Err(code) => code,
            }
        }
        "search" => match resolve_optional(explicit.as_deref()) {
            Ok(root) => search::cmd(root.as_deref(), &cargs, &p),
            Err(code) => code,
        },
        "run" => match resolve_optional(explicit.as_deref()) {
            Ok(root) => cmd_run(root.as_deref(), &cargs),
            Err(code) => code,
        },
        "shell" => match resolve_optional(explicit.as_deref()) {
            Ok(root) => cmd_shell_cmd(root.as_deref(), &cargs),
            Err(code) => code,
        },
        "repo" => cmd_repo(explicit.as_deref(), &cargs, &p),
        "hosts" => match resolve_or_err(explicit.as_deref()) {
            Ok(root) => cmd_hosts(&root, &cargs, &p),
            Err(code) => code,
        },
        "doctor" => {
            if !cargs.is_empty() {
                return usage_line_err("xin doctor");
            }
            cmd_doctor(explicit.as_deref(), &p)
        }
        other => {
            let hint = did_you_mean(other)
                .map(|s| format!(" — did you mean '{s}'?"))
                .unwrap_or_default();
            err_line(&format!("unknown command '{other}'{hint}"));
            usage(true)
        }
    }
}

fn main() {
    std::process::exit(run());
}

#[cfg(test)]
mod tests {
    use super::*;
    use ui::visible_width;

    #[test]
    fn specs_are_unique_and_grouped() {
        let mut names: Vec<&str> = SPECS.iter().map(|s| s.name).collect();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), SPECS.len());
        for s in SPECS {
            assert!(
                GROUPS.contains(&s.group),
                "{}: bad group {}",
                s.name,
                s.group
            );
            assert!(!s.usage.is_empty() && !s.desc.is_empty(), "{}", s.name);
        }
        assert!(spec_by_name("switch").is_some());
        assert_eq!(spec_by_name("repo").map(|s| s.group), Some("REPO"));
        assert!(spec_by_name("nope").is_none());
    }

    #[test]
    fn did_you_mean_suggests_close_matches() {
        assert_eq!(did_you_mean("swtich"), Some("switch"));
        assert_eq!(did_you_mean("hostz"), Some("hosts"));
        assert_eq!(did_you_mean("xyz"), None);
    }

    #[test]
    fn pkg_ref_heuristic() {
        assert_eq!(pkg_ref("firefox"), "nixpkgs#firefox");
        assert_eq!(pkg_ref("nixpkgs#firefox"), "nixpkgs#firefox");
        assert_eq!(pkg_ref("./flake.nix#x"), "./flake.nix#x");
        assert_eq!(pkg_ref("github:a/b"), "github:a/b");
        assert_eq!(pkg_ref("/abs/path"), "/abs/path");
    }

    #[test]
    fn activation_blocked_only_on_known_mismatch() {
        assert!(activation_blocked("sandbox", Some("desktop")));
        assert!(!activation_blocked("desktop", Some("desktop")));
        assert!(!activation_blocked("desktop", None));
    }

    #[test]
    fn completions_cover_every_command() {
        for script in [completion_bash(), completion_zsh(), completion_fish()] {
            for s in SPECS {
                assert!(script.contains(s.name), "{script} missing {}", s.name);
            }
        }
        assert!(completion_bash().contains("complete -F _xin xin"));
        assert!(completion_zsh().starts_with("#compdef xin"));
        assert!(completion_fish().contains("complete -c xin"));
    }

    #[test]
    fn host_sugar_only_for_bare_known_host() {
        let hosts = vec!["desktop".to_string(), "sandbox".to_string()];
        let (h, rest) = host_sugar(&["sandbox".into(), "--foo".into()], &hosts).unwrap();
        assert_eq!(h, "sandbox");
        assert_eq!(rest, vec!["--foo"]);
        assert!(host_sugar(&["-H".into(), "sandbox".into()], &hosts).is_none());
        assert!(host_sugar(&["typo".into()], &hosts).is_none());
        assert!(host_sugar(&["sandbox".into(), "-H".into(), "desktop".into()], &hosts).is_none());
        assert!(host_sugar(&[], &hosts).is_none());
    }

    #[test]
    fn check_input_rejects_typos_with_suggestion() {
        let root = std::env::temp_dir().join(format!("xin-test-{}-input", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(
            root.join("flake.lock"),
            r#"{"nodes":{"root":{"inputs":{"scripts":"scripts","sonora":"sonora"}}}}"#,
        )
        .unwrap();
        assert!(check_input(&root, &["scripts".to_string()]).is_ok());
        assert!(check_input(&root, &["--ask".to_string()]).is_ok());
        assert!(check_input(&root, &["./x".to_string()]).is_ok());
        assert!(check_input(&root, &[]).is_ok());
        let err = check_input(&root, &["strdit".to_string()]).unwrap_err();
        assert!(err.contains("strdit") && err.contains("sonora"), "{err}");
        let err = check_input(&root, &["scirpts".to_string()]).unwrap_err();
        assert!(err.contains("did you mean 'scripts'"), "{err}");
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn help_lines_fit_panel_width_and_contain_commands() {
        let p = Paint::plain();
        for w in [40usize, 80] {
            let lines = help_lines(&p, false, w);
            for l in &lines {
                assert!(visible_width(l) <= w, "w={w}: {l:?}");
            }
            let joined = lines.join("\n");
            assert!(joined.contains("USAGE"), "{w}");
            assert!(joined.contains("switch"), "{w}");
            assert!(joined.contains("hosts"), "{w}");
            assert!(joined.contains("examples:"), "{w}");
        }
        let err_lines = help_lines(&p, true, 80);
        assert!(err_lines[0].contains("USAGE"), "{:?}", err_lines[0]);
    }

    #[test]
    fn choose_declared_accepts_candidate_and_subdir() {
        let root = std::env::temp_dir().join(format!("xin-test-{}-choose", std::process::id()));
        std::fs::create_dir_all(root.join("hosts/desktop")).unwrap();
        std::fs::write(root.join("flake.nix"), "").unwrap();
        assert_eq!(choose_declared("", Some(&root)).unwrap(), root);
        assert_eq!(choose_declared("  \n", Some(&root)).unwrap(), root);
        let sub = root.join("hosts/desktop");
        assert_eq!(choose_declared(&sub.to_string_lossy(), None).unwrap(), root);
        assert!(choose_declared("", None).is_err());
        assert!(choose_declared("/definitely/not/a/flake", None).is_err());
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn parse_system_args_hosts_flags_and_passthrough() {
        let hosts = vec!["desktop".to_string(), "sandbox".to_string()];
        // host sugar + own flags + nix flags + `--` tail
        let args: Vec<String> = [
            "sandbox",
            "--ask",
            "-n",
            "--impure",
            "-j",
            "8",
            "--option",
            "k",
            "v",
            "--",
            "--offline",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let p = parse_system_args("switch", &args, &hosts).unwrap();
        assert_eq!(p.host.as_deref(), Some("sandbox"));
        assert!(p.ask && p.dry);
        assert_eq!(
            p.passthrough,
            vec!["--impure", "-j", "8", "--option", "k", "v", "--offline"]
        );
        // -H / --hostname= forms
        let args: Vec<String> = ["-H", "desktop"].iter().map(|s| s.to_string()).collect();
        assert_eq!(
            parse_system_args("build", &args, &hosts)
                .unwrap()
                .host
                .as_deref(),
            Some("desktop")
        );
        let args: Vec<String> = ["--hostname=sandbox"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(
            parse_system_args("build", &args, &hosts)
                .unwrap()
                .host
                .as_deref(),
            Some("sandbox")
        );
        // unknown flags are rejected, directing to `--`
        let args: Vec<String> = ["--bogus"].iter().map(|s| s.to_string()).collect();
        let e = parse_system_args("switch", &args, &hosts).unwrap_err();
        assert!(e.contains("--bogus") && e.contains("--"), "{e}");
        // output-format flags rejected like nh (they eat --print-out-paths)
        let args: Vec<String> = ["--json"].iter().map(|s| s.to_string()).collect();
        assert!(parse_system_args("build", &args, &hosts).is_err());
        // bare positionals rejected outside update
        let args: Vec<String> = ["nope"].iter().map(|s| s.to_string()).collect();
        assert!(parse_system_args("build", &args, &hosts).is_err());
    }

    #[test]
    fn parse_system_args_update_inputs() {
        let hosts = vec!["desktop".to_string()];
        // bare input, no inputs (=> update all), and -U form
        let args: Vec<String> = ["nixpkgs"].iter().map(|s| s.to_string()).collect();
        let p = parse_system_args("update", &args, &hosts).unwrap();
        assert_eq!(p.update_inputs, vec!["nixpkgs"]);
        assert!(!p.update_all);
        let p = parse_system_args("update", &[], &hosts).unwrap();
        assert!(p.update_all && p.update_inputs.is_empty());
        let args: Vec<String> = ["-U", "sonora"].iter().map(|s| s.to_string()).collect();
        let p = parse_system_args("update", &args, &hosts).unwrap();
        assert_eq!(p.update_inputs, vec!["sonora"]);
        // host sugar still strips a leading host before inputs
        let args: Vec<String> = ["desktop", "nixpkgs"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let p = parse_system_args("update", &args, &hosts).unwrap();
        assert_eq!(p.host.as_deref(), Some("desktop"));
        assert_eq!(p.update_inputs, vec!["nixpkgs"]);
    }

    #[test]
    fn status_lines_without_repo_still_render() {
        let p = Paint::plain();
        let res: Result<repo::ResolvedRepo, String> = Err("no flake here".into());
        for w in [40usize, 80] {
            let lines = status_lines(&p, &res, w);
            for l in &lines {
                assert!(visible_width(l) <= w, "w={w}: {l:?}");
            }
            let joined = lines.join("\n");
            assert!(
                joined.contains("REPO") && joined.contains("COMMANDS"),
                "{w}"
            );
        }
    }
}
