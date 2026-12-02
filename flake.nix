{
  description = "rune — TUI markdown editor that protects your words";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
  inputs.rust-overlay.url = "github:oxalica/rust-overlay";
  inputs.rust-overlay.inputs.nixpkgs.follows = "nixpkgs";

  outputs = { self, nixpkgs, rust-overlay }:
    let
      systems = [ "aarch64-darwin" "x86_64-darwin" "x86_64-linux" "aarch64-linux" ];
      eachSystem = f: nixpkgs.lib.genAttrs systems (system:
        f (import nixpkgs { inherit system; overlays = [ (import rust-overlay) ]; }));
    in
    {
      packages = eachSystem (pkgs:
        let
          toolchain = pkgs.rust-bin.fromRustupToolchainFile ./rust-toolchain.toml;
          rustPlatform = pkgs.makeRustPlatform { cargo = toolchain; rustc = toolchain; };
        in
        rec {
          rune = rustPlatform.buildRustPackage {
            pname = "rune";
            version = (builtins.fromTOML (builtins.readFile ./crates/rune-cli/Cargo.toml)).package.version;
            src = self;
            cargoLock.lockFile = ./Cargo.lock;
            cargoBuildFlags = [ "-p" "rune-cli" ];
            doCheck = false;
            meta = {
              description = "TUI markdown editor that protects your words";
              homepage = "https://github.com/aka-rider/rune";
              license = nixpkgs.lib.licenses.mit;
              mainProgram = "rune";
            };
          };
          default = rune;
        });
    };
}
