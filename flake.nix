{
  description = "ploke Daytona/Nix Rust eval environment";

  inputs = {
    # 25.11 is the current stable release line as of this setup.
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-25.11";

    flake-utils.url = "github:numtide/flake-utils";

    # Reads rust-toolchain.toml and provides the matching Rust toolchain.
    rust-overlay.url = "github:oxalica/rust-overlay";
    rust-overlay.inputs.nixpkgs.follows = "nixpkgs";
  };

  outputs = { self, nixpkgs, flake-utils, rust-overlay }:
    flake-utils.lib.eachSystem [ "x86_64-linux" ] (system:
      let
        pkgs = import nixpkgs {
          inherit system;
          overlays = [ rust-overlay.overlays.default ];
        };

        rustToolchain =
          if builtins.pathExists ./rust-toolchain.toml
          then pkgs.rust-bin.fromRustupToolchainFile ./rust-toolchain.toml
          else pkgs.rust-bin.stable.latest.default.override {
            extensions = [ "rustfmt" "clippy" "rust-src" ];
          };

        evalShell = pkgs.mkShell {
          packages = with pkgs; [
            rustToolchain

            # Rust eval tooling.
            cargo-nextest
            sccache

            # Shell/dev utilities.
            bashInteractive
            coreutils
            cacert
            curl
            git
            jq
            ripgrep
            fd
            just
            rsync
            time

            # Common native deps for Rust crates.
            cmake
            protobuf
            perl
            clang
            lld
            mold
          ];

          nativeBuildInputs = with pkgs; [
            pkg-config
            clang
          ];

          buildInputs = with pkgs; [
            openssl.dev
            llvmPackages.libclang.lib
          ];

          LIBCLANG_PATH = "${pkgs.llvmPackages.libclang.lib}/lib";

          shellHook = ''
            # Keep eval workers predictable and small.
            export CARGO_INCREMENTAL=0
            export CARGO_BUILD_JOBS="''${CARGO_BUILD_JOBS:-2}"

            if [ -z "''${PLOKE_SCRATCH:-}" ]; then
              if [ "''${PWD#/workspace}" != "$PWD" ]; then
                export PLOKE_SCRATCH=/workspace/.scratch/ploke
              else
                export PLOKE_SCRATCH="$PWD/target/daytona-scratch/nix-shell"
              fi
            fi

            if [ -n "''${PLOKE_VOLUME_ROOT:-}" ]; then
              export PLOKE_CACHE="''${PLOKE_CACHE:-$PLOKE_VOLUME_ROOT/cache}"
              export CARGO_HOME="''${CARGO_HOME:-$PLOKE_VOLUME_ROOT/cargo-home}"
              export CARGO_TARGET_DIR="''${CARGO_TARGET_DIR:-$PLOKE_VOLUME_ROOT/cargo-target/''${PLOKE_RUN_ID:-manual-run}/''${DAYTONA_WORKER_ID:-manual}}"
            else
              export PLOKE_CACHE="''${PLOKE_CACHE:-$PLOKE_SCRATCH/cache}"
              export CARGO_HOME="''${CARGO_HOME:-$PLOKE_SCRATCH/cargo-home}"
              export CARGO_TARGET_DIR="''${CARGO_TARGET_DIR:-$PLOKE_SCRATCH/cargo-target}"
            fi

            # Local per-worker sccache first. Shared sccache on a FUSE volume is a footgun.
            export SCCACHE_DIR="''${SCCACHE_DIR:-$PLOKE_SCRATCH/sccache}"
            export SCCACHE_CACHE_SIZE="''${SCCACHE_CACHE_SIZE:-2G}"
            export RUSTC_WRAPPER="''${RUSTC_WRAPPER:-sccache}"
            export SCCACHE_IGNORE_SERVER_IO_ERROR=1

            # Disk saver for debug/test builds.
            export RUSTFLAGS="''${RUSTFLAGS:--C debuginfo=0}"
            export CARGO_PROFILE_DEV_DEBUG="''${CARGO_PROFILE_DEV_DEBUG:-0}"
            export CARGO_PROFILE_TEST_DEBUG="''${CARGO_PROFILE_TEST_DEBUG:-0}"

            if [ -z "''${PLOKE_EVAL_HOME:-}" ]; then
              if [ -n "''${PLOKE_VOLUME_ROOT:-}" ]; then
                export PLOKE_EVAL_HOME="$PLOKE_VOLUME_ROOT/eval-home/''${PLOKE_RUN_ID:-manual-run}/''${DAYTONA_WORKER_ID:-manual}"
              elif [ "''${PLOKE_SERVERLESS:-0}" = "1" ]; then
                echo "PLOKE_SERVERLESS=1 requires PLOKE_EVAL_HOME or PLOKE_VOLUME_ROOT" >&2
                return 1
              fi
            fi

            export TMPDIR="''${TMPDIR:-$PLOKE_SCRATCH/tmp}"

            if [ -n "''${PLOKE_EVAL_HOME:-}" ]; then
              mkdir -p "$PLOKE_EVAL_HOME"
            fi

            mkdir -p "$TMPDIR" "$CARGO_HOME" "$CARGO_TARGET_DIR" "$SCCACHE_DIR" "$PLOKE_CACHE"
          '';
        };
      in
      {
        devShells.default = evalShell;
        devShells.eval = evalShell;
      });
}
