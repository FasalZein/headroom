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
   skipped when the secret is absent; then a release has no signature and no install can verify it.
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

## Install per OS

- macOS: unpack the .zip with ditto next to the running Headroom.app, swap the two bundles by rename, relaunch with
  `open -n`, exit.
- Windows: write the .msi to the temp folder, run `msiexec /i <msi> /qn /norestart` (per-user, no elevation) after
  the app exits, then start the installed headroom.exe.
- Linux AppImage (`APPIMAGE` set): write the new file next to it (mode 0755), rename over it, start it, exit.
- Linux .tar.gz installs: notify only, with a manual-update note. Development binaries do not check.

## Lifecycle

`headroom_core::update::UpdateState` (idle, checking, available, downloading, verifying, ready, installing, failed)
with `step` its only transition function; the app's `updates::send` is the only write path. A Hegel property
(`crates/core/tests/update.rs`) checks that an install starts only right after a successful verification of an
unblocked offer.

## Consequences

- Rotating the key needs a release signed with the old key that carries the new public key.
- Losing the secret key means users must update by hand once.
- Releases made before the signing secret exists can never be installed in-app.
