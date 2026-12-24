# Security Policy

## Supported Versions

Security fixes are applied to the latest released hitpad version. Before `v1.0.0`,
upgrading to the newest pre-release or stable tag may be required.

## Reporting A Vulnerability

Please do not open a public issue for a suspected vulnerability.

hitpad hears your microphone. On macOS it installs a driver and on Windows an effect of the
microphone, both with the rights of an administrator and loaded by the audio service of the
system. Each of these counts as a vulnerability:

- a way to make the part of hitpad that runs as an administrator run or install anything but the
  driver or the effect hitpad was built with;
- a way to crash or take over the audio server of macOS through the driver, or the audio
  engine of Windows through the effect or the memory it shares with hitpad;
- a way for another account of the computer, or for a page in a browser, to send commands
  to hitpad through its socket or, on Windows, its local port;
- a sound or video file that runs code or writes outside hitpad's folder when it is
  imported;
- a way to make hitpad install an update that is not signed with its key, or an older version in
  place of a newer one;
- a way to make hitpad send the voice anywhere but to the devices chosen in it, or keep a
  recording of it.

VB-CABLE, which hitpad can use on Windows, is a separate program: report its faults to
[VB-Audio](https://vb-audio.com/Cable/).

Report it privately through GitHub:
[Security → Report a vulnerability](https://github.com/asterfield-dev/hitpad/security/advisories/new)
on `asterfield-dev/hitpad`. Only you and the maintainers see the report. If the
form does not open for you, open an issue titled "Security contact" with no
details in it, and a maintainer will reach you privately. Include only the
minimum reproduction details needed to investigate, and no recordings of other
people.

We will acknowledge a report, assess affected versions, coordinate a fix, and
publish an advisory when disclosure is safe.

## What hitpad Does With Your Data

- Sounds and settings stay in one folder on your computer. [Where it
  is](docs/architecture.md#storage).
- hitpad goes online only for updates. Once a day it asks github.com for the number of the newest
  version, and downloads it when there is one. It sends nothing about you or your computer: GitHub
  sees the address of your network, as with any download. Settings → App → Updates turns it off.
- On Windows hitpad listens on 127.0.0.1 for its own commands and asks for a token. Links open in
  your browser.
- The microphone is mixed as it comes in and is not written to disk.
