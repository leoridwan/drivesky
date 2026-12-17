# DriveSky Security & Privacy Model

DriveSky treats desktop screen understanding and computer automation as high-privilege operations and enforces **fail-closed defense-in-depth** across every crate.

## 1. Local-Only / Air-Gapped Privacy Guarantee
- Enabling **Local-Only Mode** atomically switches the planner to a local provider (`Ollama` / `LM Studio` / `vLLM` / `Demo`), forces the offline safety decider, restricts STT to literal loopback (`127.0.0.1` / `::1`), forces native system TTS, blocks `SecretStore` from resolving cloud API keys, and hard-blocks all non-loopback HTTP egress in `drivesky-providers`, `drivesky-voice`, and `drivesky-mcp`.
- Prevents Freefall `#1220` (inherited environment keys silently leaking screenshots to cloud APIs).

## 2. Four-Layer Fail-Closed Safety Gate (`drivesky-safety`)
1. **Layer 1 — Hard Deny (Never Bypassable):** Blocks destructive Unix & Windows/PowerShell commands (`rm -rf`, `sudo`, `curl|sh` across 19 wrappers, `dd` in any flag order `#1300`, `mkfs`/`mke2fs`/`wipefs`/`blkdiscard`/`diskutil` `#1301`, PowerShell `Stop-Process`/`spps`/`kill` `#1302`, dynamic `& (Get-Command ...)` `#1303`, double-dash `--encodedcommand` `#1304`, Defender tampering, registry/shadowcopy deletion, caret `^` obfuscation, ANSI-C `$'...'` decoding, line continuations `#322`, and self-spawning unchecked agents `#298`). Protected against ReDoS with a 50M backtrack limit that fails closed.
2. **Layer 2 — Always Confirm:** Close/quit combos (`Alt+F4`, `Ctrl+W`, `Ctrl+Q`, `Cmd+Q`, `Cmd+W`) require confirmation even if general confirmations are toggled off. Delete chords, send chords, `Win+R`/`Win+L`, and all 11 Unicode line breaks require confirmation.
3. **Layer 3 — Multilingual & Homoglyph Risk Floor:** Normalizes target labels via NFKC, invisible/bidi stripping, and Cyrillic/Greek homoglyph mapping to detect send/delete/pay/buy/transfer/password/credential intent across 11+ languages, with safe `Cancel`/`No`/`Close` dialog exemptions.
4. **Layer 4 — Cross-Command `TypedLine` Buffer:** Tracks split typing across multiple commands up to 4,000 chars and re-runs hard-deny checks on `Return`/`Ctrl+M`/`Ctrl+J`.

## 3. Password & Secret Protection
- **API Keys:** Encrypted at rest using Windows **DPAPI** (`CryptProtectData` / `CryptUnprotectData`), wrapped in `SecretString` (redacted in `Debug`/`Display`), and scrubbed from errors/logs via linear 64 KiB-capped `redact_secrets()`.
- **Password Fields:** Windows UI Automation reads `IsPassword` fail-closed (`unwrap_or(true)`), never reads password field values, refuses typing into password elements, and **blacks out `IsPassword` rectangles in RGB pixels before JPEG encoding**.

## 4. Prompt-Injection & Execution Guards
- All screen text, AX labels, user memory, task history, and external MCP tool outputs are sanitized (`Cc`/`Cf` bidi override stripping) and wrapped in breakout-proof `<<<... (untrusted data)>>>` fences.
- **Focus-Change Approval Guard:** Re-verifies the foreground window before executing an approved action; cancels if focus shifted during review.
- **Emergency Stop (`Esc Esc`):** Low-level input hooks (`WH_KEYBOARD_LL`/`WH_MOUSE_LL`) detect double-Escape within 1.0 s in every mode and immediately halt execution + release all held keys/buttons. If hooks fail (`GetMessageW == -1`), DriveSky fails safe by triggering `KillAll`.
- **Controlled Self-Development Invariant:** `SelfDevPipeline::approve_and_record_version` hard-requires `explicit_user_permission == true` and operates exclusively on isolated `selfdev/*` git branches. Production code is never modified automatically.
