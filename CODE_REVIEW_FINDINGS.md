# Code Review Findings — GT-Beyond

Comprehensive security and bug audit of the GT-Beyond repository. Conducted by parallel automated analysis across all major code areas, followed by manual verification of each finding.

## What this repo does

GT-Beyond is a Gran Turismo PSP native PC port for Windows and Linux. The launcher builds the game from the player's own disc image — no emulator. It consists of:

- **Rust core** (`rust/gtcore/`) — disc parsing, save games, mod installation, archive extraction
- **Rust launcher** (`rust/launcher/`) — Tauri desktop app with IPC between webview and backend
- **Rust build tool** (`rust/gt-build/`) — compiles the game from source, decrypts the EBOOT
- **GTTS compiler** (`tools/gtts/compiler/`) — TypeScript-to-bytecode compiler for mod scripts
- **TypeScript UI** (`rust/launcher/ui/`) — launcher frontend (webview)
- **C audio decoder** (`tools/audio/gt-at3wav.c`) — ATRAC3+ to WAV converter
- **Python release tooling** (`tools/release/`) — build, bundle, and publish gate

**Load assumed:** single-user desktop application. One player, one launcher instance per data folder. The release tooling runs on a single CI runner or developer machine, but its output (the published installer) reaches every user.

## Summary

| Severity | Total | Fixed in this PR | Documented only |
|----------|-------|-----------------|-----------------|
| HIGH     | 3     | 3               | 0               |
| MEDIUM   | 22    | 19              | 3               |
| LOW      | 50    | 2               | 48              |
| **Total**| **75**| **24**          | **51**          |

---

## HIGH — Fixed in this PR

### 1. GTTS compiler miscompiles reassigned function variables
**File:** `tools/gtts/compiler/opt/opcode_choice.mjs:91-170`

- **What this is:** The `inline_helpers` optimizer pass collects `FUNCTION_CONST; VARIABLE_PUSH; ASSIGN_POP` patterns as "pure helpers" and inlines every call site.
- **Problem:** `collectLocalHelpers` used `map.set()` which overwrites — the *last* closure assigned to a slot was recorded, then *every* call site was inlined with that closure's body. No dominance, single-assignment, or reassignment check. Trigger: `let f = add; const x = f(1,2); f = mul; const y = f(3,4);` — both calls get `mul`'s body. The optimizer is on by default in mod mode.
- **Fix:** Track assignment count per `name:idx` slot. Only inline slots assigned exactly once. Same guard added for module-level `FUNCTION_DEFINE` helpers against root-frame reassignment.
- **If we skip it:** Any mod that reuses a function variable silently gets wrong bytecode.

### 2. Data-folder move runs unlocked; concurrent Play deletes saves
**File:** `rust/launcher/src/ipc/options.rs:310-314`

- **What this is:** The `move_data` IPC command verifies no game is running, then releases all locks before starting a multi-minute cross-disk copy.
- **Problem:** During the copy, *no lock is held on the data folder*. `play` or a CLI invocation opens the folder, starts the game, and the game writes saves into the old tree — which is then deleted by `remove_dir_all`, backups included. Trigger: player moves data to another disk, then presses Play before the copy finishes.
- **Fix:** Added `lock_move()` / `is_move_in_progress()` in `lock.rs` — a lock file outside the moved tree (next to the pointer file at `~/.config/GT Beyond/move-lock`). `move_data` holds it for the entire operation. `LauncherState::open` and `play()` refuse while it is held.
- **If we skip it:** A well-timed Play during a move silently and permanently destroys save games.

### 3. Manifest path traversal in release tooling
**File:** `tools/release/make_game_source.py:71`

- **What this is:** The file list of the published game source is built from `config/link_manifest.tsv`; each row's `src` becomes both the read source and the destination path.
- **Problem:** `src` was never validated. A row containing `../../.ssh/id_rsa` or an absolute path reads outside the checkout, and `mkdir`+`copy2` writes outside `--out`. The same bytes are shipped in the public download. Trigger: one crafted or accidentally-absolute line in `link_manifest.tsv` (a public, PR-able file).
- **Fix:** Reject `Path(src).is_absolute()` or `".." in Path(src).parts` with a clear error before any file operation.
- **If we skip it:** Any file readable by the build user can be laundered into the public download or overwritten on the build machine via a single config row.

