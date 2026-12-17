# Third-Party Notices & Attribution

DriveSky is a native Rust desktop AI assistant built with architectural study and reference to both **Freefall** (`https://github.com/walidboulanouar/freefall`) and **Opensky** (`https://github.com/saadkamal/opensky`), both licensed under the MIT License.

## Upstream Attributions

1. **Freefall**
   - Copyright (c) 2026 Walid Boulanouar and Freefall contributors
   - Repository: https://github.com/walidboulanouar/freefall
   - License: MIT License (preserved in `LICENSE`)
   - Reference areas: Operating modes (Dry-run, Background, Drive, Guide), streaming line-command DSL, 4-layer fail-closed safety gate, Windows virtual-key / 15ms SendInput pacing, six-clock latency telemetry, and privacy disclosure UX.

2. **Opensky**
   - Copyright (c) 2026 Saad Kamal and Opensky contributors
   - Repository: https://github.com/saadkamal/opensky
   - License: MIT License (preserved in `LICENSE`)
   - Reference areas: Visual control numbering (`show numbers` / `click N`), local-first accessibility control matching, focus-change verification during approval, click-neighborhood progress checking, near-identical coordinate retry prevention, local saved workflows, follow-active-window display tracking, and independent UI vs command/reply language architecture.

3. **aievolutionpl/Voice-control-agent**
   - Referenced via Freefall's MIT-licensed Windows virtual-key and SendInput coordinate mapping design.
   - License: MIT License

4. **Bangla Speech Research References**
   - Offline Whisper GGML/HuggingFace model compatibility presets reference community open-source checkpoints (`Arefxp/protiddhoni-bangla-whisper-medium-ggml`, `OmiKhan/bangla-asr-whisper-medium`, `bangla-speech-processing`, OpenAI Whisper `large-v3-turbo`). Models are not bundled; users may configure or download them locally under their respective licenses.
