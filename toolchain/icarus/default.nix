# Icarus Verilog main eb2f75a2a with the fast_cast patch (vvp/vthread.cc), built with LTO + PGO. Pinned: nixpkgs by tarball hash,
# iverilog by rev + source hash, the profile by file + sha256. The build needs x86-64-v3. iverilog, ivl and vvp have the same bytes with
# the nix sandbox and without it (the tools container, toolchain/ci/Containerfile).
#
#   nix-build default.nix                         # variant fast  (patched, -flto, profile used)
#   nix-build default.nix --argstr variant plain  # upstream main, same flags, no patch, no profile
#   nix-build default.nix --argstr variant check  # patched, every fast_cast also runs dynamic_cast and aborts on a difference
#   nix-build --check default.nix                 # rebuild and compare: the output must be bit identical
#
# variant profgen (instrumented fast) exists only for make_profile.sh.
# The store path is the identity of the tool; `vvp -V` names the variant: "(eb2f75a2a+fast_cast+lto+pgo)".
{ variant ? "fast" }:
let
  nixpkgs = fetchTarball {
    # NixOS/nixpkgs 679429ff581232d6927f59c362bd670c40b2fcdb (the nixos-unstable channel of gf on 2026-12-23: gcc 16.2.0, iverilog 13.0)
    url = "https://github.com/NixOS/nixpkgs/archive/679429ff581232d6927f59c362bd670c40b2fcdb.tar.gz";
    sha256 = "sha256-E4e9bM6FFBaaxGVlR7AfX/mHjpaUEL/Zw9vn6Ft1ZSE=";
  };
  pkgs = import nixpkgs { };
  inherit (pkgs) lib;

  rev = "eb2f75a2a2dc3ef110a323b0e32b08f162b05eae";
  patched = variant != "plain";
  usePgo = variant == "fast";

  # the profile: a tar of the .gcda files (names = the mangled object paths of a build in the
  # sandbox, /build/source/vvp/*.o; postPatch gives them the directory of this build)
  profile = ./profile/vvp-pgo.tar;
  profileSha256 = lib.removeSuffix "\n" (builtins.readFile ./profile/vvp-pgo.tar.sha256);
  profileOk = assert builtins.hashFile "sha256" profile == profileSha256; true;

  # one target, never the build machine: the output must not depend on where it was built
  common = "-O2 -march=x86-64-v3 -flto=auto";
  vvpExtra =
    if usePgo then "-fprofile-use=$(NIX_BUILD_TOP)/pgo -fprofile-partial-training -fprofile-correction -Werror=coverage-mismatch"
    else if variant == "profgen" then "-fprofile-generate=/icarus_pgo -fprofile-update=single"
    else "";
  # no blanks in the tag: the iverilog driver parses `ivlpp -V`
  tag = "eb2f75a2a" + lib.optionalString patched "+fast_cast" + lib.optionalString (variant == "check") "+check"
    + lib.optionalString (variant == "profgen") "+profgen" + "+lto" + lib.optionalString usePgo "+pgo";
in
assert lib.assertOneOf "variant" variant [ "fast" "plain" "check" "profgen" ];
assert (!usePgo) || profileOk;
pkgs.iverilog.overrideAttrs (o: {
  version = "main-${builtins.substring 0 9 rev}";
  patches = [ ];
  src = pkgs.fetchFromGitHub {
    owner = "steveicarus";
    repo = "iverilog";
    inherit rev;
    hash = "sha256-M2p7O47pbFR4C3Ytzn2Hi2PJpcSOsFB8rxXXxlgCzOE=";
  };
  doCheck = false;
  doInstallCheck = false;
  hardeningDisable = [ "all" ];
  configureFlags = [ ];
  preConfigure = "sh autoconf.sh\nexport CFLAGS='-std=gnu17 ${common}' CXXFLAGS='${common}${lib.optionalString (variant == "check") " -DFAST_CAST_CHECK"}' LDFLAGS='${common}'";
  postPatch = (o.postPatch or "")
    + lib.optionalString patched "patch -p1 < ${./fast_cast.patch}\n"
    + ''
      echo '#define VERSION_TAG "${tag}"' > release_tag.h
    ''
    + lib.optionalString usePgo ''
      # gcc looks for the .gcda file by the whole path of the object, "/" written as "#"
      mkdir "$NIX_BUILD_TOP/pgo"
      tar -xf ${profile} -C "$NIX_BUILD_TOP/pgo" --transform "s|^#build#source#|''${PWD//\//#}#|"
    '';
  # the profile flags go to vvp only: the compiler (ivl) has no profile. $(NIX_BUILD_TOP) is read by make.
  # A C++ file without its profile is an error; draw_tt.c (CFLAGS), a generator that only the build runs, has none
  postConfigure = (o.postConfigure or "") + lib.optionalString (vvpExtra != "") ''
    sed -i '/^CXXFLAGS = /s|$| ${vvpExtra}${lib.optionalString usePgo " -Werror=missing-profile"}|; /^CFLAGS = /s|$| ${vvpExtra}|; /^LDFLAGS = /s|$| ${vvpExtra}|' vvp/Makefile
  '';
})
