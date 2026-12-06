# In-app updates: GitHub Releases, SHA256SUMS signed with a minisign key in the app

Status: accepted 2026-12-06 (owner chose in-app updates on macOS, Windows and Linux while builds are unsigned).

Headroom checks the GitHub Releases of FasalZein/headroom at launch and every 6 hours (stable releases, or also
pre-releases with the Beta channel in Settings → General). An offered update shows a row in the popup footer and in
Settings → General: version, Release notes, Install, Later, Skip this version.

## Trust model

The download is trusted only through a key compiled into the app, never through the server or TLS alone:

1. The release workflow signs the combined SHA256SUMS with an ed25519 key in minisign format and publishes
   `SHA256SUMS.minisig` next to it. The secret key lives only in the GitHub secret
   `HEADROOM_UPDATE_SIGNING_KEY` (the full minisign secret-key file, unencrypted: `minisign -G -W`). The step is
   skipped when the secret is absent; then a release has no signature and no install can verify it. The key is
   written only to a new 0600 file (`mktemp`) that a trap removes on every exit, leaves the step's environment once
   written, and is never printed; minisign is installed in an earlier step that never sees the key.
2. The app holds the matching public key in `headroom_core::update::RELEASE_PUBLIC_KEY`. It downloads SHA256SUMS,
   SHA256SUMS.minisig and the asset for its install (macOS the universal .zip, Windows the x64 .msi, Linux the
   AppImage of its arch), verifies the signature over SHA256SUMS, then the asset's SHA-256 against its line. Any
   mismatch, a missing line, a missing signature or an undecodable key refuses the install. Only
   `update::verify` makes the `Verified` value the installer takes.
3. Until the owner generates the key pair, `RELEASE_PUBLIC_KEY` is a marked placeholder. With the placeholder the app
   still checks and shows an available update with a "download it from the release page" note, but never offers
   Install, and `update::download` refuses before any file request.

Why minisign/ed25519 over SHA256SUMS: one small signature covers every asset, it works the same on all three OSes
while the builds have no Authenticode or Developer ID signature, and verification needs only the
dependency-free `minisign-verify` crate (pinned).

What the signature proves, and what it does not (owner decision 2026-12-06: sign automatically, no approval step
per release): it proves that the release workflow of FasalZein/headroom signed SHA256SUMS. It does not prove the
assets come from reviewed source. The publish job reads the secret on every tagged release run, so anyone who can
push a tag or change the workflow or the build can get modified assets signed. Uploading assets to a release by
hand, or editing them afterwards, cannot produce a valid signature. A protected GitHub environment with a required
approver would narrow this; the owner chose not to add one for now.

## Where requests go

A production build requests only GitHub's hosts over HTTPS: `api.github.com` (the release list), `github.com`
(release pages and asset links) and `objects.githubusercontent.com` / `release-assets.githubusercontent.com`
(where asset links redirect). The transports follow no redirects; `update::get` follows up to five itself and
checks each target's host before requesting it. A release asset on another host counts as missing (no Install), a
release page elsewhere opens the releases page instead, and SHA256SUMS and its signature are read only up to
64 KiB. A test build pointed at a fake release server (`HEADROOM_TEST_RELEASES_URL`) allows that server.

## One updater per user

Headroom runs once per user. A packaged second launch hands off to the running process, which opens its popup
(`rune::single_instance` on Windows and Linux, Launch Services on macOS), and any second process on the same app
data (another copy of the app, a direct start) exits: `instance.lock` in the app data folder is held for the life
of the process. So one updater owns the stored channel and skipped version and one installer acts at a time.
Installers of other users (a shared /Applications) are covered by the identity checks below.

## Install per OS

