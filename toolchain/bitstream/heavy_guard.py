#!/usr/bin/env python3
"""The heavy-job guard (user rule 2026-11-09: no heavy jobs on the desktop): the decodes use ~2 GB / 1 core-minute, the
flow scripts more. ONE implementation for python (heavy_guard(what)) and sh (. toolchain/heavy_guard.sh, which calls this
file as a script). Runs only on the build host (its `hostname` is GF_HOSTNAME in
toolchain/local.env; without that setting nothing runs); env OWON_LOCAL_OK=1 overrides for tiny jobs.
exit 97 = REFUSED."""
import os
import socket
import sys

sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
import local_env  # noqa: E402


def heavy_guard(what, cmd="CMD"):
    """Exit 97 with the REFUSED line unless this is the build host or OWON_LOCAL_OK is set."""
    if socket.gethostname() != local_env.get("GF_HOSTNAME") and not os.environ.get("OWON_LOCAL_OK"):
        sys.stderr.write("REFUSED: heavy job on the desktop (%s). Run it on gf: toolchain/gf.sh run [-i IN] [-o OUT] -- %s "
                         "(no heavy jobs on the desktop). Override only for tiny jobs: OWON_LOCAL_OK=1\n" % (what, cmd))
        sys.exit(97)


if __name__ == "__main__":
    heavy_guard(sys.argv[1], *sys.argv[2:3])