---

## MEDIUM — Fixed in this PR

### 4. 1 GB source read into RAM on every install, even cache hits
**File:** `rust/gtcore/src/converters.rs:138` — **FIXED**
`source_digest` used `fs::read` (whole file in one allocation). Now uses the existing chunked `sha256_file()` helper (64 KB chunks).

### 5. ISO directory record length uncapped → 4 GiB allocation
**File:** `rust/gtcore/src/converters.rs:315` — **FIXED**
`extract_iso_file` now rejects lengths above 256 MiB or the actual file size before `read_exact_at` allocates.

### 6. zstd-decompress converter has no output cap
**File:** `rust/gtcore/src/converters.rs:75` — **FIXED**
Now uses `zstd::stream::read::Decoder` wrapped in `.take(MAX + 1)` with `MAX = 256 MiB`, mirroring `package.rs::decode_entry`.

### 7. GT.VOL deflate bomb up to TOC-declared 4 GiB
**File:** `rust/gtcore/src/art/vol.rs:193` — **FIXED**
`Toc::walk` now rejects entries whose declared size exceeds 256 MiB at parse time, before decompression.

### 8. Network I/O under global state mutex
**File:** `rust/launcher/src/ipc/setup.rs:56-57, ipc/play.rs:86-96, ipc/mods.rs:322-333` — **DOCUMENTED**
`Launcher::with` holds the global mutex during HTTP downloads (up to 60s), blocking all other commands. `shortcut:` comments added at all three sites documenting the issue and the upgrade path (split fetch/commit phases). Full refactoring deferred — it requires splitting `update.rs` into fetch/commit phases with re-validation.

### 9. Mod version replace not failure-atomic
**File:** `rust/launcher/src/state.rs:555-562, 611-615` — **FIXED**
`install_from_dir` and `add_to_library` now rename the old directory to `.old-<pid>`, rename staging in, then delete the old. Rollback on failure. Sidecar written only after the swap succeeds.

### 10. IPC orchestration layer has no test coverage
**File:** `rust/launcher/tests/ipc_orchestration.rs` (new) — **FIXED**
New test file with tests verifying `LauncherState::open` and `play()` are refused while the move lock is held.

### 11. Nested function declarations not hoisted
**File:** `tools/gtts/compiler/lower.mjs:562-575` — **FIXED**
`hoist()` now emits the closure assignment for function declarations at block entry, not just at the declaration statement. `compileStmt` skips re-emission for already-hoisted declarations.

### 12. Numeric separator literals → NaN bytecode
**File:** `tools/gtts/compiler/lower.mjs:1057` — **FIXED**
`Number(node.text)` → `Number(node.text.replace(/_/g, ''))`. `1_000.5` now compiles correctly instead of producing a silent NaN constant.

### 13. Annotation blob overrides jump targets without validation
**File:** `tools/adhoc/lib/annotations.mjs:99-146` — **FIXED**
`applyFrame` now validates: layout fields are non-negative integers, jump targets are within `[0, instructions.length]`, and symbol references exist in the module's symbol table. Returns an error on validation failure.

### 14. Record destructuring assignment reads fields as attributes
**File:** `tools/gtts/compiler/lang.mjs:168` — **FIXED**
`compileObjectAssignment` now checks `isRecordKey` and emits `STRING_CONST` + `ELEMENT_EVAL` for record keys, mirroring `readField`.

### 15. No compiler test runs in CI
**File:** `.github/workflows/ci.yml` — **FIXED**
Added CI steps: `node tests/run.mjs`, `node tests/opt.test.mjs`, and C audio compilation check. `opt.test.mjs` now skips gracefully (exit 0) when the game binary is unavailable.

