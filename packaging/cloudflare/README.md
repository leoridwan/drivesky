# Optional Cloudflare Edge Integration (NOT Deployed Automatically)

DriveSky is a **native desktop application** — the desktop binary (`drivesky.exe` / `DriveSky.app`) runs directly on Windows 10/11 and macOS and is **not** forced onto Cloudflare Workers.

Where Cloudflare *is* technically appropriate in the future (only after you explicitly say **"Deploy"**):
1. **Static Website & Documentation (`Cloudflare Pages`)**: Hosting DriveSky docs, Bengali/English quickstart guides, and release notes.
2. **Signed Release Manifest & Update Check Endpoint (`Cloudflare Workers`)**: Serving lightweight `GET /releases/latest.json` (version, SHA-256 checksums, download URLs) for DriveSky's optional opt-in update check — zero telemetry, zero user data collected.

> **Deployment Status:** Prepared as templates only (`wrangler.toml.example` & `worker.js`). Nothing has been deployed. Deployment will only occur upon explicit user approval.
