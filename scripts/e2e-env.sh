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
  exec env -u CLAUDE_CODE_OAUTH_TOKEN -u ANTHROPIC_API_KEY -u OPENAI_API_KEY -u OPENROUTER_API_KEY \
    -u XDG_CONFIG_HOME -u XDG_DATA_HOME -u GH_CONFIG_DIR -u GH_TOKEN -u GITHUB_TOKEN -u APPDATA -u USERPROFILE \
    -u HEADROOM_LIVE_KEY -u HEADROOM_HUB_KEY_FILE \
    HOME="$home" CLAUDE_CONFIG_DIR="$home/.claude" CODEX_HOME="$home/.codex" GROK_HOME="$home/.grok" \
    RUNE_CREDENTIALS=memory RUNE_LOGIN_ITEM=memory "$@"
}
