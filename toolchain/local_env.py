"""Settings of this machine: environment variable, else the file local.env beside this one (format: local.env.example), else the
local.env of the main checkout when this tree is a linked git worktree."""
import os

HERE = os.path.dirname(os.path.abspath(__file__))
TREE = os.path.dirname(os.path.dirname(HERE))                   # the directory that holds hds307s/
BELOW = os.path.relpath(HERE, TREE)


def main_checkout(tree=TREE):
    """The main checkout of a linked git worktree (its .git is a file that names <main>/.git/worktrees/<name>), else `tree`."""
    try:
        line = open(os.path.join(tree, ".git")).read().strip()
    except OSError:
        return tree
    git_dir = line.partition("gitdir: ")[2]
    head, found, _ = git_dir.rpartition("/.git/worktrees/")
    return head if found else tree


def path():
    """The settings file in use, or None."""
    for tree in (TREE, main_checkout()):
        f = os.path.join(tree, BELOW, "local.env")
        if os.path.isfile(f):
            return f
    return None


def get(name, default=None):
    if os.environ.get(name):
        return os.environ[name]
    f = path()
    if f:
        for line in open(f):
            key, eq, value = line.strip().partition("=")
            if eq and key == name and value:
                return value
    return default


def need(name, *instead):
    """The value of `name`, or the first set environment variable of `instead`; exits with a message when there is none."""
    value = get(name)
    if not value:
        raise SystemExit("local_env: %s is not set; put it into %s (format: local.env.example)%s"
                         % (name, os.path.join(HERE, "local.env"), " or set " + " / ".join(instead) if instead else ""))
    return value


def fork_clone(variable, name):
    """The clone of one tool fork: environment variable `variable`, else <TOOL_FORKS>/<name>."""
    return os.environ.get(variable) or os.path.join(need("TOOL_FORKS", variable), name)