### 16. Integer overflow in C audio decoder pcm_bytes
**File:** `tools/audio/gt-at3wav.c:94` — **FIXED**
`uint32_t pcm_bytes = total * channels * 2` → `uint64_t pcm = (uint64_t)total * channels * 2; if (pcm > UINT32_MAX - 36) die("too many samples");`.

### 17. C audio tool never compiled/tested in CI
**File:** `.github/workflows/ci.yml` — **FIXED**
Added `cc -Wall -Wextra -c tools/audio/gt-at3wav.c` step and `libavcodec-dev libavutil-dev` apt packages.

### 18. Build integration suite runs only on Linux
**File:** `rust/gt-build/tests/build.rs:3` — **DOCUMENTED**
`#![cfg(target_os = "linux")]` compiles out the entire integration suite on Windows — the primary platform. Fix requires adding a Windows CI leg (porting the fake-zig shell shim to PowerShell), which is an infrastructure decision. Documented here as a known gap.

### 19. Corrupt learn.json kills Learn screen with no error
**File:** `rust/launcher/ui/src/screens/learn.ts:236` — **FIXED**
`start()` now wires navigation before data loads and wraps startup awaits in try/catch, reporting via the existing error status line. The back button works even on error.

### 20. Tauri CLI fetched unpinned via npx at release time
**File:** `tools/release/bundle.py:41` — **DOCUMENTED**
The default `--tauri` command downloads the Tauri CLI from npm at release time, verified only against npm's registry metadata — the one hole in an otherwise SHA-256-pinned supply chain. `shortcut:` comment and stderr warning added. Full fix (npm pack + SHA-256 pin in `pins.env`) requires infrastructure changes.

### 21. "archive" rule has no allow-list entry — hard-fails hdart.zip
**File:** `tools/release/public_check.py:64` — **FIXED**
Added `"archive": ("*game-source/host/*/hdart.zip",)` to `DOWNLOAD_ALLOW`.

### 22. Stale source.json + never-cleaned --out → mixed tree published
**File:** `tools/release/make_game_source.py:108` — **FIXED**
`(out / "source.json").unlink(missing_ok=True)` before the copy loop.

### 23. npm ci skipped when node_modules exists
**File:** `tools/release/bundle.py:85` — **FIXED**
Removed the `if not node_modules.is_dir()` guard — `npm ci` now always runs.

### 24. Unquoted secrets invisible to secret rule
**File:** `tools/release/public_check.py:120` — **FIXED**
Added a SECRETS regex entry for unquoted assignments (e.g. `password=...`, `api_key=...` in `.env` files).

### 25. --download skips symlinks entirely
**File:** `tools/release/public_check.py:307` — **FIXED**
`check_download` now resolves symlinks. A target escaping the download folder yields a finding; internal targets are skipped (already scanned via their own path).

---

## LOW — Documented (not fixed in this PR)

### Rust launcher (7 findings)

26. **Read-only launcher open still writes** (`state.rs:260, 782-817`) — `open_read_only` skips the lock but `load` still creates directories and `plan()` writes `profile.resolved.json` non-atomically. Fix: skip writes when `lock.is_none()`.

27. **settings.controls escapes game folder** (`ipc/options.rs:128-129`) — `controls_path` joins unvalidated `settings.controls`; absolute paths or `..` escape the data folder, enabling arbitrary file clobber. Fix: require one normal path component in `Settings::validate`.

28. **Uninstall drops folder locks before deleting** (`uninstall.rs:30-34`) — TOCTOU: guards drop at block end, `remove_ours` runs unlocked. Fix: move `remove_ours` inside the lock block.

29. **graphics_cards pipe-full deadlock** (`cards.rs:20-34`) — Child stdout read only after exit; >64 KiB output blocks forever, killed at 20s. Fix: drain stdout on a separate thread.

30. **Integrity sidecar non-atomic write** (`integrity.rs:110`) — `fs::write` for `.sha256` refresh; crash mid-write bricks the mod. Fix: use `write_atomic`.

