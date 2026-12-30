#!/bin/bash
# Names the tools container of .github/workflows/check.yml and gives its build the files that it is made of.
#   bash toolchain/ci/container.sh tag | context DIR | look TAG      (cwd = the directory that holds toolchain/)
# tag      prints ghcr.io/re-owon/firmware-tools:<sha256 over the paths and contents of FILES>
# context  copies FILES to DIR (new). The build sees nothing else, so a file that decides its content cannot be missing in FILES.
# look     asks the registry for TAG (ghcr.io/NAME:VERSION) and prints one line: "public NAME@sha256:DIGEST", "private NAME@sha256:DIGEST" (only a
#          login may read it) or "missing". Everything else, such as a refused login, a rate limit or no answer, is an error with its reason.
#          TOKEN (environment, with GITHUB_ACTOR): a token that may write packages. The registry gives the same refusal for a private package and
#          for none; only this login tells the two apart. Without TOKEN that refusal is an error.
# Exit: 0, 1 = a file is missing, DIR exists or look got no clear answer, 2 = usage.
set -euo pipefail
FILES=(
  toolchain/ci/Containerfile
  toolchain/ci/image_tools.sh
  toolchain/ci/tools.pin
  toolchain/ci/vvp_check.sh
  toolchain/icarus/default.nix
  toolchain/icarus/fast_cast.patch
  toolchain/icarus/profile/vvp-pgo.tar
  toolchain/icarus/profile/vvp-pgo.tar.sha256
  toolchain/amaranth_pin.txt
  toolchain/prjeagle_pin.txt
  toolchain/yosys_pin.txt
  fpga/requirements.txt
  fpga/common/flow/fork.sh
  fpga/common/flow/forks.tsv
  mcu/rust-toolchain.toml
  toolchain/local_env.sh
  toolchain/nextpnr_eg4/build_npnr.sh
  toolchain/nextpnr_eg4/build_yosys.sh
  toolchain/nextpnr_eg4/chk_chipdb.py
  toolchain/nextpnr_eg4/chk_npnr.sh
  toolchain/nextpnr_eg4/eg4_stamp.py
  toolchain/nextpnr_eg4/fork_build.sh
)
# One question for the manifest of $NAME:$VERSION. Sets CODE, the HTTP status of the last answer (000 = none); that answer is in $W.
ask() {   # $1 = the rights to ask for, $2 = the login as a line of a curl configuration, or empty
  local bearer types='application/vnd.oci.image.index.v1+json, application/vnd.oci.image.manifest.v1+json'
  types+=', application/vnd.docker.distribution.manifest.list.v2+json, application/vnd.docker.distribution.manifest.v2+json'
  get() {   # the configuration comes on stdin, so no secret is an argument of a process
    rm -f "$W/body"   # the answer before this one held the bearer token, and look shows the last answer
    CODE=$(curl --config - --silent --show-error --retry 3 --max-time 60 --output "$W/body" --dump-header "$W/head" \
      --write-out '%{http_code}' "$@" 2> "$W/error") || CODE=000
  }
  get "https://ghcr.io/token?service=ghcr.io&scope=repository:$NAME:$1" <<< "$2"
  [ "$CODE" = 200 ] || return 0
  bearer=$(jq -er .token "$W/body")
  get --header "Accept: $types" "https://ghcr.io/v2/$NAME/manifests/$VERSION" <<< "header = \"Authorization: Bearer $bearer\""
}
look() {
  local state=public digest
  [[ $1 =~ ^ghcr\.io/([a-z0-9._/-]+):([A-Za-z0-9._-]+)$ ]] || { echo "container.sh: $1 is not ghcr.io/NAME:VERSION" >&2; exit 2; }
  NAME=${BASH_REMATCH[1]} VERSION=${BASH_REMATCH[2]} W=$(mktemp -d)
  trap 'rm -f "$W/body" "$W/head" "$W/error"; rmdir "$W"' EXIT
  ask pull ""
  case $CODE in 401 | 403) [ -z "${TOKEN:-}" ] || { state=private; ask pull,push "user = \"$GITHUB_ACTOR:$TOKEN\""; } ;; esac
  if [ "$CODE" = 200 ]; then
    digest=$(tr -d '\r' < "$W/head" | sed -n 's/^docker-content-digest: *//Ip' | tail -n 1)
    [[ $digest =~ ^sha256:[0-9a-f]{64}$ ]] || { echo "container.sh: the registry names no digest of $1" >&2; exit 1; }
    echo "$state ghcr.io/$NAME@$digest"
  elif [ "$CODE" = 404 ] && grep -Eq '"(MANIFEST|NAME)_UNKNOWN"' "$W/body"; then
    echo missing
  else
    echo "container.sh: cannot tell if $1 exists: HTTP $CODE $(cat "$W/error" "$W/body" 2> /dev/null | tr -s '\n' ' ' | cut -c1-300)" >&2
    case "$CODE ${TOKEN:+login}" in '401 ' | '403 ') echo "without a login: the package is private, or nothing is stored yet" >&2 ;; esac
    exit 1
  fi
}
case "${1:-} $#" in
  'tag 1')
    sums=$(sha256sum -- "${FILES[@]}")
    echo "ghcr.io/re-owon/firmware-tools:$(sha256sum <<< "$sums" | cut -d' ' -f1)" ;;
  'context 2') mkdir -- "$2"; cp --parents -- "${FILES[@]}" "$2" ;;
  'look 2') look "$2" ;;
  *) sed -n '3p' "$0" >&2; exit 2 ;;
esac
