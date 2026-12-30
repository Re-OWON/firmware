#!/bin/bash
# Fail if vendor/TD-derived files or content are in a revision range or the index.
# usage: check-no-vendor.sh [<rev-range>... |--staged]   (a bare revision such as HEAD = its whole history)   (default: --staged)
#        check-no-vendor.sh --pre-push [REMOTE]   as the pre-push hook: reads the pushed refs on stdin, checks what is sent
#        check-no-vendor.sh --selftest
# rc 0 = clean, rc 1 = hits (listed on stdout), rc 2 = usage/git error.
set -u

# Paths: vendor / stock / device images and dumps, TD files, crash dumps. Lines: TD version stamps, decompiler names of
# the stock firmware (routine / variable / label names, decompile line refs).
PATH_RE='(\.bba$|\.[bB][iI][nN]$|\.[uU][pP][pP]$|\.[hH][eE][xX]$|decrypted'
PATH_RE+='|(^|/)eagle_macro\.v$|(^|/)td503/|(^|/)TD_5\.0\.3|_NL/|(^|/)rustc-ice-|(^|/)awgu/|(^|/)toolchain/ext/)'
# Not vendor files: the images of our own that a release packs as they are, each only with the bytes its .pin beside it names.
PINNED_RE='^toolchain/flash/(loader_image|(hds307s|hds2102_ls|hds2202_ls)-fpga-restore)\.bin$'
LINE_RE='TD_5\.0\.3_28716|FUN_[0-9a-fA-F]{6,8}|DAT_[0-9a-fA-F]{6,8}|LAB_[0-9a-f]{8}|all\.c:[0-9]'
# Personal paths.
HOME_RE='/home/[a-z]'

# pinned PATH REVISION...: in each revision (empty = the index) PATH has the sha256 that stands first in its .pin
pinned() {
    local path=$1 rev sum pin; shift
    for rev in "$@"; do
        sum=$(git show "$rev:$path" | sha256sum) && pin=$(git show "$rev:${path%.bin}.pin") && [ "${sum%% *}" = "${pin%% *}" ] || return 1
    done
}

check() {
    local paths diff hits=0
    # The guard and .gitignore name the forbidden patterns themselves.
    local excl=(-- . ':(exclude).gitignore' ':(exclude)scripts/check-no-vendor.sh')
    if [ "${1:---staged}" = "--staged" ]; then
        paths=$(git diff --cached --name-only --diff-filter=AMCR) || return 2
        diff=$(git diff --cached -U0 --no-color "${excl[@]}" | tr -d "\000") || return 2
    else
        git rev-list -n1 "$@" >/dev/null || return 2
        paths=$(git log --format= --name-only --diff-filter=AMCR "$@" | sort -u) || return 2
        diff=$(git log --format= -p -U0 --no-color "$@" "${excl[@]}" | tr -d "\000") || return 2
    fi
    local p image revs
    p=$(printf '%s\n' "$paths" | grep -E "$PATH_RE")
    for image in $(printf '%s\n' "$p" | grep -E "$PINNED_RE"); do
        revs=("")
        [ "${1:---staged}" = "--staged" ] || mapfile -t revs < <(git log --format=%H --diff-filter=AMCR "$@" -- "$image")
        if pinned "$image" "${revs[@]}"; then p=$(printf '%s\n' "$p" | grep -vxF "$image"); fi
    done
    if [ -n "$p" ]; then
        echo "check-no-vendor: forbidden paths:"
        printf '%s\n' "$p" | sed 's/^/  /'
        hits=1
    fi
    local l
    l=$(printf '%s\n' "$diff" | grep -aE '^\+' | grep -avE '^\+\+\+ ' | grep -aE "$LINE_RE|$HOME_RE" | cut -c1-160)
    if [ -n "$l" ]; then
        echo "check-no-vendor: forbidden content in added lines:"
        printf '%s\n' "$l" | sed 's/^/  /'
        hits=1
    fi
    return $hits
}

# pre-push hook: stdin holds "<local ref> <local sha> <remote ref> <remote sha>" per pushed ref. A new remote ref is
# checked from its tip back to what the remote's tracking refs already hold, an update from the old to the new tip; a
# deletion sends nothing. Not HEAD: another branch than the checked-out one can be pushed.
pre_push() {
    local rc=0 c zero='^0+$' sha rsha
    local -a range
    while read -r _ sha _ rsha; do
        [[ $sha =~ $zero ]] && continue
        if [[ $rsha =~ $zero ]]; then
            range=("$sha"); [ -n "${1:-}" ] && range+=(--not "--remotes=$1")
        else
            range=("$rsha..$sha")
        fi
        check "${range[@]}"; c=$?
        [ "$c" -gt "$rc" ] && rc=$c
    done
    return $rc
}