31. **--install-recipe consumes flag names without checking** (`main.rs:114-120`) — Reordered flags silently shift values. Fix: verify each consumed arg equals the expected flag name.

32. **Dev-folder installs skip version rules** (`state.rs:542`) — `install_from_dir` accepts any semver; downloads must pass `is_version`. Version `1.0.0+x.sha256` creates a directory named like a sidecar. Fix: call `is_version` in `install_from_dir`.

### Rust core (12 findings)

33. **Pack path reads files fully before size check** (`package.rs:473, areas.rs:125`) — `fs::read` before `len()` check; multi-GB stray file OOMs the packing tool. Fix: check `symlink_metadata.len()` first.

34. **Predictable temp-file names with symlink-following create** (`archive.rs:420, installer.rs:230, settings.rs:447, launch.rs:259`) — Deterministic `tmp-{pid}` names; local attacker can pre-plant symlinks. Fix: add random nonce or `create_new(true)`.

35. **write_confined temp name collides across outputs** (`installer.rs:230`) — `with_extension` replaces extension; `report.json` and `report.txt` map to the same temp path. Fix: append instead of replace.

36. **Recipe path validation lacks Windows hardening** (`recipe.rs:121`) — Allows trailing dots/spaces and reserved device names (`CON`, `NUL`). Fix: reuse `validate_entry_name` checks.

37. **profile.resolved.json written non-atomically** (`launch.rs:707`) — Plain `fs::write` while everything else uses temp+rename. Fix: use `write_atomic`.

38. **Settings read-modify-write race with game process** (`settings.rs:429`) — No locking; concurrent writes lose updates silently. Fix: file lock around load+save.

39. **Resolver GT.VOL walk follows symlinks, no depth cap** (`resolver.rs:50`) — Symlink loop causes stack overflow at every launch. Fix: use `entry.file_type()` + depth cap.

40. **gt.xmllist.v1 table names have no character rules** (`table_patch.rs:187`) — Names like `..\..\x` pass validation. Fix: apply same whitelist as other formats.

41. **Table-patch scan gate case-sensitive** (`scan.rs:695`) — `Patches/evil.json` bypasses `scan_mod_dir` on Windows. Fix: match on `logical_lower`.

42. **Windows device-name blocklist bypassed with Unicode superscripts** (`archive.rs:99`) — `COM¹` (U+00B9) passes validation. Fix: NFKC normalization before reserved-name check.

43. **Recipe install per-file atomic but not group-atomic** (`installer.rs:123`) — Disk full mid-install leaves mixed old/new state. Fix: staging dir + swap.

44. **Missing test coverage for riskiest parsers + controls.rs** — `iso_lookup`, VOL TOC walker, and `controls.rs` have no hostile-input or round-trip tests. Fix: add malformed-input tests.

### GTTS compiler (5 findings)

45. **warnings.length = 1 swallows annotation-mismatch warning** (`build.mjs:154-159`) — Push-then-truncate keeps the oldest warning, discards the mismatch. Fix: `warnings.length = 0` before push.

46. **String() with zero args crashes lowering** (`std.mjs:93-95`) — `args[0]` is `undefined`; throws INTERNAL error. Fix: handle `args.length === 0`.

47. **Unbounded recursive descent → stack overflow** (`subset.mjs:156` et al.) — No depth limit on AST recursion. Fix: add depth counter with diagnostic.

48. **Optimizer compile-time cost** (`opt/const_fold.mjs:93-102` et al.) — Frames processed depth+1 times; O(k·n) rescan-restart; full clone per pass. Fix: delete inner child-recursion; continue scanning after splice.

49. **GTTS manifest re-read on every parseArgs** (`build.mjs:21-39`) — Synchronous disk I/O + JSON parse on every compile. Fix: memoize `loadGttsApi()`.

### C audio decoder (5 findings)

50. **SubFormat GUID never checked** (`gt-at3wav.c:67`) — Extensible PCM passes the ATRAC3+ gate. Fix: require `bytes >= 40` and `memcmp(chunk+24, atrac3p_guid, 16) == 0`.

