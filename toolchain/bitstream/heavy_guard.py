#!/usr/bin/env python3
"""The heavy-job guard: where GF_HOSTNAME (environment or the file local.env of toolchain/) names a build host, heavy jobs run only on the machine whose
`hostname` is that name. One implementation for python (heavy_guard(what, way)) and sh (a script runs this file with
the arguments WHAT [WAY]). A tree without that setting has no build host, so everything runs in it. OWON_LOCAL_OK=1 overrides for
tiny jobs. Writes only the message. Exit 97 = refused."""
import os
import socket
import sys

sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
import local_env  # noqa: E402

RUN_WAY = "run [-i IN] [-o OUT] -- CMD"


def heavy_guard(what, way=RUN_WAY):
    """Exit 97 with the REFUSED line, which names `way`: the command that starts the job `what` on the build host, or only the arguments
    of the runner (`wt -- CMD`, `run ... -- CMD`)."""
    build_host = local_env.get("GF_HOSTNAME")
    if build_host and socket.gethostname() != build_host and not os.environ.get("OWON_LOCAL_OK"):
        if way.startswith(("wt ", "run ")):
            way = "gf.sh " + way
        sys.stderr.write("REFUSED: heavy job on the desktop (%s). Run it on gf: %s (no heavy jobs on the desktop). "
                         "Override only for tiny jobs: OWON_LOCAL_OK=1\n" % (what, way))
        sys.exit(97)


if __name__ == "__main__":
    heavy_guard(*sys.argv[1:3])
