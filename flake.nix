{
  description = "GDS native desktop applications";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/02c087f3fe673c9e317f206a627cb6b910336dbe";

  outputs = { self, nixpkgs, ... }:
    let
      systems = [ "x86_64-linux" "aarch64-linux" ];
      forEachSystem = nixpkgs.lib.genAttrs systems;
      applications = [ "files" "images" ];
      applicationNames = map (name: "gds-${name}") applications;
      buildTag = builtins.substring 0 9 (self.rev or self.dirtyRev or "unknown");
    in {
      packages = forEachSystem (system:
        let
          pkgs = import nixpkgs { inherit system; };
          packages = import ./packaging/nix/nur.nix { inherit pkgs buildTag; };
        in packages // {
          default = packages.gds-files;
        });

      apps = forEachSystem (system:
        let
          appSet = nixpkgs.lib.genAttrs applicationNames (name: {
            type = "app";
            meta.description = self.packages.${system}.${name}.meta.description;
            program = "${self.packages.${system}.${name}}/bin/${name}";
          });
        in appSet // {
          default = appSet.gds-files;
        });

      nixosModules = nixpkgs.lib.genAttrs applicationNames (name:
        import (./packaging/nix/apps + "/${nixpkgs.lib.removePrefix "gds-" name}/module.nix") self
      ) // {
        gds-portal = import ./packaging/nix/portal/module.nix self;
        default = {
          imports = map (name: self.nixosModules.${name}) applicationNames
            ++ [ self.nixosModules.gds-portal ];
        };
      };

      homeManagerModules = nixpkgs.lib.genAttrs applicationNames (name:
        import (./packaging/nix/apps + "/${nixpkgs.lib.removePrefix "gds-" name}/home-manager.nix") self
      ) // {
        gds-portal = import ./packaging/nix/portal/module.nix self;
        default = {
          imports = map (name: self.homeManagerModules.${name}) applicationNames
            ++ [ self.homeManagerModules.gds-portal ];
        };
      };

      checks = forEachSystem (system:
        let
          packages = self.packages.${system};
        in {
          files = packages.gds-files.override { doCheck = true; };
          images = packages.gds-images.override { doCheck = true; };
          portal = packages.xdg-desktop-portal-gds.override { doCheck = true; };
          thumbnailers = packages.gds-thumbnailers;
        });

      devShells = forEachSystem (system:
        let
          pkgs = import nixpkgs { inherit system; };
        in {
          default = import ./packaging/nix/dev-shell.nix { inherit pkgs; };
        });
    };
}
