# The development shell: `nix develop`, or `direnv allow` with `.envrc`.
#
# Linux gets a C toolchain and the native libraries GPUI links or dlopens.
# macOS gets no C toolchain from Nix: the linker and SDK come from Xcode.
{
  lib,
  stdenv,
  mkShell,
  mkShellNoCC,
  rustToolchain,
  cargo-nextest,
  just,
  nixfmt,
  # Linux
  pkg-config,
  fontconfig,
  freetype,
  gpuiRuntimeLibraries,
}:

let
  tools = [
    cargo-nextest
    just
    nixfmt
  ];

  linux = mkShell {
    packages = tools ++ [
      rustToolchain
      pkg-config
    ];
    buildInputs = [
      fontconfig
      freetype
    ]
    ++ gpuiRuntimeLibraries;
    LD_LIBRARY_PATH = lib.makeLibraryPath gpuiRuntimeLibraries;
  };

  darwin = mkShellNoCC {
    packages = tools;
    # The toolchain goes on PATH rather than in `packages`, so rust-overlay
    # does not propagate Nix's clang wrapper and binaries link Xcode's SDK.
    shellHook = ''
      export PATH="${rustToolchain}/bin:$PATH"
      case "''${DEVELOPER_DIR:-}" in
        "" | /nix/store | /nix/store/*) DEVELOPER_DIR="$(env -u DEVELOPER_DIR /usr/bin/xcode-select -p 2>/dev/null || true)" ;;
      esac
      if [ -d "$DEVELOPER_DIR" ]; then
        export DEVELOPER_DIR
      else
        unset DEVELOPER_DIR
      fi
      unset SDKROOT MACOSX_DEPLOYMENT_TARGET
    '';
  };
in
if stdenv.hostPlatform.isDarwin then darwin else linux
