# Messages between the phone and the PC

The one list for the desktop, iPhone and Android app. The desktop app decides it: a phone app that needs something new asks for it there and does not
invent it. When a message changes, this file changes in the same turn. Plan: `docs/plans/2026-12-30-connection-sessions-sync.md`.

Marks: **[now]** in the desktop code today (uncommitted). **[next]** agreed for step 1 to 3, not built. **[draft]** for Sync, built last, may still change.

## Line

- [now] iroh. ALPN `nubi/phone/1`. The phone opens one two-way stream per connection.
- [now] A message is its length (4 bytes, big endian) and then JSON in UTF-8. Phone to PC at most 256 KiB; the PC closes the line on more. PC to phone: accept up to 64 MiB.
- [now] The phone speaks first and must do so within 10 seconds.
- Fields that are not known are ignored, on both sides. Fields that may be missing are treated as missing, not as an error.

## Pairing and coming back

- [now] Code on the PC: `nubi:<key of the PC, 64 hex>:<code, 16 characters>`. Works once, for 2 minutes, 5 wrong tries.
- [now] A fourth part with the PC's addresses: `nubi:<key>:<code>:192.168.1.20:54321,10.0.0.5:54321`. Split at the first three colons only.
  The phone must accept codes with and without it. At most 6 addresses, IPv4.
- [now] First message, new phone: `{"pair":"<code>","name":"My iPhone"}`. Known phone: `{"hello":1}`.
- [now] Answer: `{"ok":true}` or `{"error":"<sentence to show>"}`; after an error the PC closes the line.
- [now] Typed code, for who cannot scan: while a code works the PC also waits at a second key, the SHA-256 of `nubi/code/1:` and the 16 characters. Same ALPN, same `pair` message.
  Answer: `{"ok":true,"pc":"<its real key, 64 hex>","near":[...]}`, then that line ends and the phone uses the real key. Example values: `2026-12-30-iphone-messages.md`.
- [now] The phone's own key and the PC's key stay in the phone's safe storage (keychain, keystore), on this phone only.

## Wi-Fi and internet at once

- [now] The PC sends `{"near":["192.168.1.20:54321"]}` after `{"ok":true}` and again when it changes. It is a message of its own, not part of `view`.
- [next] The phone keeps the last 12 addresses per PC, newest first, and gives all of them to iroh together with the PC's key. iroh looks on the internet at the same moment. No waiting for one before the other.
- [next] An address only helps to find the PC. Who it is, is proven by the key.
- Which way is in use, the phone reads from its own iroh connection. (check: whether the Swift and Kotlin packages show it. If not, hide that line; do not guess.)

## What the PC shows: `{"view":{...}}`

[now] Sent once after `ok` and again whenever something changed (it looks every 0.4 s). Always whole, never a part.

- `pc`: `name`, `locked`, `battery` (percent or null), `charging`
- `agents`: list of
  - `key` (use it in actions), `provider` (`claude` or `codex`), `name`, `folder`, `cwd`, `state`, `activity`, `stuck`, `asked`, `error`
  - `changed_ms`, `started_ms` (milliseconds since 1970)
  - `story`: `[{"text","result","files":[]}]`; `done`: null or `{"message","ended_ms","story","asked"}`; `queue`: `[{"id","text"}]`
  - `can_type`, `has_chat`, `in_terminal` (it asks something that can only be answered at the PC)
  - `request`: null or `{"id","kind","tool","input","created_ms","expires_ms"}`; `kind` is `permission` or `question`
- `usage`: limits per provider, as the desktop app has them. With several Claude accounts only the main one, until the phone apps can tell them apart (`account`)
- [now, `rules` and `unlock` not yet] `can`: `{"allow":true,"start":true,"terminal":false,"stop":true,"rules":true,"unlock":false}`. The switches on the PC, changed only there. `stop` is always true: it has no switch.
  - A switch whose feature the PC does not have yet is missing. Today `rules` and `unlock` are missing.
  - Off or missing: the phone does not offer it. Where a person would look for it, it says that it is turned on at the PC: Connections, then Phone.
  - `allow` off: the phone still shows the command and may deny it; it says "Allow this at the PC".
  - `can` missing altogether is an older PC: `allow` works, the others do not.
  - The PC refuses an action whose switch is off, whatever the phone shows. A switch turned off counts at once, also for an open terminal.
