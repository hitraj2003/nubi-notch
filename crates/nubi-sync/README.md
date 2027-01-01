# nubi-sync

Keeps the rule files, memory and skills of Claude and Codex the same on all PCs of one person, through that person's own private GitHub repository.
This is the core only: no interface, no real GitHub, not wired into the app. **Not reviewed by anybody but its author so far. Do not use it with real files before that.**

| File | What |
|---|---|
| `places.rs` | what may be synced, where it lies, links, passwords, writing a file safely |
| `seal.rs` | locking, signing, recovery code |
| `pcs.rs` | the list of PCs, joining, recovery |
| `merge.rs` | putting two texts together |
| `store.rs` | `Remote`, and `Pretend`: a repository in memory |
| `engine.rs`, `engine/` | one PC: `round(now)`, the person's answers, what the screens show |

## What lies in the repository

| Path | Content | Who can read it |
|---|---|---|
| `pcs/00000001`, `…2` | list of PCs: public keys, names (locked), the person's key locked for each PC. Signed | keys and number of PCs: everybody |
| `pcs/spare` | hash of the first record, signed with the recovery code | everybody |
| `state` | list of all files: names, folders, versions, hashes. Signed, locked | the person's PCs |
| `files/<random>` | one file each. Locked | the person's PCs |
| `join/<id>/ask`, `offer`, `reveal` | only while a PC joins | everybody; the PC's name is locked |

Format `nubi-sync/1`. The name is part of every signature, derived key and hash. A signed file is: `nubi-sync/1\n`, id of the PC (32 letters), signature (64 bytes), content.
Before anything is hashed, signed or used to derive a key, its parts are joined by `pack`: each with its length in front, the purpose first.

- Locking: XChaCha20-Poly1305 with 24 random bytes. The purpose, the family and the file's id are bound to it.
- For one PC: X25519 with a key made for this one message, then HKDF-SHA256, then XChaCha20-Poly1305. The signature around it says who sent it.
- Signing: Ed25519, checked with `verify_strict`.
- The person's key is 32 random bytes and has a number (`epoch`). Files, the state and names use keys derived from it.
- Content is filled up to the next 1024 bytes, so sizes show only roughly.
- On the PC, keys and memory are encrypted by Windows for this Windows user (`nubi_core::inbox::keys`). Copies (`backup`) and the last common texts (`base`) lie next to it unencrypted, like the files themselves.

## Against whom

The attacker can read and write the whole repository: GitHub itself, a thief of the sign-in, a collaborator, a removed PC.

| He tries | What happens |
|---|---|
| read files or names | he sees only number, rough size, time and account of changes |
| change or exchange a file, write as another PC | refused: signature, then the hash in the signed state |
| offer an older state or a shorter list of PCs | refused: every PC remembers the newest change of each PC (`seen`) and the newest list (`trust`) |
| show two PCs two different histories | noticed as soon as one of them sees a change of the other: its own newest change is missing in it |
| put a PC on the list | refused: each record is signed by a PC of the record before, and names its hash |
| get in while somebody joins | the codes differ, see below |
| lead a new PC, or one with the recovery code, to his own files | the codes differ; or `pcs/spare` does not fit |
| read on after he was removed | new key, everything is locked again, records without that are refused |

**Not covered.**

- He can delete or damage the repository. Nubi then refuses and changes nothing, but sync stands still until somebody restores the last good commit on GitHub.
- A removed PC keeps what it had, and can read old versions in the history of the repository. If it also writes there, a PC that was off since *before* the removal
  can be shown a list in which the removed PC goes on. A PC that has seen the removal cannot.
- After recovery, and only then, there is nothing to compare with: a cut-off end of the history is not noticed.
- Whoever controls an approved PC, or the Windows user on it, can change the rules on all PCs. The rules steer Claude, so this matters.
- The recovery code opens everything together with access to the repository. There is no way to change it yet.

## Why joining needs three messages

The code has 12 letters, that is 60 bits. It is compared by a person, so it cannot be much longer.

If the code were only a hash of both public keys, an attacker in the middle would need a pair (his key for the old PC, his key for the new PC) for which both screens show the same code.
He can try both sides at home: with about 2^30 keys on each side there is a match. An ordinary PC can do that.

So each side adds a random number, and nobody sees the other's number before his own part is fixed:

1. `ask`: the new PC sends its public keys and a **promise**, the hash of keys, name and its random number.
2. `offer`: an old PC answers this exact `ask` (its hash is in the signed offer) with a new random number, and says where the list of PCs and the changes stand.
3. `reveal`: the new PC first stores the offer, then tells its number. It never takes a second offer, also not after a restart.

The code is the hash of `ask`, `offer` and the revealed number.

- Towards the old PC, the attacker must fix his keys and his promise before he sees the old PC's number. The promise allows one opening only.
- Towards the new PC, he must fix his offer before he sees the new PC's number, which the promise hides.

So whichever side he finishes first, the other code is a throw of the dice for him: one chance in 2^60 for each try, and each try is a commit that a PC has to answer, at most three at a time and for one hour.
Both sides need a yes. Without it the old PC gives away no key, name or file, and the new PC neither sends nor writes files.

## What happens to the files

- Order: read and check everything, send, then write here. What was sent is written down before (`sent`), so a lost answer or a power cut does no harm.
- Writing: new file beside the old one, flushed, then renamed. Just before, the old one is opened so that nobody else can write, compared with what was read, and copied to `backup` for 30 days.
  An editor that *replaces* the file in the moment between comparing and renaming (well under a millisecond) would lose that one save. The copy has the text before it.
- A deleted file goes on the other PCs too, after a copy. More than 20 at once ask on the PC where they were deleted, not again on the others.
- A link is never followed or replaced. A link in the way means: this file has no place here, and it does not count as deleted. The same for a folder that is missing as a whole.
- A file with a second name (hard link) is read, not written.

## What a reviewer should check

1. `seal.rs`: every label is used for one purpose; nonces are random; `unchecked` is only used where a hash or the code proves the file.
2. `pcs.rs` `follow` and `Roster::allows`: can a record get in that no PC on the list signed? Can a PC go without a new key?
3. `pcs.rs` joining and `engine/members.rs` `join_round`, `guests`, `answer`: the reasoning above, and that the offer is on the disk before `reveal` is sent.
4. `engine.rs` `fetch`: nothing is stored or used before all checks are done. `seen` never goes back.
5. `places.rs` `allowed` and `place`: a name from another PC must never lead out of the allowed folders.
6. `places.rs` `put` and `engine.rs` `plan`: is there a way to lose a text without a copy?
7. `places.rs` `secrets` is a help, not a guarantee. It finds common keys and `password: …`, not every secret.

## Tests

`cargo test -p nubi-sync --lib`. Two or three pretend PCs in temp folders and a pretend GitHub in memory. They never touch `~/.claude`, `~/.codex` or `~/.agents`, and never go online.
