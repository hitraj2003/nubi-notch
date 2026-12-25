# nubi-app

The Nubi program: the notch, the Agents window, the settings window, the tray icon and the updater.
It is drawn with Slint's software renderer. Sessions, usage and settings come from `nubi-core`.

## Run a development copy

```powershell
./scripts/dev-live.ps1
```

This starts Nubi with `--dev`. The development copy has its own settings, pipes and single-instance
lock, so it runs beside the installed one. It never installs hooks, changes the start entry or
updates itself. Saved changes in `ui/` show up without a rebuild; Rust changes need a restart.

| Setting | What it does |
|---|---|
| `NUBI_DEV_DATA_DIR` | Folder for the development settings. Default: `%APPDATA%/nubi-dev` |
| `NUBI_DEV_NAME` | Lets a second development copy run beside the first |
| `NUBI_DEV_UPDATE_NOTICE=on` | Shows a sample update card. `off` shows the one for manual updates |
| `NUBI_TRACE_FRAMES=1` | Logs animation timing |
| `--exit-after=N` | Closes the development copy after N seconds |

## Start options

| Option | What it does |
|---|---|
| `--settings` | Opens the settings window |
| `--agents` | Opens the Agents window |
| `--launcher` | Opens the window that starts Claude or Codex in a folder |
| `--diag` | Prints usage and connection status, without tokens |

`--hook` and `--statusline` are for Claude Code and Codex. They run without a window.

## Where things are

| Path | What is in it |
|---|---|
| `ui/notch.slint` | The notch and its tabs |
| `ui/agent-view.slint`, `src/notch/` | Sessions, requests and questions |
| `ui/watch.slint`, `src/watch.rs` | The Agents window |
| `ui/controls.slint`, `src/controls/` | Controls: tiles, layout and the Windows switches behind them |
| `ui/media.slint`, `src/media/` | Music tab, sound output and lyrics |
| `ui/tools.slint`, `src/tools/` | Tools tab |
| `ui/panel.slint`, `src/panel_*.rs` | Settings window |
| `src/surface.rs`, `src/backdrop.rs` | What the notch is made of, and the see-through effects |
| `src/shape.rs`, `src/spring.rs`, `src/motion.rs` | Outline and movement |
| `src/update_transport.rs`, `src/updater.rs` | Signed updates |
| `vendor/i-slint-renderer-software` | Slint's renderer with Nubi's changes, listed in `NUBI-PATCH.md` |

## Tests

```powershell
cargo test -p nubi-app
```

Many tests draw a real window off screen and click through it. They save pictures in
`target/native/`, so you can look at the result. Tests never touch your own settings.
