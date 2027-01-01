use std::path::PathBuf;

use clap::{Args, Parser, Subcommand, ValueEnum};
use clap_complete::Shell;

#[derive(Parser, Debug)]
#[command(
    name = "xin",
    version,
    about = "Saner front door to my NixOS configuration",
    disable_help_subcommand = true
)]
pub struct Cli {
    /// path to the flake (overrides XIN_FLAKE and walk-up)
    #[arg(long, global = true, value_name = "PATH")]
    pub flake: Option<PathBuf>,
    /// print status as JSON
    #[arg(long, hide = true)]
    pub json: bool,
    #[command(subcommand)]
    pub command: Option<Command>,
}

#[derive(Subcommand, Debug)]
pub enum Command {
    /// build system configuration
    Build(SysCmd),
    /// build + set boot default
    Boot(SysCmd),
    /// build + activate + boot default
    Switch(SysCmd),
    /// build + activate (not boot default)
    Test(SysCmd),
    /// update flake inputs, then switch
    Update(UpdateCmd),
    /// list system generations
    Generations(GenerationsCmd),
    /// roll back to previous generation
    Rollback(RollbackCmd),
    /// delete old generations, keep 5
    Clean(CleanCmd),
    /// nix flake check (+ evaluate all hosts)
    Check(CheckCmd),
    /// run the flake's formatter (nix fmt)
    Fmt(FmtCmd),
    /// open a shell in the flake
    Dir,
    /// show the resolved flake path
    Flake(FlakeCmd),
    /// package browser/search (--json for scripts)
    Search(SearchCmd),
    /// nix run nixpkgs#<pkg>
    Run(RunCmd),
    /// nix shell nixpkgs#<pkg>...
    Shell(ShellCmd),
    /// list hosts (nixosConfigurations)
    Hosts(HostsCmd),
    /// check paths, tools and hosts
    Doctor,
    /// print shell completions
    Completion(CompletionCmd),
}

#[derive(Args, Debug, Clone)]
pub struct SysFlags {
    /// confirm before activating
    #[arg(short, long)]
    pub ask: bool,
    /// build and show the diff without activating
    #[arg(short = 'n', long)]
    pub dry: bool,
    /// skip the closure diff
    #[arg(long)]
    pub no_diff: bool,
    /// show the full closure diff
    #[arg(long)]
    pub diff_full: bool,
    /// use plain nix output instead of rom
    #[arg(long, visible_alias = "no-rom")]
    pub plain: bool,
    /// target host (default: current hostname)
    #[arg(short = 'H', long, value_name = "HOST")]
    pub hostname: Option<String>,
    /// activate a specialisation
    #[arg(short, long, value_name = "NAME")]
    pub specialisation: Option<String>,
    /// update all flake inputs first
    #[arg(short, long)]
    pub update: bool,
    /// update one flake input
    #[arg(short = 'U', long = "update-input", value_name = "INPUT")]
    pub update_input: Vec<String>,
    /// nix options (e.g. --impure, -L, -j N, --option K V); must follow --
    #[arg(last = true, allow_hyphen_values = true, value_name = "NIX ARGS")]
    pub nix_args: Vec<String>,
}

#[derive(Args, Debug)]
pub struct SysCmd {
    /// target host (optional; defaults to this machine)
    #[arg(value_name = "HOST")]
    pub host: Option<String>,
    #[command(flatten)]
    pub flags: SysFlags,
}

#[derive(Args, Debug)]
pub struct UpdateCmd {
    /// host and/or flake inputs to update
    #[arg(value_name = "HOST|INPUT")]
    pub targets: Vec<String>,
    #[command(flatten)]
    pub flags: SysFlags,
}

#[derive(Args, Debug)]
pub struct GenerationsCmd {
    /// print generations as JSON
    #[arg(long)]
    pub json: bool,
}

#[derive(Args, Debug)]
pub struct RollbackCmd {
    /// generation to roll back to (default: previous)
    #[arg(short = 't', long = "to", value_name = "N")]
    pub to: Option<u64>,
    /// confirm before activating
    #[arg(short, long)]
    pub ask: bool,
    /// show the diff and target without activating
    #[arg(short = 'n', long)]
    pub dry: bool,
    /// skip the closure diff
    #[arg(long)]
    pub no_diff: bool,
    /// show the full closure diff
    #[arg(long)]
    pub diff_full: bool,
    /// activate a specialisation
    #[arg(short, long, value_name = "NAME")]
    pub specialisation: Option<String>,
}

fn parse_keep(s: &str) -> Result<usize, String> {
    let n: usize = s.parse().map_err(|_| format!("invalid number '{s}'"))?;
    if n == 0 {
        return Err("must be at least 1".to_string());
    }
    Ok(n)
}

#[derive(Args, Debug)]
pub struct CleanCmd {
    /// keep the newest N generations (default 5)
    #[arg(long, default_value_t = 5, value_parser = parse_keep, value_name = "N")]
    pub keep: usize,
    /// also keep generations younger than DUR (e.g. 3d, 12h)
    #[arg(long, value_name = "DUR")]
    pub keep_since: Option<String>,
    /// show what would be deleted, delete nothing
    #[arg(short = 'n', long)]
    pub dry: bool,
    /// confirm before deleting
    #[arg(short, long)]
    pub ask: bool,
}

#[derive(Args, Debug)]
pub struct CheckCmd {
    /// also evaluate every host
    #[arg(short, long)]
    pub all: bool,
    /// arguments passed to nix flake check
    #[arg(
        trailing_var_arg = true,
        allow_hyphen_values = true,
        value_name = "NIX ARGS"
    )]
    pub args: Vec<String>,
}

#[derive(Args, Debug)]
pub struct FmtCmd {
    /// arguments passed to nix fmt
    #[arg(
        trailing_var_arg = true,
        allow_hyphen_values = true,
        value_name = "ARGS"
    )]
    pub args: Vec<String>,
}

#[derive(ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum FlakeAction {
    Show,
    Path,
}

#[derive(Args, Debug)]
pub struct FlakeCmd {
    /// show summary or just the path
    #[arg(value_enum, default_value = "show")]
    pub action: FlakeAction,
}

#[derive(Args, Debug)]
pub struct SearchCmd {
    /// search terms
    #[arg(value_name = "TERM")]
    pub terms: Vec<String>,
    /// print matching packages as JSON
    #[arg(short, long)]
    pub json: bool,
    /// show at most N results
    #[arg(long, value_name = "N")]
    pub limit: Option<usize>,
    /// rebuild the package index first
    #[arg(long)]
    pub refresh: bool,
}

#[derive(Args, Debug)]
pub struct RunCmd {
    /// package (defaults to nixpkgs#<pkg>) followed by its arguments
    #[arg(
        required = true,
        trailing_var_arg = true,
        allow_hyphen_values = true,
        value_name = "PKG"
    )]
    pub values: Vec<String>,
}

#[derive(Args, Debug)]
pub struct ShellCmd {
    /// packages (default to nixpkgs#<pkg>)
    #[arg(required = true, value_name = "PKG")]
    pub pkgs: Vec<String>,
}

#[derive(Args, Debug)]
pub struct HostsCmd {
    /// print host names as JSON
    #[arg(long)]
    pub json: bool,
}

#[derive(Args, Debug)]
pub struct CompletionCmd {
    #[arg(value_enum)]
    pub shell: Shell,
}