Every install stages the verified bytes in a new private folder (`.headroom-update-<pid>-<time>`, created
exclusively, mode 0700, never an existing one). The folder it is made in, and every folder above it, must belong
to the user or root and must not be writable by others, except a sticky folder (as /tmp) and a group of
administrators who could act as root anyway (root's group; admin on macOS, as /Applications). ACL entries are not
inspected. Files are created exclusively and synced. Any failure before the handoff removes the stage. No shell
runs: every process gets native arguments (paths as OS strings, not necessarily UTF-8). macOS and Windows hand off
to a helper (`headroom --update-helper …`) whose stdin is a pipe only the app holds: it starts work on a clean end
of file (the app has exited); data on the pipe or a read error installs nothing. It appends every step to
`update.log` (macOS `~/Library/Logs/Headroom`, Windows `%LOCALAPPDATA%\Headroom`).

- macOS: before anything is written, `update::check_zip` reads the .zip's central directory: every entry must lie
  under `Headroom.app/` (or ditto's `__MACOSX/`), with no absolute path, `..` component, backslash or symlink, and
  ZIP64 archives are refused. Then unpack it with ditto into the private stage next to Headroom.app and require a
  real bundle with `Contents/MacOS/Headroom`. The helper takes the app and the stage, accepts only a staging folder beside the app
  and derives the new bundle (`<stage>/unpacked/Headroom.app`) itself. It swaps only while the installed bundle is
  still the one the download was staged for (device and inode recorded by the app), in one atomic exchange
  (`renameatx_np` RENAME_SWAP, so the path always holds an app), launches it with `open -n`, and only then deletes
  the old one. A failed launch exchanges back, but only while the path still holds the bundle the helper put there
  (another installer's commit is never undone), removes the stage (it then holds only the failed app; a failed
  rollback keeps it, with the old app, for recovery) and relaunches the old app.
- Windows: write the .msi and a copy of headroom.exe into a private stage under `%LOCALAPPDATA%\Headroom\updates`;
  the helper (the copy) opens the .msi read-only with a read-only share mode, checks its SHA-256 against the
  verified bytes, keeps that handle open (no writes, renames or deletes) while it runs
  `msiexec /i <msi> /qn /norestart /l*v <log>` (per-user, no elevation), and starts the installed headroom.exe
  only when msiexec exits 0, 3010 or 1641. On failure Headroom is not relaunched and the log says why. The stage's
  ACL is the profile's (not checked); the next launch removes old stages (a helper cannot delete its running copy).
- Linux AppImage: an install is an AppImage when `APPIMAGE` names a file with the AppImage magic (`AI\x02` at
  offset 8) and this executable lies inside `APPDIR` (both set by the AppImage runtime); an `APPIMAGE` inherited by
  a tarball install does not count. Write the new file to a new private sibling (an existing file is never
  touched), make it 0755, and rename it over the AppImage only while that path is still the file Headroom started
  from. A helper copied out of the AppImage into a private stage beside it (the AppImage's mount or extraction goes
  away with the app) waits for the app to exit, removes its stage and starts the new AppImage, so two Headroom
  processes never overlap. A failure removes the sibling and the stage.
- Linux .tar.gz installs: notify only, with a manual-update note.

## Release identity

A release build gets `HEADROOM_RELEASE_VERSION` (the tag without `v`, pre-release suffix included) and
`HEADROOM_PACKAGED=1`; `update::build_version` makes the tag's version the binary's version (`--version`, the
update comparison) and refuses one that is not the crate version or that version with a suffix. Only a build with
the packaged marker checks for updates: a development binary never does, from launch, the timer, Check now or a
channel change. The MSI ProductVersion comes from `update::msi_version`: Windows Installer orders only
major.minor.build, so build = patch × 1000 + stage (alpha.N = N, beta.N = 300 + N, rc.N = 600 + N, release = 999).
Supported versions: major and minor up to 255, patch up to 64, and an optional `-alpha.N`, `-beta.N` or `-rc.N`
with N < 300. The release workflow's plan job refuses any other tag before building.

## Lifecycle

`headroom_core::update::Updater` holds the phase (`UpdateState`: idle, checking, available, downloading, verifying,
ready, installing, failed), a generation, the channel, the skipped version and the last accepted check's outcome;
`Updater::step` is its only transition function and the app's `updates::send` the only write path. Every check,
published offer, started install and skip takes a new generation. Rows bind Install, Later, Skip and Release notes
to the generation they were drawn for; worker results carry theirs; anything of another generation changes nothing.
Settings' status line ("is available", "is up to date", a failure) is written by the transition that accepts a
check, so a stale check never shows. A check runs with the machine's channel and skipped version (not a fresh store
read) and a skipped version is never offered. A channel change during a download or verification drops its result
and checks again; during an install it drops the offer if the install fails. The verified bytes are kept per
generation, so an install consumes only the verification of its own offer, and a payload no transition will
consume (a stale or failed generation) is dropped at once. Preferences are written field by field
(`save_update_channel`, `save_skipped_version`). The updater redraws the popup and Settings without reloading
Settings' data.

Hegel property `lifecycle_matches_model` (`crates/core/tests/update.rs`) compares the machine with an independent
model written from these rules: from random histories of timer checks, UI actions on fresh and stale rows, delayed,
duplicate and wrong-phase completions and channel changes (half of the events follow the current phase's happy
path, so every phase is reached), the machine must take exactly the model's phase, generation and effects; on top,
no install starts without a successful verification of the same generation and a skipped version is never shown.

## Consequences

- Rotating the key needs a release signed with the old key that carries the new public key.
- Losing the secret key means users must update by hand once.
- Releases made before the signing secret exists can never be installed in-app.
