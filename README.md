# xin

The most infuriating aspect of nix[os] is the toolchain that is spread across countless commands with little uniformity — it's a mess — xin is the saner front door.

It is a CLI tool for managing **my** [configuration](https://github.com/goon/nixos): rebuilds, generations, rollback, host management, garbage collection, run, shell and search, all behind a single command that makes sense for your average smooth brain human. Build output and closure diffs are rendered by the bundled [rom](https://github.com/manic-systems/rom) and [dix](https://github.com/manic-systems/dix) (`xin`'s package carries both, so neither needs installing separately).

Scope: NixOS flakes exposing `nixosConfigurations`, on `x86_64-linux`/`aarch64-linux`. nix-darwin and non-flake configurations are out of scope (the profile commands `generations`/`rollback`/`clean` work repo-free on any NixOS).

Overengineered in Rust, because isn't everything these days.

## Install

Installed as a flake input — how [my config](https://github.com/goon/nixos) uses it:

```nix
# flake.nix
xin.url = "github:goon/xin";
xin.inputs.nixpkgs.follows = "nixpkgs";

environment.systemPackages = [ inputs.xin.packages.${pkgs.stdenv.hostPlatform.system}.default ];
```

Or use the NixOS module, which also installs `xin`, declares the default
repo (`/etc/xin/repo`), and can run `xin clean` on a timer:

```nix
# flake.nix modules list
inputs.xin.nixosModules.default

# configuration.nix
programs.xin = {
  enable = true;
  repo = "/home/michael/.nixos"; # declarative default; `xin repo set` still overrides per-user
  clean = {
    enable = true;      # weekly systemd timer
    dates = "weekly";   # systemd.time calendar expression
    keep = 5;           # generations kept per profile
    # keepSince = "3d"; # optionally also keep generations younger than this
  };
};
```

Run it...

```sh
xin
```

Shell completions: `eval "$(xin completion zsh)"` (likewise `bash`/`fish`).
