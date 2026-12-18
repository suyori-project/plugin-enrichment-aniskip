# Suyori AniSkip Playback Enrichment Plugin

> **Status:** Pre-alpha plugin — paused pending Milestone 1. Verified against loopback mocks only; `mixed-op`/`mixed-ed` query params and Special episode filtering are tracked for post-Milestone 1. See [issue #1](https://github.com/suyori-project/plugin-enrichment-aniskip/issues/1) and the [Suyori Roadmap](https://github.com/orgs/suyori-project/projects/1).

Official AniSkip intro, outro, and recap segment enrichment plugin for [Suyori](https://github.com/suyori-project), licensed under `AGPL-3.0-or-later`.

`suyori-plugin-enrichment-aniskip` bridges the AniSkip v2 API to Suyori's `PlaybackEnrichmentPluginService` ConnectRPC contract for the `Anime` media domain.

## Capabilities

- **Skip Segments**: Queries `GET /v2/skip-times/{mal_id}/{episode_number}` for `op`, `ed`, and `recap` intervals and translates them to `MEDIA_SEGMENT_KIND_INTRO`, `MEDIA_SEGMENT_KIND_OUTRO`, and `MEDIA_SEGMENT_KIND_RECAP`.
- **Graceful Degradation**: Returns clean empty segment lists when AniSkip responds with `404 Not Found`, when no MyAnimeList ID is present, or for non-Anime requests.
- **Explicit Optionality**: Returns clean empty responses for `GetChapters` and `GetTrickplay` without failing playback orchestration.

## Configuration

| Environment Variable | Required | Description |
| --- | --- | --- |
| `SUYORI_LISTEN_ADDR` | No | Listen address (default `0.0.0.0:8081`) |
| `ANISKIP_API_BASE` | No | AniSkip API base URL (default `https://api.aniskip.com`) |
| `ANISKIP_TIMEOUT_MS` | No | Outbound HTTP request timeout in milliseconds (default `10000`) |
| `ANISKIP_USER_AGENT` | No | Custom HTTP `User-Agent` header (default `suyori-plugin-enrichment-aniskip/0.1.0`) |

## Documentation & Contracts

- Operator setup and deployment guides: [`suyori-project/docs`](https://github.com/suyori-project/docs)
- Wire contracts (`PluginService`, `PlaybackEnrichmentPluginService`): [`suyori-project/contracts`](https://github.com/suyori-project/contracts)

## Building and Testing

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --locked
```
