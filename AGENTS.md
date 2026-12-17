# Repository Instructions (`plugin-enrichment-aniskip`)

## Scope
Official Suyori playback enrichment plugin (`AGPL-3.0-or-later`) implementing `suyori.plugin.v1.PluginService` and `suyori.plugin.v1.PlaybackEnrichmentPluginService` over ConnectRPC backed by the AniSkip v2 API for the `Anime` domain.

## Architectural Rules
- Keep this plugin a thin protocol mediator translating AniSkip v2 skip-time intervals into Suyori v1 `MediaSegment` records; playback orchestration and client skip policies remain in `suyori-core` and clients.
- Degrade gracefully on `404 Not Found`, missing MAL IDs, and unsupported enrichment RPCs (`GetChapters`, `GetTrickplay`) by returning empty responses.
- Enforce `#![forbid(unsafe_code)]`, `#![warn(missing_docs)]`, and zero `.unwrap()` / `.expect()` in production library and binary code.
- Use `reqwest` with `rustls-tls` and `time`; avoid OpenSSL and banned crates (`serde_yml`, `chrono`).
- Expose both `pub fn build_router(config: AniSkipConfig) -> Router` in `src/lib.rs` and a standalone binary in `src/main.rs`.

## Validation
Run `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace --locked`, and `cargo-deny check`, and sign commits (`git commit -S`).
