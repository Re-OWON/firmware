# Settings of this machine for sh and bash (python: toolchain/local_env.py). Source it with the current directory at the
# directory that holds toolchain/. Sets GF_HOST, GF_HOSTNAME and TOOL_FORKS from toolchain/local.env (format:
# local.env.example); variables that are already set win. LOCAL_ENV = the file in use, empty when there is none.
LOCAL_ENV=toolchain/local.env
if [ ! -f "$LOCAL_ENV" ]; then   # a linked git worktree uses the file of the main checkout
    _le_git=$(git rev-parse --path-format=absolute --git-common-dir 2> /dev/null) &&
        LOCAL_ENV=${_le_git%/.git}/$(git rev-parse --show-prefix)toolchain/local.env
    [ -f "$LOCAL_ENV" ] || LOCAL_ENV=
fi
_le_get() { [ -z "$LOCAL_ENV" ] || sed -n "s/^$1=//p" "$LOCAL_ENV" | tail -1; }
: "${GF_HOST:=$(_le_get GF_HOST)}" "${GF_HOSTNAME:=$(_le_get GF_HOSTNAME)}" "${TOOL_FORKS:=$(_le_get TOOL_FORKS)}"
# local_need NAME: exit with a message when NAME is not set
local_need() {
    eval "[ -n \"\${$1:-}\" ]" || { echo "local_env: $1 is not set; put it into toolchain/local.env (see toolchain/local.env.example)" >&2; exit 2; }
}
