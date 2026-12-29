"""The pinned prjeagle for Python callers; the shell callers use toolchain/prjeagle_env.sh.

    import prjeagle_env; prjeagle_env.setup()      # checks the pin, puts the clone on sys.path / PYTHONPATH, returns the db dir
    python3 toolchain/prjeagle_env.py [--check] [--no-db]   # prints pin, clone, db dir (builds an absent db; --no-db: not)
    python3 toolchain/prjeagle_env.py --clone      # prints the clone only (for prjeagle_env.sh)
Exit: 0 = the clone is at the pin, 1 = refused (reason on stderr), 2 = usage.
The pin (toolchain/prjeagle_pin.txt) is a tag of prjeagle: HEAD of the clone must be the commit of that tag in the clone. Not a
commit id: the working clones are SHA-1 repositories, the published one is SHA-256, and only a tag is valid in both.
"""
import os
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import local_env  # noqa: E402


def pin():
    return open(os.path.join(HERE, "prjeagle_pin.txt")).read().split()[0]


def clone():
    return local_env.fork_clone("PRJEAGLE", "prjeagle")


def commit_of(path, name):
    """The commit that `name` stands for in the clone `path`, "" if it has none."""
    r = subprocess.run(["git", "-C", path, "rev-parse", "--verify", "-q", name + "^{commit}"], capture_output=True, text=True)
    return r.stdout.strip() if r.returncode == 0 else ""


def check():
    """The clone; SystemExit unless its HEAD is the commit of the pinned tag."""
    c, tag = clone(), pin()
    head, want = commit_of(c, "HEAD"), commit_of(c, "refs/tags/" + tag)
    if not want or head != want:
        raise SystemExit("prjeagle_env: REFUSED: %s is at '%s', pinned tag %s is %s (toolchain/prjeagle_pin.txt); check out the tag or change the pin file"
                         % (c, head or "no git clone", tag, want or "not in this clone"))
    return c


def db_dir():
    """The prjeagle chip db dir: PRJEAGLE_DB, else toolchain/ext/prjeagle_db/<pin>/eagle_20 (cwd hds307s/), built through the shell helper if absent."""
    if os.environ.get("PRJEAGLE_DB"):
        return os.environ["PRJEAGLE_DB"]
    d = "toolchain/ext/prjeagle_db/%s/eagle_20" % pin()
    if not os.path.isfile(os.path.join(d, "arch.txt")):
        r = subprocess.run(["bash", "-c", '. "%s/prjeagle_env.sh" && echo "$PRJEAGLE_DB"' % HERE], capture_output=True, text=True)
        if r.returncode:
            raise SystemExit(r.stderr.strip())
        d = r.stdout.strip().splitlines()[-1]
    return d


def setup():
    c = check()
    os.environ["PYTHONPATH"] = c + (os.pathsep + os.environ["PYTHONPATH"] if os.environ.get("PYTHONPATH") else "")
    if c not in sys.path:
        sys.path.insert(0, c)
    return db_dir()


if __name__ == "__main__":
    options = set(sys.argv[1:])
    if not options <= {"--check", "--no-db", "--clone"}:
        print("usage: prjeagle_env.py [--check] [--no-db] | --clone", file=sys.stderr)
        raise SystemExit(2)
    checked = check()
    if "--clone" in options:
        print(checked)
        raise SystemExit(0)
    print("prjeagle %s at %s, db %s" % (pin(), checked, db_dir() if "--no-db" not in options else "-"))