51. **Chunk scan stops at first data chunk** (`gt-at3wav.c:59`) — `data` before `fmt`/`fact` causes false rejection. Fix: drop `!data` from loop condition.

52. **Decoded frame channel count never checked** (`gt-at3wav.c:119`) — `extended_data[c]` may be NULL. Fix: check `frame->ch_layout.nb_channels == channels` after decode.

53. **Off-by-one: exactly 256 MiB input rejected** (`gt-at3wav.c:39`) — Buffer full at cap dies without checking EOF. Fix: attempt 1-byte read to distinguish EOF.

54. **Per-byte locked putchar for all PCM output** (`gt-at3wav.c:30`) — ~53M lock/unlock cycles for a 5-minute track. Fix: buffer + `fwrite` or `putchar_unlocked`.

### Rust build tool (6 findings)

55. **Header-only module size 0 accepted** (`src/decrypt.rs:196`) — `0.checked_next_multiple_of(16) == Some(0)` passes; returns empty executable. Fix: add `size == 0 ||` to condition.

56. **Progress fraction can exceed 1.0** (`src/build.rs:424`) — Denominator dedups by path; numerator counts per-unit. Fix: sum over `source.units` occurrences.

57. **Duplicate units race two compilers on same output** (`src/build.rs:334`) — Same `(files, flags)` → same `.o.tmp` path. Fix: dedup units before dispatch.

58. **abort() SAFETY comment overclaims** (`src/process.rs:45`) — Comment says "checked to be ours alone" but only checks group leadership. Fix: correct the comment.

59. **Known-answer decrypt test skips in CI** (`tests/unpack.rs:47`) — Only real-data test returns early when EBOOT.BIN absent. All other tests are self-round-trips. Fix: check in synthetic known-answer vector.

60. **built_in_options/copy_tree/delta_names never exercised** (`src/build.rs:470+`) — No test fixture has `data/` or `builtin/` folder. Fix: add integration test with synthetic GT.VOL.

### TypeScript UI (6 findings)

61. **Transient compiler-load failure disables Learn for session** (`learn/compile.ts:53`) — `loading ??= load()` caches rejected promise forever. Fix: reset `loading` on catch.

62. **Test in game can run different source than compiled** (`screens/learn.ts:160,169`) — `check()` and `test()` read `editor.value` at different times. Fix: capture source once.

63. **Mod page has no stale-response guard** (`screens/workshop.ts:207`) — Slow server + click A then B → A's late response overwrites B. Fix: reuse `asked` counter pattern.

64. **File browser applies out-of-order listings** (`components/files.ts:77`) — No sequencing on `listDir` responses. Fix: add monotonic request counter.

65. **Key-mapping layer has no test coverage** (`keys.ts:49,62`) — `scancodeName()` and `sourceLabel()` have zero tests. Fix: add `keys.test.ts`.

66. **Async race guards and error-message parsing untested** (`workshop.ts:150, files.ts:77, ask.ts:173`) — No tests for out-of-order responses or malformed messages. Fix: add tests.

### CI/CD + release (3 findings)

67. **MinGW-DLL gate fails open** (`release.yml:69-71`) — Unmatched glob + `objdump|grep` in `if` condition exempt from `set -e`; step passes examining zero files. Fix: `shopt -s nullglob` + count check.

