# Third-party notices

Nubi is MIT licensed, see `LICENSE`. These parts come from, or are based on, other projects.
Full license texts are in [`third_party/`](https://github.com/hitraj2003/nubi-notch/tree/main/third_party).

| Project | License | What Nubi uses | Where |
|---|---|---|---|
| [Slint](https://slint.dev) 1.18 | Slint Royalty-free License 2.0, © SixtyFPS GmbH | The toolkit that draws the interface, with small changes to its software renderer | `crates/nubi-app/vendor/i-slint-renderer-software` |
| [Lucide](https://github.com/lucide-icons/lucide) | ISC, © Lucide Icons and Contributors; parts MIT, © Cole Bemis | Shapes of the line icons | `crates/nubi-app/ui/`, `crates/nubi-app/assets/` |
| [lobehub/lobe-icons](https://github.com/lobehub/lobe-icons) 1.95.0 | MIT, © 2023 LobeHub | The Claude and OpenAI marks. They are trademarks of Anthropic and OpenAI, used only to name the product shown. | `crates/nubi-app/assets/claude.svg`, `codex.svg`, `ui/glyphs/` |
| [Kokonut UI](https://github.com/kokonut-labs/kokonutui) | MIT, © 2025 kokonutUI | Bell shape and swing (Bell Button 1.0.0), tool dock hover (Tool Dock 2.0.0) | `crates/nubi-app/src/icon_frames.rs`, `crates/nubi-app/ui/icons.slint` |
| [vinzdg/codenotch](https://github.com/vinzdg/codenotch) | MIT, © 2026 Vinz | Outline of the notch, how it folds, and where Claude and Codex usage is read | `crates/nubi-app/src/shape.rs`, `crates/nubi-core/src/usage.rs`, `ui/island.*` |
| [Terryxxx/Navi](https://github.com/Terryxxx/Navi) | Apache-2.0 | Look and timing of the alerts, status icons. Changed: Nubi's own motion, sounds and content. | `crates/nubi-app/src/alerts.rs`, `crates/nubi-app/ui/alert.slint`, `ui/overlay.*` |

The Rust libraries Nubi is built with are listed in `Cargo.lock`, each under its own license.

## Fonts

- JetBrains Mono, Copyright 2020 The JetBrains Mono Project Authors. SIL Open Font License 1.1,
  full text in `crates/nubi-app/assets/OFL-JetBrainsMono.txt`.
- Geist, Copyright 2023 Vercel, in collaboration with basement.studio. SIL Open Font License 1.1,
  full text in `crates/nubi-app/assets/OFL-Geist.txt`. Nubi Figures is Geist with its
  equal-width digits as the default ones.
