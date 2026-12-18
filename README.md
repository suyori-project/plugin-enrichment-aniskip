# Suyori AniSkip Playback Enrichment Plugin

The plugin looks up intros, outros, and recaps for regular anime episodes using the AniSkip v2 API. It needs a MyAnimeList ID and a positive episode number. Specials, trailers, credits, and other media domains skip the lookup.

## Playback behavior

Each request includes `op`, `ed`, `recap`, `mixed-op`, and `mixed-ed`. Mixed openings and endings use the same intro and outro controls as regular ones. The plugin returns intervals in chronological order. A missing match returns an empty list. Chapter and trickplay requests also return empty results.

`GET /healthz` probes the configured upstream. When a rate limit applies, the plugin reports degraded health and observes the provider's retry window. The provider tests use a [captured response](tests/fixtures/52991-2.json) and a loopback HTTP server. [Issue #1](https://github.com/suyori-project/plugin-enrichment-aniskip/issues/1) tracks integration with the playback stack.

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
cargo deny check
```