68. **Disc-file hash check skips files under 16 bytes** (`public_check.py:172`) — `len(data) >= 16` guard; small disc files never hash-checked. Fix: drop the guard. *(Note: this overlaps with finding 25's area but is a separate issue in the content scanner.)*

69. **Release gate download allowlist has no test coverage** (`test_public_check.py:95`) — No test that allowlisted paths pass or non-allowlisted executables are flagged. Fix: add test with fake download tree.

### Python release tooling (4 findings)

70. **Files under 16 bytes skip disc-hash check** (`public_check.py:172`) — Same as finding 68; listed here because the python-release audit independently flagged it.

71. **dpkg -S diversion lines misparsed → KeyError crash** (`libraries.py:34`) — `partition(": ")` takes "diversion by dash from" as package name. Fix: skip lines with spaces in package part.

72. **notices.py silently ships incomplete legal notices** (`notices.py:32`) — If no `launcher`/`hdart` package found, writes notices with only `sdl3-src`. Fix: `if not todo: sys.exit(...)`.

73. **Gate's riskiest parsers have no tests** (`public_check.py:141`) — JPEG SOF-walk, BMP/GIF, IPv6 regex, symlink skip, unquoted secrets all untested. Fix: one test per branch.

---

## Checked and found clean

These areas were specifically attacked and held up:

- **Archive extraction** (`gtcore/src/archive.rs`) — path traversal, symlink attacks, zip/zstd bombs, case-collision duplicates, TOCTOU: all defended with defense-in-depth (per-entry re-validation, `create_new`, staging-dir-then-rename).
- **Save game swap protocol** (`gtcore/src/saves.rs`) — crash-atomic, symlink-refusing on sources.
- **Mod package extraction** (`.gtmod`) — traversal, symlink, bomb, duplicate, and case-collision checks all present and tested.
- **Share-code parsing** — size-capped, checksum-pinned.
- **HTTP source** (`HttpSource`) — https-only, no redirects, no credentials in URL, size caps.
- **Session token handling** — memory-only, PKCE + state nonce on loopback sign-in.
- **Process spawning** — no shell anywhere; builder runs in own process group / Job Object.
- **XSS in UI** — all untrusted strings reach the DOM via `textContent` only; CSP is `default-src 'self'` with no `unsafe-inline`/`unsafe-eval`.
- **Prototype pollution** — all attacker-influenced collections are `Map`s.
- **CI/CD script injection** — no `${{ github.event.* }}` in any `run` block.
- **CI/CD secrets** — no `secrets.` context abuse; `persist-credentials: false` on all checkouts.
- **CI/CD action pinning** — 4/4 actions pinned to full 40-char SHAs.
- **Command injection in Python** — all `subprocess` calls use argv lists, no `shell=True`.
- **GT.VOL/ISO parsers** (bounds checking) — `disc.rs`, `txs3.rs`, `sgd.rs`, `specdb.rs`, `gpb.rs`, `rt2.rs` consistently bounds-checked on 64-bit.
- **Delta application** (`delta.rs`) — `size - result.len()` cannot underflow.
- **Hardcoded keys in gt-build** — PSP public console keys (format-mandated, present in PPSSPP et al.); real integrity is the SHA-256 pin against `REQUIRED_FILES`.

## Verdict

The codebase is fundamentally well-built — the archive extraction, save system, and IPC validation layers are genuinely solid and held up under adversarial review. The highest-risk issues were in the **optimizer** (silent miscompilation), the **data-move orchestration** (save loss), and the **release tooling** (path traversal, supply chain). All HIGH and most MEDIUM findings are fixed in this PR. The remaining documented findings are mostly edge cases, missing test coverage, and minor robustness issues that should be addressed incrementally.

**Fix first if continuing:** #8 (network I/O under mutex — causes UI hangs), #18 (Windows CI coverage gap), #20 (Tauri CLI supply chain pin), #27 (controls path escape).

## Not checked

- The GT-PSP-Decomp-side inputs (`tools/native/build_game.py`, `config/link_manifest.tsv` contents, `tools/pcoptions/build.mjs`) — not present in this repository.
- Runtime behavior of the game VM (`runtime/mod/script_mods.cpp`) — not in this snapshot; the annotation validation fix (#13) assumes the VM does not independently validate jump targets.
- FFmpeg 7.1.1 internals — whether `atrac3p_decode_init` requires `extradata` to be set (potential silent failure in the C audio tool).
- Full `cargo test` / `npm test` runs — no Rust toolchain or Node.js in the audit environment. All fixes were verified by syntax check and code review; they should be validated by CI.
