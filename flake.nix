{
  description = "xin";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
  };

  outputs =
    { self, nixpkgs }:
    let
      systems = [ "x86_64-linux" "aarch64-linux" ];
      forAllSystems = nixpkgs.lib.genAttrs systems;

      xinModule =
        {
          config,
          lib,
          pkgs,
          ...
        }:
        let
          cfg = config.programs.xin;
        in
        {
          options.programs.xin = {
            enable = lib.mkEnableOption "xin, a personal NixOS front door";

            package = lib.mkOption {
              type = lib.types.package;
              default = self.packages.${pkgs.stdenv.hostPlatform.system}.default;
              description = "The xin package to install.";
            };

            flake = lib.mkOption {
              type = lib.types.nullOr lib.types.str;
              default = null;
              description = ''
                Default flake path (directory containing flake.nix),
                exported as XIN_FLAKE. Overridden by --flake and by a
                manually exported XIN_FLAKE.
              '';
            };

            dirtyWarning = lib.mkOption {
              type = lib.types.bool;
              default = true;
              description = ''
                Warn when the flake working tree has uncommitted
                changes. Exported as XIN_DIRTY_WARNING (1/0).
              '';
            };

            clean = {
              enable = lib.mkEnableOption "periodic garbage collection with xin clean";

              dates = lib.mkOption {
                type = lib.types.singleLineStr;
                default = "weekly";
                description = ''
                  How often cleanup is performed. Passed to systemd.time
                  (see {manpage}`systemd.time(7)`).
                '';
              };

              keep = lib.mkOption {
                type = lib.types.int;
                default = 5;
                description = "Generations to keep per profile when cleaning.";
              };

              keepSince = lib.mkOption {
                type = lib.types.nullOr lib.types.singleLineStr;
                default = null;
                example = "3d";
                description = "Also keep generations younger than this duration (e.g. 3d, 12h).";
              };

              extraArgs = lib.mkOption {
                type = lib.types.singleLineStr;
                default = "";
                description = "Extra arguments appended to the xin clean command in the service.";
              };
            };
          };

          config = lib.mkIf cfg.enable {
            assertions = [
              {
                assertion = cfg.clean.keep >= 1;
                message = "programs.xin.clean.keep must be at least 1";
              }
              {
                assertion = cfg.flake == null || !(lib.hasSuffix ".nix" cfg.flake);
                message = "programs.xin.flake must be a directory, not a nix file";
              }
            ];

            warnings = lib.optional (
              cfg.clean.enable && config.programs.nh.clean.enable
            ) "programs.xin.clean.enable and programs.nh.clean.enable are both enabled; their clean timers will both prune generations. Use one or the other.";

            environment = {
              systemPackages = [ cfg.package ];
              sessionVariables = lib.optionalAttrs (cfg.flake != null) {
                XIN_FLAKE = cfg.flake;
              } // {
                XIN_DIRTY_WARNING = if cfg.dirtyWarning then "1" else "0";
              };
            };

            systemd = lib.mkIf cfg.clean.enable {
              services.xin-clean = {
                description = "Xin clean";
                script =
                  "exec ${lib.getExe cfg.package} clean --keep ${toString cfg.clean.keep}"
                  + lib.optionalString (
                    cfg.clean.keepSince != null
                  ) " --keep-since ${cfg.clean.keepSince}"
                  + lib.optionalString (cfg.clean.extraArgs != "") " ${cfg.clean.extraArgs}";
                startAt = cfg.clean.dates;
                path = [ config.nix.package ];
                after = [ "multi-user.target" ];
                serviceConfig.Type = "oneshot";
              };

              timers.xin-clean = {
                timerConfig = {
                  Persistent = true;
                };
              };
            };
          };
        };
    in
    {
      packages = forAllSystems (
        system:
        let
          pkgs = nixpkgs.legacyPackages.${system};
          xin = pkgs.rustPlatform.buildRustPackage {
            pname = "xin";
            version = "0.1.0";

            src = ./.;
            cargoLock.lockFile = ./Cargo.lock;

            nativeBuildInputs = [
              pkgs.makeWrapper
              pkgs.installShellFiles
            ];

            postInstall = ''
              wrapProgram $out/bin/xin \
                --prefix PATH : ${pkgs.lib.makeBinPath [
                pkgs.rom
                pkgs.dix
              ]}
              installShellCompletion --cmd xin \
                --bash <($out/bin/xin completion bash) \
                --fish <($out/bin/xin completion fish) \
                --zsh <($out/bin/xin completion zsh)
            '';

            doCheck = true;

            meta = with pkgs.lib; {
              description = "xin";
              mainProgram = "xin";
              platforms = [ "x86_64-linux" "aarch64-linux" ];
            };
          };
        in
        {
          default = xin;
          inherit xin;
        }
      );

      apps = forAllSystems (
        system:
        let
          pkgs = nixpkgs.legacyPackages.${system};
          app = {
            type = "app";
            program = "${self.packages.${system}.default}/bin/xin";
            meta.description = "xin";
          };
        in
        {
          default = app;
          xin = app;
        }
      );

      devShells = forAllSystems (
        system:
        let
          pkgs = nixpkgs.legacyPackages.${system};
        in
        {
          default = pkgs.mkShell {
            packages = with pkgs; [
              cargo
              rustc
              clippy
              rustfmt
              rom
              dix
            ];
          };
        }
      );

      nixosModules = {
        default = xinModule;
        xin = xinModule;
      };

      formatter = forAllSystems (system: nixpkgs.legacyPackages.${system}.nixfmt);
    };
}
