# Sourced by every scripts/e2e-*.sh: runs the app under test without the owner's logins.
#
#   isolated <empty-home> [NAME=value ...] <command> [args ...]
#
# Runs <command> with HOME=<empty-home> (an empty HOME also leaves the macOS login keychain out of
# the search list, so /usr/bin/security finds no Claude, Cursor or gh item), CLAUDE_CONFIG_DIR,
# CODEX_HOME and GROK_HOME inside it, every other login variable Headroom reads unset,
# RUNE_CREDENTIALS=memory (no keychain read or write) and RUNE_LOGIN_ITEM=memory. The NAME=value
# pairs come after and override (a fake CODEX_HOME, a test key). RUNE_DIRS_ROOT=<dir> must be one
# of them: without it the app writes the owner's real app data directory.
# Only the app gets this environment: cargo and rustup in the script keep the real HOME.
# It execs the command, so call it as a background job (`isolated … &`, then `app=$!` is the
# app's pid) or inside a subshell, never in the script's own shell.
#
# Sourcing it outside CI ends the script: end-to-end scripts take over the screen (windows,
# synthetic clicks and keys, screenshots) and never run on the owner's Mac (AGENTS.md, "Never on
# the owner's screen"). Run them in CI: scripts/ci-e2e.sh <branch> [glob]. HEADROOM_E2E_LOCAL=1 runs
# one here anyway, only when the owner asks for it.
if [ "${CI:-}" != true ] && [ "${HEADROOM_E2E_LOCAL:-}" != 1 ]; then
  echo "e2e: refusing to run $(basename "$0") outside CI: end-to-end scripts drive the screen." >&2
  echo "e2e: run it in CI instead: scripts/ci-e2e.sh <branch> [glob] (workflow .github/workflows/e2e.yml)." >&2
  echo "e2e: HEADROOM_E2E_LOCAL=1 overrides, only when the owner asks for a local run." >&2
  exit 3
fi

isolated() {
  if [ "${BASH_SUBSHELL:-0}" -eq 0 ]; then
    echo "isolated: run it as a background job or in a subshell (it execs): $*" >&2
    return 2
  fi
  local home=$1
  shift
  local arg has_root=
  for arg in "$@"; do
    case $arg in
      RUNE_DIRS_ROOT=?*) has_root=1 ;;
      *=*) ;;
      *) break ;;
    esac
  done
  if [ -z "$has_root" ]; then
    echo "isolated: no RUNE_DIRS_ROOT=<dir> before the command: $*" >&2
    return 2
  fi
  mkdir -p "$home"
  e2e_wait_servers "$@"
  exec env -u CLAUDE_CODE_OAUTH_TOKEN -u ANTHROPIC_API_KEY -u OPENAI_API_KEY -u OPENROUTER_API_KEY \
    -u XDG_CONFIG_HOME -u XDG_DATA_HOME -u GH_CONFIG_DIR -u GH_TOKEN -u GITHUB_TOKEN -u APPDATA -u USERPROFILE \
    -u HEADROOM_LIVE_KEY -u HEADROOM_HUB_KEY_FILE \
    HOME="$home" CLAUDE_CONFIG_DIR="$home/.claude" CODEX_HOME="$home/.codex" GROK_HOME="$home/.grok" \
    RUNE_CREDENTIALS=memory RUNE_LOGIN_ITEM=memory "$@"
}

# Every python3 the script starts (fake servers, helpers) loads scripts/e2e-python/sitecustomize.py:
# no host-name lookup, so macOS shows no local-network dialog.
export PYTHONPATH="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/e2e-python${PYTHONPATH:+:$PYTHONPATH}"

# Waits (at most 15 s in total) until every local fake server named in the arguments
# (http://127.0.0.1:<port>, port 1024 and up; :9 and other low ports stand for "closed") answers an
# TCP connection. On a cold CI runner a Python fake server can take seconds to start, and the app's
# first read then fails with "timeout: connect" (CI run 47629060169: feed-stored, devin, tray-items).
e2e_wait_servers() {
  local arg port ports=() deadline=$((SECONDS + 15))
  for arg in "$@"; do
    while [[ $arg =~ 127\.0\.0\.1:([0-9]+)(.*) ]]; do
      port=${BASH_REMATCH[1]} arg=${BASH_REMATCH[2]}
      [ "$port" -ge 1024 ] && ports+=("$port")
    done
  done
  # ${a[@]+...}: bash 3.2 under set -u calls an empty array unbound (run 47638076458 killed every
  # launch without a fake server: settings, login-item, popup).
  for port in ${ports[@]+"${ports[@]}"}; do
    # A listening port is enough: some fake servers delay every answer on purpose (e2e-restart).
    until nc -z 127.0.0.1 "$port" 2>/dev/null; do
      [ "$SECONDS" -lt "$deadline" ] || { echo "e2e: fake server on port $port did not answer in 15 s" >&2; break; }
      sleep 0.3
    done
  done
}

# Screen points to screenshot pixels (2 on a Retina display, 1 on the CI runner's 1024x768 one).
if [ -z "${E2E_SCALE:-}" ] && [ "$(uname)" = Darwin ]; then
  E2E_SCALE=$(osascript -l JavaScript -e 'ObjC.import("AppKit"); $.NSScreen.mainScreen.backingScaleFactor' 2>/dev/null || echo 2)
  export E2E_SCALE=${E2E_SCALE%%.*}
fi
