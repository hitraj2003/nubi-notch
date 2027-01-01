<div align="center">

<img src=".github/assets/logo.png" width="72" alt="Nubi logo">

# Nubi Notch

**A notch for Windows that watches Claude Code and Codex for you.**

See what every agent is doing, approve commands, answer questions and check your usage limits,
without leaving the window you are in.

[![Latest release](https://img.shields.io/github/v/release/hitraj2003/nubi-notch?label=download&color=f5c842)](https://github.com/hitraj2003/nubi-notch/releases/latest)
[![Windows 11](https://img.shields.io/badge/Windows-11-0a84ff)](#install)
[![Built with Rust](https://img.shields.io/badge/built%20with-Rust-b7410e)](#build-from-source)
[![MIT license](https://img.shields.io/badge/license-MIT-34c759)](LICENSE)

[**Download for Windows**](https://github.com/hitraj2003/nubi-notch/releases/latest) ·
[**Android**](https://github.com/hitraj2003/nubi-android/releases/latest) ·
[**iPhone**](https://github.com/hitraj2003/nubi-ios/releases/latest) ·
[What it does](#what-it-does) ·
[What may come next](#what-may-come-next) ·
[Questions](#questions) ·
[Report a problem](https://github.com/hitraj2003/nubi-notch/issues/new/choose)

<img src=".github/assets/hero.webp" width="820" alt="Nubi notch at the top of a Windows screen: a Claude Code session asks which database to use, with three answers to pick from">

</div>

## What is Nubi?

Nubi is a free, open-source Windows app for people who run **Claude Code** or **Codex CLI** in a
terminal. It puts a small notch at the edge of your screen, in the spirit of the Dynamic Island.
Closed, it shows how much of your usage limit is gone and whether an agent is working. When an
agent finishes, gets stuck or needs an answer, the notch tells you, and you can reply right there.

It is one native program written in Rust. No browser engine, no account, no admin rights.

## What it does

### Answer agents without switching windows

Claude Code or Codex asks to run a command: press **Allow** or **Deny** in the notch. Claude asks
a question: pick an answer, or type your own if you turn that on in Settings. If you do nothing,
the terminal asks you as usual.

<img src=".github/assets/allow.webp" width="720" alt="Approving a Claude Code command from the Nubi notch with Allow and Deny buttons">

### See every agent at once

The Agents window (`Ctrl+Alt+A`) lists each terminal with its last steps. Color and motion show
who is working, stuck, finished or waiting for you.

<img src=".github/assets/agents.webp" width="720" alt="Nubi Agents window listing Claude Code and Codex sessions: one needs approval, one may be stuck, two are working, one is finished">

### Know if your limit will last

The Usage tab starts with the limit that ends your work first. Once it is clear that it won't
last, it says around when it runs out. Below it are the 5-hour and weekly limits for Claude and
Codex, with a line of how you got there.

<img src=".github/assets/usage.webp" width="720" alt="Claude Code and Codex usage limits in Nubi with a forecast until the next reset">

### Tell others what you did today

The **Daily summary** in Tools collects your day from your sessions and Git commits on this PC. Untick
what should stay out, then your own Claude or Codex writes the text: bullets, paragraphs, a standup,
a chat message, an email, or your own style. Copy it and you are done. Pick a time in Settings if you
want Nubi to offer it every day.

### Control the PC from the same place

Wi-Fi, Bluetooth, volume, brightness, sound output, night light, screenshots and more, as tiles
you can arrange. Add your own apps as tiles and open them from there. The Music tab has playback
controls and lyrics.

<img src=".github/assets/controls.webp" width="720" alt="Windows quick controls in the Nubi notch: Wi-Fi, Bluetooth, volume and brightness tiles">

### Small tools, one click away

Clipboard history, timer, stopwatch, focus timer, note, calculator, converter, color picker, file
shelf, keep awake, auto-lock and a system monitor.

<img src=".github/assets/tools.webp" width="720" alt="Calculator in the Tools tab of the Nubi notch">

### On your phone

See your agents, answer them and check your limits from your phone, over an encrypted line to your
PC. This is an early version.

- **Android**: download the app from its [latest release](https://github.com/hitraj2003/nubi-android/releases/latest).
- **iPhone**: not in the App Store yet. Download the `.ipa` from its [latest release](https://github.com/hitraj2003/nubi-ios/releases/latest) and install it with Sideloadly and your own Apple ID. The [steps](https://github.com/hitraj2003/nubi-ios#install) are on its page.

Then open Nubi's settings on the PC, go to **Connections**, turn on **Phone** and press **Show the code**.

### Make it yours

Put the notch on any edge of any monitor, or let it follow the screen you are using. Pick a light
or dark look, an accent color and one of nine surfaces, from solid black to see-through.

## Install

1. Download `nubi-<version>-setup.exe` from the
   [latest release](https://github.com/hitraj2003/nubi-notch/releases/latest) and run it. It
   installs for your Windows user only.
2. The installer is not code-signed yet, so Windows SmartScreen may stop it. Choose
   **More info**, then **Run anyway**.
3. Open Nubi's settings from the tray icon, go to **Connections**, and turn on Claude, Codex or
   both. For Codex, also run `/hooks` once inside Codex to trust them.

Nubi looks for new versions by itself and asks before it installs one. You can turn that off in
Settings > General.

## Shortcuts

| Keys | What happens |
|---|---|
| `Ctrl+Alt+A` | Open the Agents window |
| `Ctrl+Alt+D` | Do not disturb, on or off |
| `Ctrl+Shift+T` | Open Claude or Codex in the folder you have open |

You can change all three in Settings, and add one there that opens the notch with the keyboard.

## What may come next

These are ideas we are working towards. They have no dates, and some may change or be dropped.

**For your phone**

- **Nubi for iPhone in the App Store**: today you install it from your computer, and with a free Apple ID again every 7 days.

**For the notch**

- **Better lyrics**: lyrics that stay in time with music videos that have a long intro or outro.
- **Lighter**: a smaller download that uses less memory.

Is something missing? [Suggest a feature](https://github.com/hitraj2003/nubi-notch/issues/new?template=feature_request.yml).

## Questions

### Does Nubi work with both Claude Code and Codex?

Yes. It shows sessions, approvals and usage limits for both. Questions with answers to pick from
work for Claude Code only, because Codex has no documented way to answer them from outside.

### Does Nubi send my code or prompts anywhere?

No. Sessions, clipboard history and notes stay on your PC. Nubi goes online to read your usage from
Anthropic and OpenAI, to look for updates on GitHub, and to find song lyrics on lrclib.net. You can
turn off lyrics and automatic downloads.

Two things go to your own Claude or Codex, and only when you ask: what you ticked for a daily summary,
with its text and your style example, and your description when you let AI fill in a bug report.

For the daily summary, Nubi keeps a note of each finished turn on your PC for 90 days. You can turn
that off in Settings.

### What happens if Nubi crashes?

It writes a few facts about the crash to a file on your PC. At the next start it asks once whether you
want to report it. You see the whole report first, and nothing is sent by itself.

### Where do the usage numbers come from?

Claude's limits come from the status line Claude Code gives to Nubi, and from Anthropic's usage
endpoint when no session has reported for a while. Codex limits come from OpenAI's usage endpoint,
with Codex's own sign-in. Nubi only reads your sign-in and sends it to nobody else. If you already
had a status line, Nubi keeps showing it.

### What if Nubi is closed or something goes wrong?

Claude Code and Codex carry on in the terminal as if Nubi were not there.

### Does it keep my clipboard history?

Only in memory. The list is cleared when Nubi closes and when the PC goes to sleep. Clips you pinned
stay through sleep.

### What does it change on my PC?

It adds entries to `~/.claude/settings.json` and `~/.codex/hooks.json` when you connect an agent,
and keeps a backup beside each file (`*.json.nubi.bak`). Disconnecting removes only Nubi's entries.

### Is there a macOS or Linux version?

No. Nubi is a Windows app. It is built and tested on Windows 11.

## Security

Agents talk to Nubi over a Windows pipe that only your user and the system can open. Connections
from the network are refused, and so is any program other than Nubi and its helper. A request larger
than 32 KB is not shown and can't be approved from Nubi.

## Build from source

You need Rust stable, the Visual Studio 2022 C++ build tools and NSIS.

```powershell
cargo build --workspace
cargo test --workspace
./scripts/dev-live.ps1                 # development copy with its own settings
./scripts/build-native-installer.ps1   # installer in target/native-size/
nubi.exe --diag                        # usage and connection status, no tokens
```

| Folder | What is in it |
|---|---|
| `crates/nubi-app` | The app: notch, Agents window, settings, updater ([notes](crates/nubi-app/README.md)) |
| `crates/nubi-core` | Sessions, usage, settings and the pipe |
| `crates/nubi-hook` | The small helper that Claude Code and Codex call |
| `ui`, `spikes` | The earlier web version and prototype, kept for the tests that compare with them |

<details>
<summary>Releasing a new version</summary>

1. Set the same `version` in the `nubi-app`, `nubi-core` and `nubi-hook` manifests and commit.
   Put `[skip ci]` in the commit message to build on your own PC instead of on GitHub.
2. Run `./scripts/build-native-installer.ps1`.
3. Set `TAURI_SIGNING_PRIVATE_KEY` and run `./scripts/sign-native-candidate.ps1`. It signs the
   installer and writes `latest.json` in `target/native-size/signed-candidate/`.
4. Check the signature:
   `cargo test -p nubi-app update_transport::tests::signed_native_candidate -- --ignored --exact`
   with `NUBI_NATIVE_UPDATE_CANDIDATE` set to that folder.
5. Push the tag and create a release with the installer, its `.sig` and `latest.json`. Installed
   copies update after the release is published.

Without `[skip ci]`, pushing the tag makes `.github/workflows/build.yml` do steps 2 to 4 and
create a draft release.

</details>

## License

Nubi is [MIT licensed](LICENSE). Parts made by others are listed in
[THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md). Claude is a trademark of Anthropic, and Codex and
OpenAI are trademarks of OpenAI. Nubi is an independent project and is not made or endorsed by them.

<a href="https://slint.dev"><img src="https://raw.githubusercontent.com/slint-ui/slint/master/logo/MadeWithSlint-logo-whitebg.png" height="48" alt="Made with Slint"></a>
