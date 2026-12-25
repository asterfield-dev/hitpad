# Release Process

Every Asterfield repository releases the same way. This document says the same in
all of them; only the sections about hitpad today, the files, getting it to people and
verification are specific to hitpad.

See [`versioning.md`](versioning.md) for what the numbers mean and why
pre-releases are tagged on `dev` and stable versions on `main`.

## hitpad today

`v0.1.0` is the first release. `UPDATE_KEY` is in the environment `release`, which takes only tags
`v*` and waits for the owner to approve. The secrets for signing on macOS are not there yet.

## The changelog is the release notes

`CHANGELOG.md` is the source of truth for history, and the release workflow reads
it directly: the GitHub Release body is the `## <tag>` section, copied verbatim.
There is no second place to write release notes, and no step where the two can
disagree.

Which means the changelog has to be written for somebody else to read:

- Put unreleased changes under `## Unreleased`, in the section that fits:
  `Added`, `Changed`, `Fixed`, `Removed`, `Security`, `Breaking`,
  `Known Limitations`.
- Record what matters to a user, an operator, or the next person deciding
  whether to upgrade. Not every refactor.
- Say what changed and why it mattered, concretely. "Fixed a bug" tells nobody
  anything.
- Call out anything an operator must act on (a new or renamed environment
  variable, a migration, a changed deployment assumption) explicitly, in its
  own entry.
- Exactly one `## Unreleased` section, always at the top. Two of them means the
  next release renames the wrong one.

## Publishing a pre-release

A pre-release is tagged on `dev`. Nothing merges anywhere.

1. Finish the work on `dev` and run the verification below.
2. Rename `## Unreleased` to the version, and open a fresh empty `## Unreleased`
   above it:

   ```text
   ## Unreleased

   ## v1.2.3-alpha.4 - 2026-09-09
   ```

3. Commit that on `dev` and push it.
4. Tag the pushed commit and push the tag:

   ```sh
   git tag -a v1.2.3-alpha.4 -m "v1.2.3-alpha.4"
   git push origin dev
   git push origin v1.2.3-alpha.4
   ```

