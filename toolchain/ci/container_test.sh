#!/bin/bash
# Test of `look` of toolchain/ci/container.sh. A curl that replays answers of ghcr.io stands in for the network.
# The faults it catches: a registry that refuses or does not answer is taken for "no such tag", so the container is built for two hours and
# pushed over the one that is there; a private container is given to jobs that cannot pull it; the bearer token is in the log.
# usage: bash toolchain/ci/container_test.sh      (no argument, any current directory; writes to a fresh temporary directory only)
# Last line: VERDICT container PASS|FAIL. Exit: 0 = PASS, 1 = FAIL, 2 = usage.
[ $# = 0 ] || { sed -n 5p "$0" >&2; exit 2; }
SCRIPT=$(dirname "$(readlink -f "$0")")/container.sh
D=$(mktemp -d) || exit 1; mkdir "$D/bin"; bad=0
DIGEST=sha256:63f073253f2826c7776cfd6072c08003422c4ada0ed87c7edc734ad2358f2c7f
# Status and body are answers that ghcr.io gave to curl: `denied` for a package that is not there (without a login), the others for
# astral-sh/uv.
cat > "$D/bin/curl" <<'FAKE'
#!/bin/bash
config=$(cat); while [ $# -gt 0 ]; do case $1 in --output) body=$2 ;; --dump-header) head=$2 ;; https:*) url=$1 ;; esac; shift; done
case $url in
  *:pull,push) case $config in 'user = "actor:ghs_test"') answer=${LOGIN%% *} ;; *) answer=denied ;; esac ;;
  */token*) answer=${ANON%% *} ;;
  *) case $config in *bearer-login*) answer=${LOGIN##* } ;; *) answer=${ANON##* } ;; esac ;;
esac
case $url in *push) who=login ;; *) who=anon ;; esac
: > "$head"
case $answer in
  token) echo "{\"token\":\"bearer-$who\"}" > "$body"; echo -n 200 ;;
  denied) echo '{"errors":[{"code":"DENIED","message":"requested access to the resource is denied"}]}' > "$body"; echo -n 403 ;;
  unknown) echo '{"errors":[{"code":"MANIFEST_UNKNOWN","message":"manifest unknown"}]}' > "$body"; echo -n 404 ;;
  found) printf 'HTTP/2 200\r\ndocker-content-digest: %s\r\n' "$DIGEST" > "$head"; echo '{"schemaVersion": 2}' > "$body"; echo -n 200 ;;
  down) echo 'curl: (7) Failed to connect to ghcr.io:443' >&2; echo -n 000; exit 7 ;;
esac
FAKE
chmod +x "$D/bin/curl"; export DIGEST
# <what> <answers without a login: token, manifest> <answers with the login, "-" = no TOKEN> <exit> <output has>
check() {
  local out rc=0 token=ghs_test; [ "$3" != - ] || token=
  out=$(PATH=$D/bin:$PATH ANON=$2 LOGIN=$3 TOKEN=$token GITHUB_ACTOR=actor bash "$SCRIPT" look ghcr.io/re-owon/firmware-tools:0ab 2>&1) || rc=$?
  if [ "$rc" = "$4" ] && [[ $out == *"$5"* ]] && [[ $out != *bearer-* ]] && [[ $out != *ghs_test* ]]; then
    echo "ok   $1"
  else echo "BAD  $1: rc $rc: $out"; bad=1; fi
}
check "a public container" "token found" - 0 "public ghcr.io/re-owon/firmware-tools@$DIGEST"
check "a public package without this tag" "token unknown" - 0 missing
check "refused without a login" "denied denied" - 1 "HTTP 403"
check "a private container" "denied denied" "token found" 0 "private ghcr.io/re-owon/firmware-tools@$DIGEST"
check "nothing stored yet" "denied denied" "token unknown" 0 missing
check "the login is refused" "denied denied" "denied denied" 1 "HTTP 403"
check "no answer for the manifest" "token down" - 1 "Failed to connect"
[ $bad = 0 ] && echo "VERDICT container PASS" || echo "VERDICT container FAIL"
exit $bad