selftest() {
    local self t rc
    self=$(readlink -f "$0")
    t=$(mktemp -d) || exit 2
    cd "$t" || exit 2
    git init -q -b main .
    git config user.name selftest; git config user.email selftest@example.invalid
    echo "module m; endmodule" > ok.v
    git add ok.v; git commit -q -m "clean"
    local base; base=$(git rev-parse HEAD)
    echo "module m2; endmodule" > ok2.v
    git add ok2.v; git commit -q -m "clean 2"
    "$self" "$base..HEAD" >/dev/null; rc=$?
    [ $rc -eq 0 ] && echo "PASS: clean range rc=0" || { echo "FAIL: clean range rc=$rc (want 0)"; exit 1; }
    echo x > chip.bba; echo "// TD_5.0.3_28716" > note.txt; echo "// FUN_08019ea4" > dec.rs
    git add chip.bba note.txt dec.rs; git commit -q -m "bad"
    echo "--- guard output for the bad range:"
    "$self" "$base..HEAD"; rc=$?
    [ $rc -eq 1 ] && echo "PASS(expected FAIL): bad range rc=1" || { echo "FAIL: bad range rc=$rc (want 1)"; exit 1; }
    local name
    for name in SCOPE.UPP scope.upp dump.HEX; do
        base=$(git rev-parse HEAD)
        echo x > "$name"; git add "$name"; git commit -q -m "$name"
        "$self" "$base..HEAD" >/dev/null; rc=$?
        [ $rc -eq 1 ] && echo "PASS(expected FAIL): $name rc=1" || { echo "FAIL: $name rc=$rc (want 1)"; exit 1; }
    done
    mkdir -p toolchain/flash
    local image=toolchain/flash/loader_image want
    for want in 0 1; do                          # the pinned bytes, then a damaged copy under the same pin; in the index and as a commit
        base=$(git rev-parse HEAD)
        if [ $want -eq 0 ]; then echo image > $image.bin; sha256sum < $image.bin | cut -d' ' -f1 > $image.pin; else echo damaged > $image.bin; fi
        git add toolchain
        "$self" --staged >/dev/null; rc=$?
        [ $rc -eq $want ] || { echo "FAIL: staged pinned image rc=$rc (want $want)"; exit 1; }
        git commit -q -m "image"; "$self" "$base..HEAD" >/dev/null; rc=$?
        [ $rc -eq $want ] && echo "PASS: image with its pin (0) or damaged (1): rc=$rc" || { echo "FAIL: pinned image rc=$rc (want $want)"; exit 1; }
    done
    local z=0000000000000000000000000000000000000000 bad root
    bad=$(git rev-parse HEAD); root=$(git rev-list --max-parents=0 HEAD)
    git checkout -q -b clean-b "$root"           # the checked-out branch is clean, the bad one is only pushed
    "$self" --pre-push origin <<< "refs/heads/main $bad refs/heads/main $z" >/dev/null; rc=$?
    [ $rc -eq 1 ] && echo "PASS(expected FAIL): push of a new branch that is not checked out rc=1" || { echo "FAIL: pre-push new ref rc=$rc (want 1)"; exit 1; }
    "$self" --pre-push origin <<< "refs/heads/main $bad refs/heads/main $root" >/dev/null; rc=$?
    [ $rc -eq 1 ] && echo "PASS(expected FAIL): push of an update that is not checked out rc=1" || { echo "FAIL: pre-push update rc=$rc (want 1)"; exit 1; }
    "$self" --pre-push origin <<< "refs/heads/clean-b $root refs/heads/clean-b $z"$'\n'"(delete) $z refs/heads/gone $bad" >/dev/null; rc=$?
    [ $rc -eq 0 ] && echo "PASS: pre-push of a clean ref and a deletion rc=0" || { echo "FAIL: pre-push clean rc=$rc (want 0)"; exit 1; }
    echo "(scratch repo left in $t)"
    echo "selftest ok"
}

case "${1:-}" in
    --selftest) selftest ;;
    --pre-push) pre_push "${2:-}" ;;
    -h|--help) sed -n '2,6p' "$0" ;;
    *) check "$@" ;;
esac
