#!/bin/sh
# stand-in for /usr/bin/time -f FMT on gf (NixOS has no /usr/bin/time)
shift 2; exec "$@"
