# xin

The most infuriating aspect of `NixOS` is the toolchain that is spread across two douzen commands with little uniformity, it's a mess — xin is the saner front door to _my configuration_. It is a CLI tool designed to consolidate and extend the commands and features within the `nix` ecosystem bundled behind a single command that makes sense for my average smooth brain.

> [!TIP]
> If you're **not** me, you should probably use [nh](https://github.com/nix-community/nh) instead.

- Build output and closure diffs are rendered by the bundled [rom](https://github.com/manic-systems/rom) and [dix](https://github.com/manic-systems/dix) tools. Thank you to the author(s) for doing the hard part.

Overengineered in Rust, because isn't everything these days.

## Scope

The tool only targets `NixOS` flakes exposing `nixosConfigurations`.

- `nix-darwin` - _unsupported_.
- `nix-channels` - _unsupported_.

## Install

Installed as a flake input — how [my config](https://github.com/goon/nixos) uses it:

```nix
# flake.nix
xin.url = "github:goon/xin";
xin.inputs.nixpkgs.follows = "nixpkgs";

environment.systemPackages = [ inputs.xin.packages.${pkgs.stdenv.hostPlatform.system}.default ];
```

Or use the NixOS module, which also installs `xin`, exports the default
flake as `XIN_FLAKE`, and can run `xin clean` on a timer:

```nix
# flake.nix modules list
inputs.xin.nixosModules.default

# configuration.nix
programs.xin = {
  enable = true;
  flake = "/home/user/flakelocation"; # directory containing flake.nix; exported as XIN_FLAKE (override with --flake or your own XIN_FLAKE export)
  # dirtyWarning = false; # don't warn on uncommitted changes (exports XIN_DIRTY_WARNING=0; default = true)
  clean = {
    enable = true;      # weekly systemd timer
    dates = "weekly";   # systemd.time calendar expression
    keep = 5;           # generations kept per profile
    # keepSince = "3d"; # optionally also keep generations younger than this
  };
};
```