The tag push runs `.github/workflows/release.yml`. It runs CI (`ci.yml`) on
the tagged commit first and publishes nothing unless it passed; then it refuses
the tag if it is not on `dev` or has no changelog section, builds the
[files](#the-files) on macOS, Windows and Linux, and creates the GitHub Release
with them, marked as a pre-release.

Then install it and use it in a real call. A pre-release nobody ran is a pre-release
that proved nothing.

## Publishing a stable release

A stable version is tagged on `main`, on the merge commit.

1. The version being promoted should already have been through at least one
   pre-release that actually ran somewhere. If it has not, say why in the
   changelog.
2. On `dev`, rename `## Unreleased` to the stable version and push.
3. Merge into `main` with a merge commit, so the tag has something to sit on:

   ```sh
   git checkout main
   git merge --no-ff dev
   git push origin main
   ```

4. Tag the merge commit and push the tag:

   ```sh
   git tag -a v1.2.3 -m "v1.2.3"
   git push origin v1.2.3
   ```

5. Install it from the release page, and check that `hitpad version` says what it should.

## Publishing without CI

A pushed tag publishes only after CI passed on the tagged commit. When CI could
not run (an Actions outage, a spending limit) or failed for a reason that is not
the code, and the release cannot wait, publish the existing tag by hand:

```sh
gh workflow run release.yml -f tag=v1.2.3 -f reason="why CI is skipped"
```

That run skips CI and puts the reason at the top of the GitHub Release, so the
release itself says it was not checked.

## The files

The version comes from `[workspace.package]` in `Cargo.toml`. Change it, and `Cargo.lock`
with `cargo check`, in the commit that names the version in the changelog: the workflow
refuses a tag that says something else.

| File | Made by | On |
|:--|:--|:--|
| `hitpad-<version>.dmg` | `scripts/bundle-macos.sh --universal --dmg` | macOS, for Apple Silicon and Intel |
| `hitpad-<version>-windows-x64-setup.exe`, `-portable.zip` | `scripts/bundle-windows.sh` | Windows, with NSIS |
| `hitpad-<version>-linux-x86_64.tar.gz` | `scripts/bundle-linux.sh` | Ubuntu 22.04, so that it runs with glibc 2.35 and later |

Each has `LICENSES.txt`, put together by `scripts/licenses.py`. The workflow adds
`SHA256SUMS` and `SIGNATURES`, and it never replaces the files of a published release.

**The key of the updates.** An installed hitpad takes an update only with the signature of hitpad on
it. `scripts/sign-update.sh` writes the signatures of all files into `SIGNATURES`; the public half
of the key is `assets/update.pub` and is built into the program. The private half is the secret
`UPDATE_KEY`, the text of a PEM file. Without it the workflow stops before it publishes.

- Keep the secret in the environment `release` of the repository, limited to tags `v*`, with a person who
  has to approve. Whoever has the key and can publish a release runs code on every computer
  with hitpad.
- Keep a copy outside GitHub, which does not show a secret again. With the key lost nobody gets an
  update: each person would have to install a build with a new key by hand.
- To try an update out, build with a key of your own, its public half in `HITPAD_UPDATE_KEY`, sign with
  the same variable set, and serve the files as described below, with `api` and `latest`.

**Signing on macOS.** `scripts/bundle-macos.sh` reads two variables:

| Variable | What it is |
|:--|:--|
| `HITPAD_SIGN_IDENTITY` | The name of a "Developer ID Application" certificate in the keychain. It signs the app, the driver and the image |
| `HITPAD_NOTARY` | How `notarytool` signs in: `--keychain-profile NAME`, or `--key FILE --key-id ID --issuer ID` with a key of App Store Connect. Apple then checks the app and the image, and the answer is stapled to both |

With both, macOS opens a downloaded hitpad without a warning. Without the first the build is
signed for the machine alone (ad-hoc), and macOS opens it only after **System Settings →
Privacy & Security → Open Anyway**. The Windows files have no signature, so SmartScreen warns
about them. As long as that is so, the notes of a release say it.

The workflow sets both from the secrets of the repository, and builds without a signature while
they are not there:

| Secret | What it is |
|:--|:--|
| `MACOS_CERTIFICATE` | The "Developer ID Application" certificate with its private key, a `.p12` in base64: `base64 -i certificate.p12 \| pbcopy` |
| `MACOS_CERTIFICATE_PASSWORD` | The password of that `.p12` |
| `MACOS_NOTARY_KEY` | A key of App Store Connect with the role Developer, the text of the `.p8` |
| `MACOS_NOTARY_KEY_ID`, `MACOS_NOTARY_ISSUER` | Its Key ID and the Issuer ID, from the page where the key was made |

**The scripts that install.** `scripts/install.sh` and `scripts/install.ps1` are read from
`main`, ask GitHub for the newest stable release (or the newest pre-release while there is no
stable one) and need nothing from a release but its files and `SHA256SUMS`. To try them on files
of your own, serve a folder with `download/v<version>/` in it and set `HITPAD_RELEASES` to its
address and `HITPAD_VERSION`. hitpad itself reads `HITPAD_RELEASES` too: a stable build follows
`latest`, which has to lead to `tag/v<version>`, a pre-release reads `api`, a list like the one of
`api.github.com`.

**Pictures.** The icon, the disk image and the starter sounds are in the repository, a build
does not draw them. After a change run `scripts/icon.py`, `scripts/dmg.py` or
`scripts/sounds.py` and commit what they write.

## Rolling back

Do not retag and do not delete a published release. Publish a new patch that fixes what
went wrong, and say in its notes which version to leave.

A version that was published is a fact about what existed. Rewriting it makes
every other record of it wrong.

People have the program on their own machines, so there is no way to roll them back. And they get
a new version within a day, without a press: a stable version that does not start leaves them
without the program that would bring the next one. That is the reason to run a pre-release in real
calls, and to let it update itself once, before the stable tag.

## Verification

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
scripts/i18n.py
scripts/build-driver.sh --check    # macOS
scripts/build-apo.sh --check       # Windows, or Linux with Wine
scripts/check-windows.sh           # Windows, after bundle-windows.sh; needs a machine without hitpad
```

CI runs the same on macOS, Windows and Linux. The tests of the import use ffmpeg and are
skipped without it, so a run without ffmpeg does not verify a release.

For `beta` and stable also, on each system, by a person:

- the file from the release page installs, starts and uninstalls;
- the version before finds this one and installs it by itself (`hitpad update`);
- the first page sets up the virtual microphone, on macOS over the driver of the version
  before as well;
- the other side of a Discord call hears the voice and a sound, and the sound gets quieter
  when the person speaks;
- the library of the version before opens with all its sounds.
