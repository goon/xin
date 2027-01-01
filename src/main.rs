mod cli;
mod flake;
mod nix;
mod search;
mod ui;

use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;

use clap::{CommandFactory, Parser};
use ui::{fit, panel, section, Paint};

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

/// `XIN_DIRTY_WARNING` gate: on unless explicitly set to a falsy
/// value (`0`/`false`/`no`/`off`, as with NH's boolean env vars).
fn dirty_warning_on(v: Option<&str>) -> bool {
    !matches!(v, Some("0" | "false" | "no" | "off"))
}

fn resolve_or_err(explicit: Option<&Path>) -> Result<PathBuf, i32> {
    flake::resolve_flake(explicit).map(|r| r.root).map_err(|e| {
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
        None => flake::hostname()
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
    root_res: &Result<flake::ResolvedFlake, String>,
    width: usize,
) -> Vec<String> {
    let r = p.reset;
    let mut panels: Vec<Vec<String>> = Vec::new();

    let flake_lines: Vec<String> = match root_res {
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
                "{}hint{} specify it with --flake <path> or XIN_FLAKE, or run inside a flake",
                p.faint, r
            ),
        ],
    };
    panels.push(panel(p, "01 · FLAKE", "", &flake_lines, width));

    if let Ok(resolved) = root_res {
        let root = &resolved.root;
        let hosts = flake::discover_hosts(root);
        let host_lines: Vec<String> = if hosts.is_empty() {
            vec![format!(
                "{}✗ no nixosConfigurations found in flake at {}{}",
                p.error,
                root.display(),
                r
            )]
        } else {
            match flake::hostname() {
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
        ("flake", "--help"),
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
    for l in p.header().split('\n') {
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
    let resolved = flake::resolve_flake(explicit);
    let (flake_v, hosts, git_v, error_v, code) = match &resolved {
        Ok(r) => (
            serde_json::json!({"root": r.root.to_string_lossy(), "source": r.source.label()}),
            flake::discover_hosts(&r.root),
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
        "flake": flake_v,
        "error": error_v,
        "hostname": flake::hostname(),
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
    let res = flake::resolve_flake(explicit);
    let code = if res.is_err() { 1 } else { 0 };
    let lines = status_lines(&p, &res, width);
    ui::print_guarded(&(lines.join("\n") + "\n"), false);
    code
}

fn cmd_hosts(root: &Path, json: bool, p: &Paint) -> i32 {
    let hosts = flake::discover_hosts(root);
    if json {
        println!(
            "{}",
            serde_json::to_string(&hosts).unwrap_or_else(|_| "[]".into())
        );
        return 0;
    }
    let width = ui::term_width_fd(libc::STDOUT_FILENO).clamp(20, 80);
    let current = flake::hostname();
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
    let out = section(p, "HOSTS", &format!("{} hosts", hosts.len()), &lines, width);
    ui::print_guarded(&(out.join("\n") + "\n"), false);
    if hosts.is_empty() {
        1
    } else {
        0
    }
}
fn cmd_flake(explicit: Option<&Path>, action: cli::FlakeAction, p: &Paint) -> i32 {
    let r = p.reset;
    match action {
        cli::FlakeAction::Show => {
            let resolved = flake::resolve_flake(explicit);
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
            lines.push(format!(
                "{}specify:{} --flake <path> or XIN_FLAKE env",
                p.faint, r
            ));
            let width = ui::term_width_fd(libc::STDOUT_FILENO).clamp(20, 80);
            let out = section(p, "FLAKE", &right, &lines, width);
            ui::print_guarded(&(out.join("\n") + "\n"), false);
            if resolved.is_err() {
                1
            } else {
                0
            }
        }
        cli::FlakeAction::Path => match flake::resolve_flake(explicit) {
            Ok(res) => {
                println!("{}", res.root.display());
                0
            }
            Err(e) => {
                err_line(&e);
                1
            }
        },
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
    let resolved = flake::resolve_flake(explicit);
    let mut failures = 0usize;
    match &resolved {
        Ok(resolved) => {
            let root = &resolved.root;
            rows.push((
                0,
                "flake",
                format!("{} ({})", root.display(), resolved.source.label()),
            ));
            let hosts = flake::discover_hosts(root);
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
            rows.push((2, "flake", e.clone()));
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
    let out = section(p, "DOCTOR", &right, &lines, width);
    ui::print_guarded(&(out.join("\n") + "\n"), false);
    if failures > 0 {
        err_line(&format!("doctor found {failures} issue(s)"));
        1
    } else {
        0
    }
}
fn cmd_check(root: &Path, cmd: &cli::CheckCmd, p: &Paint) -> i32 {
    let all = cmd.all;
    println!(
        "{} checking flake in {}…",
        p.wrap(&p.primary, "xin"),
        root.display()
    );
    let _ = std::io::stdout().flush();
    let mut argv: Vec<String> = vec!["flake".into(), "check".into()];
    argv.extend(cmd.args.iter().cloned());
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
        let hosts = flake::discover_hosts(root);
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

fn exec_or_err(program: &str, args: Vec<String>, cwd: &Path) -> i32 {
    let e = nix::exec(program, &args, cwd);
    err_line(&e);
    1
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

fn build_program(flags: &cli::SysFlags) -> bool {
    // true = rom, false = plain nix
    !flags.plain && nix::which("rom").is_some()
}

fn run_dry_build(root: &Path, host: &str, flags: &cli::SysFlags) -> i32 {
    let attr = nix::toplevel_attr(host);
    let mut extra = vec!["--dry-run".to_string()];
    extra.extend(flags.nix_args.iter().cloned());
    let (prog, argv): (&str, Vec<String>) = if build_program(flags) {
        ("rom", nix::rom_build_args(&attr, &extra))
    } else {
        ("nix", nix::nix_build_args(&attr, &extra))
    };
    let refs: Vec<&str> = argv.iter().map(String::as_str).collect();
    match nix::run_status(prog, &refs, root) {
        Ok(c) => c,
        Err(e) => {
            err_line(&e);
            1
        }
    }
}

fn build_toplevel(
    root: &Path,
    host: &str,
    flags: &cli::SysFlags,
    p: &Paint,
) -> Result<PathBuf, i32> {
    let attr = nix::toplevel_attr(host);
    println!("{} building {}…", p.wrap(&p.primary, "xin"), host);
    let _ = std::io::stdout().flush();
    let (prog, argv): (&str, Vec<String>) = if build_program(flags) {
        ("rom", nix::rom_build_args(&attr, &flags.nix_args))
    } else {
        ("nix", nix::nix_build_args(&attr, &flags.nix_args))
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

fn cmd_system(
    root: &Path,
    cmd: &str,
    host_pos: Option<&str>,
    targets: &[String],
    flags: &cli::SysFlags,
) -> i32 {
    let p = Paint::new(false);
    let hosts = flake::discover_hosts(root);
    let mut inputs: Vec<String> = Vec::new();
    let requested_host = if cmd == "update" {
        let mut bare: Vec<String> = targets.to_vec();
        let pos_host = if flags.hostname.is_none() {
            match bare.first() {
                Some(first) if hosts.contains(first) => Some(bare.remove(0)),
                _ => None,
            }
        } else {
            None
        };
        inputs.extend(bare);
        inputs.extend(flags.update_input.iter().cloned());
        flags.hostname.clone().or(pos_host)
    } else {
        inputs.extend(flags.update_input.iter().cloned());
        flags
            .hostname
            .clone()
            .or_else(|| host_pos.map(str::to_string))
    };
    if let Some(s) = &flags.specialisation {
        if s.is_empty() || s.contains('/') || s == ".." || s == "." {
            err_line(&format!("invalid specialisation '{s}'"));
            return 2;
        }
    }
    if let Some(tok) = flags
        .nix_args
        .iter()
        .find(|a| matches!(a.as_str(), "--json" | "--pretty" | "--no-pretty"))
    {
        err_line(&format!(
            "{tok} is not supported (output-format flags replace --print-out-paths)"
        ));
        return 2;
    }
    let host = match require_host(&hosts, requested_host) {
        Ok(h) => h,
        Err(code) => return code,
    };
    // Activating another host's closure on this machine is never right.
    let hn = flake::hostname();
    if cmd != "build" && !flags.dry && activation_blocked(&host, hn.as_deref()) {
        err_line(&format!(
            "host '{host}' is not this machine (hostname '{}'); refusing to activate — use xin build {host} to build only",
            hn.as_deref().unwrap_or_default()
        ));
        return 1;
    }
    if let Some((_, dirty)) = nix::git_info(root) {
        if dirty && dirty_warning_on(std::env::var("XIN_DIRTY_WARNING").ok().as_deref()) {
            err_line("warning: working tree has uncommitted changes; build may not match HEAD");
        }
    }
    let mode = if cmd == "update" { "switch" } else { cmd };
    if cmd == "build" && flags.dry {
        return run_dry_build(root, &host, flags);
    }
    let update_all = flags.update || (cmd == "update" && inputs.is_empty());
    if update_all || !inputs.is_empty() {
        if let Err(e) = validate_update_inputs(root, &inputs) {
            err_line(&e);
            return 1;
        }
        let mut argv: Vec<String> = vec!["flake".into(), "update".into()];
        if !inputs.is_empty() {
            argv.extend(inputs.iter().cloned());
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
    let built = match build_toplevel(root, &host, flags, &p) {
        Ok(b) => b,
        Err(c) => return c,
    };
    let target = match activation_target(&built, flags.specialisation.as_deref()) {
        Ok(t) => t,
        Err(e) => {
            err_line(&e);
            return 1;
        }
    };
    if !flags.no_diff {
        print_diff(
            Path::new("/run/current-system"),
            &target,
            flags.diff_full,
            &p,
        );
    }
    if cmd == "build" {
        println!("{}✓{} built {}", p.success, p.reset, target.display());
        return 0;
    }
    if flags.dry {
        println!(
            "{}✓{} dry run: would {mode} {} ({})",
            p.success,
            p.reset,
            host,
            target.display()
        );
        return 0;
    }
    if flags.ask && !confirm_ask(&format!("activate {host} ({mode})")) {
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

fn cmd_generations(json: bool, p: &Paint) -> i32 {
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
    let out = section(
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

fn cmd_rollback(cmd: &cli::RollbackCmd, p: &Paint) -> i32 {
    let to = cmd.to;
    let ask = cmd.ask;
    let dry = cmd.dry;
    let no_diff = cmd.no_diff;
    let diff_full = cmd.diff_full;
    let spec = cmd.specialisation.clone();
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

fn cmd_clean(cmd: &cli::CleanCmd, p: &Paint) -> i32 {
    let keep = cmd.keep;
    let dry = cmd.dry;
    let ask = cmd.ask;
    let keep_since = match &cmd.keep_since {
        Some(v) => match nix::parse_duration(v) {
            Ok(d) => Some(d),
            Err(e) => {
                err_line(&e);
                return 2;
            }
        },
        None => None,
    };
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
    let out = section(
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
        .any(|(prof, del)| clean_profile_needs_elev(prof, del));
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
        if !paths.is_empty() && clean_profile_needs_elev(prof, del) {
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
    let gc =
        nix::which("nix-collect-garbage").unwrap_or_else(|| PathBuf::from("nix-collect-garbage"));
    let res = if needs_elev {
        nix::run_elevated(&elev, &gc, &[], Path::new("."))
    } else {
        nix::run_status(&gc.to_string_lossy(), &[], Path::new("."))
    };
    match res {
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

fn clean_profile_needs_elev(prof: &nix::CleanProfile, del: &[nix::Generation]) -> bool {
    !del.is_empty() && prof.dir.starts_with(nix::system_profile_dir())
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

fn check_input(root: &Path, input: &str) -> Result<(), String> {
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

fn validate_update_inputs(root: &Path, inputs: &[String]) -> Result<(), String> {
    for input in inputs {
        check_input(root, input)?;
    }
    Ok(())
}

fn pkg_ref(pkg: &str) -> String {
    if pkg.contains('#') || pkg.contains(':') || pkg.starts_with('.') || pkg.starts_with('/') {
        pkg.to_string()
    } else {
        format!("nixpkgs#{pkg}")
    }
}

fn cmd_run(root: Option<&Path>, pkg: &str, args: &[String]) -> i32 {
    let mut argv = vec!["run".to_string()];
    argv.extend(nix::inputs_from_args(root));
    argv.push(pkg_ref(pkg));
    argv.push("--".into());
    argv.extend(args.iter().cloned());
    exec_or_err("nix", argv, root.unwrap_or(Path::new(".")))
}

fn cmd_shell_cmd(root: Option<&Path>, pkgs: &[String]) -> i32 {
    let mut argv = vec!["shell".to_string()];
    argv.extend(nix::inputs_from_args(root));
    argv.extend(pkgs.iter().map(|a| pkg_ref(a)));
    exec_or_err("nix", argv, root.unwrap_or(Path::new(".")))
}

/// Flake root if resolvable, else None (bare `nix` semantics). An
/// explicit --flake or a stale XIN_FLAKE still errors.
fn resolve_optional(explicit: Option<&Path>) -> Result<Option<PathBuf>, i32> {
    match flake::resolve_flake(explicit) {
        Ok(r) => Ok(Some(r.root)),
        Err(e) => {
            if explicit.is_some() || flake::env_flake().is_some() {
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

fn cmd_completion(shell: clap_complete::Shell) -> i32 {
    let mut cmd = cli::Cli::command();
    clap_complete::generate(shell, &mut cmd, "xin", &mut std::io::stdout());
    let _ = std::io::stdout().flush();
    0
}

/// Parse arguments and dispatch to the matching command.
fn run() -> i32 {
    let cli = cli::Cli::parse();
    let explicit = cli.flake.as_deref();
    let p = Paint::new(false);
    let Some(command) = cli.command else {
        return if cli.json {
            cmd_status_json(explicit)
        } else {
            cmd_status(explicit)
        };
    };
    if cli.json {
        err_line("--json only applies to `xin` without a subcommand");
        return 2;
    }
    match command {
        cli::Command::Build(c) => run_sys(explicit, "build", c.host.as_deref(), &[], &c.flags),
        cli::Command::Boot(c) => run_sys(explicit, "boot", c.host.as_deref(), &[], &c.flags),
        cli::Command::Switch(c) => run_sys(explicit, "switch", c.host.as_deref(), &[], &c.flags),
        cli::Command::Test(c) => run_sys(explicit, "test", c.host.as_deref(), &[], &c.flags),
        cli::Command::Update(c) => run_sys(explicit, "update", None, &c.targets, &c.flags),
        cli::Command::Generations(c) => cmd_generations(c.json, &p),
        cli::Command::Rollback(c) => cmd_rollback(&c, &p),
        cli::Command::Clean(c) => cmd_clean(&c, &p),
        cli::Command::Check(c) => match resolve_or_err(explicit) {
            Ok(root) => cmd_check(&root, &c, &p),
            Err(code) => code,
        },
        cli::Command::Fmt(c) => match resolve_or_err(explicit) {
            Ok(root) => cmd_fmt(&root, &c.args, &p),
            Err(code) => code,
        },
        cli::Command::Dir => match resolve_or_err(explicit) {
            Ok(root) => cmd_dir(&root, &p),
            Err(code) => code,
        },
        cli::Command::Flake(c) => cmd_flake(explicit, c.action, &p),
        cli::Command::Search(c) => match resolve_optional(explicit) {
            Ok(root) => search::cmd(root.as_deref(), &c, &p),
            Err(code) => code,
        },
        cli::Command::Run(c) => match resolve_optional(explicit) {
            Ok(root) => {
                let (pkg, rest) = c.values.split_first().expect("clap requires a package");
                cmd_run(root.as_deref(), pkg, rest)
            }
            Err(code) => code,
        },
        cli::Command::Shell(c) => match resolve_optional(explicit) {
            Ok(root) => cmd_shell_cmd(root.as_deref(), &c.pkgs),
            Err(code) => code,
        },
        cli::Command::Hosts(c) => match resolve_or_err(explicit) {
            Ok(root) => cmd_hosts(&root, c.json, &p),
            Err(code) => code,
        },
        cli::Command::Doctor => cmd_doctor(explicit, &p),
        cli::Command::Completion(c) => cmd_completion(c.shell),
    }
}

fn run_sys(
    explicit: Option<&Path>,
    cmd: &str,
    host_pos: Option<&str>,
    targets: &[String],
    flags: &cli::SysFlags,
) -> i32 {
    match resolve_or_err(explicit) {
        Ok(root) => cmd_system(&root, cmd, host_pos, targets, flags),
        Err(code) => code,
    }
}

fn main() {
    std::process::exit(run());
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;
    use ui::visible_width;

    #[test]
    fn clap_parses_system_flags_and_passthrough() {
        let cli = cli::Cli::try_parse_from([
            "xin", "switch", "sandbox", "--ask", "-n", "--", "--impure", "-j", "8",
        ])
        .unwrap();
        let Some(cli::Command::Switch(c)) = cli.command else {
            panic!("expected switch");
        };
        assert_eq!(c.host.as_deref(), Some("sandbox"));
        assert!(c.flags.ask && c.flags.dry);
        assert_eq!(c.flags.nix_args, vec!["--impure", "-j", "8"]);
    }

    #[test]
    fn clap_parses_update_host_and_inputs() {
        let cli = cli::Cli::try_parse_from(["xin", "update", "desktop", "nixpkgs", "-U", "sonora"])
            .unwrap();
        let Some(cli::Command::Update(c)) = cli.command else {
            panic!("expected update");
        };
        assert_eq!(c.targets, vec!["desktop", "nixpkgs"]);
        assert_eq!(c.flags.update_input, vec!["sonora"]);
    }

    #[test]
    fn clap_rejects_bad_keep_and_unknown_flags() {
        assert!(cli::Cli::try_parse_from(["xin", "clean", "--keep", "0"]).is_err());
        assert!(cli::Cli::try_parse_from(["xin", "switch", "--bogus"]).is_err());
        assert!(cli::Cli::try_parse_from(["xin", "help"]).is_err());
    }

    #[test]
    fn clap_passes_trailing_args_through() {
        let cli = cli::Cli::try_parse_from(["xin", "run", "firefox", "--help"]).unwrap();
        let Some(cli::Command::Run(c)) = cli.command else {
            panic!("expected run");
        };
        assert_eq!(c.values, vec!["firefox", "--help"]);
        let cli = cli::Cli::try_parse_from(["xin", "check", "--all", "--no-build"]).unwrap();
        let Some(cli::Command::Check(c)) = cli.command else {
            panic!("expected check");
        };
        assert!(c.all);
        assert_eq!(c.args, vec!["--no-build"]);
        let cli = cli::Cli::try_parse_from(["xin", "fmt", "--check"]).unwrap();
        let Some(cli::Command::Fmt(c)) = cli.command else {
            panic!("expected fmt");
        };
        assert_eq!(c.args, vec!["--check"]);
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
    fn check_input_rejects_typos_with_suggestion() {
        let root = std::env::temp_dir().join(format!("xin-test-{}-input", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(
            root.join("flake.lock"),
            r#"{"nodes":{"root":{"inputs":{"scripts":"scripts","sonora":"sonora"}}}}"#,
        )
        .unwrap();
        assert!(check_input(&root, "scripts").is_ok());
        assert!(check_input(&root, "--ask").is_ok());
        assert!(check_input(&root, "./x").is_ok());
        let err = check_input(&root, "strdit").unwrap_err();
        assert!(err.contains("strdit") && err.contains("sonora"), "{err}");
        let err = check_input(&root, "scirpts").unwrap_err();
        assert!(err.contains("did you mean 'scripts'"), "{err}");
        let both = validate_update_inputs(&root, &["scripts".into(), "sonora".into()]);
        assert!(both.is_ok());
        let err = validate_update_inputs(&root, &["scripts".into(), "sondra".into()]).unwrap_err();
        assert!(err.contains("sondra"), "{err}");
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn clean_elevation_only_for_system_profiles_with_deletions() {
        let gen = nix::Generation {
            number: 1,
            link: PathBuf::from("/x"),
            target: PathBuf::from("/x"),
            modified: 0,
            current: false,
            nixos_version: String::new(),
        };
        let sys = nix::CleanProfile {
            dir: nix::system_profile_dir(),
            base: "system".into(),
            generations: vec![],
        };
        let xdg = nix::CleanProfile {
            dir: PathBuf::from("/home/u/.local/state/nix/profiles"),
            base: "profile".into(),
            generations: vec![],
        };
        assert!(clean_profile_needs_elev(&sys, std::slice::from_ref(&gen)));
        assert!(!clean_profile_needs_elev(&sys, &[]));
        assert!(!clean_profile_needs_elev(&xdg, &[gen]));
    }

    #[test]
    fn dirty_warning_defaults_on_unless_explicitly_off() {
        for v in [
            None,
            Some("1"),
            Some("true"),
            Some("yes"),
            Some("on"),
            Some("garbage"),
        ] {
            assert!(dirty_warning_on(v), "{v:?} should warn");
        }
        for v in ["0", "false", "no", "off"] {
            assert!(!dirty_warning_on(Some(v)), "{v:?} should suppress");
        }
    }

    #[test]
    fn status_lines_without_flake_still_render() {
        let p = Paint::plain();
        let res: Result<flake::ResolvedFlake, String> = Err("no flake here".into());
        for w in [40usize, 80] {
            let lines = status_lines(&p, &res, w);
            for l in &lines {
                assert!(visible_width(l) <= w, "w={w}: {l:?}");
            }
            let joined = lines.join("\n");
            assert!(
                joined.contains("FLAKE") && joined.contains("COMMANDS"),
                "{w}"
            );
        }
    }
}
