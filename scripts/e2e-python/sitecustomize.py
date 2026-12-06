# Loaded by every python3 an e2e script starts (scripts/e2e-env.sh puts this directory on PYTHONPATH).
# http.server's server_bind calls socket.getfqdn("127.0.0.1"), a reverse lookup that on macOS goes
# to mDNS and shows "Allow Python to find devices on local networks?". On the CI runner that dialog
# blocked every fake server's start and covered the screen (run 47635752082, _end-screen.png).
# The fake servers only listen on 127.0.0.1 and need no host name.
import socket


def _no_lookup(name=""):
    return name or "localhost"


socket.getfqdn = _no_lookup