- [now] `phones`: `[{"id","name","seen_ms","this"}]`; `push`: `{"on":true}`, whether this phone is told through ntfy
- [now] `folders`: `[{"id":"f1","name":"recipe-box","path":"C:\\Work\\recipe-box"}]`, only the ones turned on, last used first
- [now] `starts`: see below
- [draft] `sync`: see below

## Actions

[now] `{"id":<number, counts up per line>,"do":"<action>",...}`. Answer: `{"id":<same>,"ok":<value or null>}` or `{"id":<same>,"error":"<sentence to show>"}`.
The screen changes when the next `view` says so, not before. Without a line nothing is sent and nothing is kept for later. After a broken line an action is never sent again by itself.

| `do` | Fields | |
|---|---|---|
| `tell` | `key`, `text` (up to 4000 characters) | [now] |
| `untell` | `key`, `task` | [now] |
| `allow` | `request` | [now] proof first |
| `deny` | `request` | [now] |
| `answer` | `request`, `answers`: `{"<question>":"<answer>"}` | [now] |
| `chat` | `key`, `before` (optional) | [now] answers `{"lines":[{"kind","text","output","failed"}],"older":<number or null>}`; send `older` as `before` for the part above |
| `lock` | | [now] |
| `remove-phone` | `phone` (its `id`) | [now] proof first; may be this phone |
| `push` | `topic` (`nubi-` and 26 small letters and digits), `kinds` (`needs`, `done`, `limit`, `battery`); without `topic`: off | [now] the PC tells ntfy.sh one of four fixed sentences, only while this phone is not connected |
| `start` | `folder` (its `id`), `who` (`claude` or `codex`), `text` (1 to 4000 characters) | [now] proof first; answers `{"start":<number>}` |
| `trust` | `start` | [now] always refused: Nubi cannot see that question, so the state `trust` never comes |
| `forget-start` | `start` | [now] takes a failed one off the list |

- **Proof first:** the phone asks for Face ID, fingerprint or the phone's passcode right before it sends. The PC cannot check this, so the phone must never skip it.
- [now] Slow actions run beside the others, so answers can come in another order: go by `id`. At most 6 at once.
- [now] Everything else in `docs/plans/2026-12-30-iphone-messages.md` works as written there, except unlocking and sync. `stop` has no switch on the PC.
- There is no "always allow". The PC refuses it.

### Starting an agent [now]
`starts`: `[{"id":3,"folder":"f1","who":"claude","state":"starting","why":"","key":null}]`
- `state`: `starting`; `trust` (it asks whether the folder is trusted); `running` (`key` is the new agent: open it); `failed` (`why` is the sentence to show, the phone keeps the text).
- One at a time; a second `start` meanwhile gets an error. `running` goes off the list after 60 seconds.
- Codex probably reports nothing before its first message. Then the start ends as `failed` after 30 seconds and says to give it the task at the PC. Not tried yet.

## Sync [draft], last. Phone apps: build with sample data only.

`sync`: null when it is not set up, else
`{"state":"ok|working|offline|signin","changed_ms":0,"pcs":[{"name","state","seen_ms","this"}],"rules":2,"notes":24,"projects":5,"skills":9,"joins":[{"id","name","code"}],"clashes":[{"id","name","versions":[{"pc","changed_ms","text"}]}]}`

| `do` | Fields |
|---|---|
| `sync-files` | `kind` (`rules`, `memory`, `skills`); answers the list with `id`, `name`, `project`, `changed_ms` |
| `sync-file` | `file`; answers `{"text","version"}` |
| `sync-save` | `file`, `text`, `version`; needs `can.rules`; proof first; refused when the file changed meanwhile |
| `sync-choose` | `clash`, `use` (index in `versions`, or `"both"`) |
| `sync-join` | `join`, `yes` (true or false); proof first |

Never sent to a phone: keys, sign-ins, the recovery code.

## Decided by the owner (2026-12-30)

- Starting agents is on from the start. The phone may change `CLAUDE.md`. Everything that could do harm has its own switch on the PC (`can`).
