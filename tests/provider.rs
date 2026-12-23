//! Exercise the plugin over TCP and use captured AniSkip v2 JSON for the upstream response.

use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use axum::{
    Router,
    extract::{Path, RawQuery, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::get,
};
use http::Uri;
use suyori_contracts::buffa::MessageField;
use suyori_contracts::connectrpc::{ErrorCode, client::ClientConfig};
use suyori_contracts::suyori::common::v1::{
    CanonicalRef, EpisodeKind, EpisodeRef, ExternalId, MediaDomain,
};
use suyori_contracts::suyori::plugin::v1::{
    GetEnrichmentCapabilitiesRequest, GetPlaybackSegmentsRequest, GetRateLimitStatusRequest,
    MediaSegmentKind, PlaybackEnrichmentPluginServiceClient, PluginServiceClient,
};
use suyori_plugin_enrichment_aniskip::{AniSkipConfig, build_axum_router};
use suyori_plugin_sdk::{bind_axum, build_http_client};

// Captured from api.aniskip.com/v2/skip-times/52991/2 with the query below.
const ORIGINAL: &str = include_str!("fixtures/52991-2.json");
const QUERY: &str = "types=op&types=ed&types=recap&types=mixed-op&types=mixed-ed&episodeLength=0";

async fn upstream(
    State(calls): State<Arc<AtomicUsize>>,
    Path((mal, episode)): Path<(u32, u32)>,
    RawQuery(query): RawQuery,
) -> Response {
    calls.fetch_add(1, Ordering::SeqCst);
    if query.as_deref() != Some(QUERY) {
        return StatusCode::BAD_REQUEST.into_response();
    }
    match (mal, episode) {
        (1, 1) => StatusCode::NOT_FOUND.into_response(),
        (52991, 2) => ORIGINAL.into_response(),
        (52991, 3) => ORIGINAL
            .replace("\"op\"", "\"mixed-op\"")
            .replace("\"ed\"", "\"mixed-ed\"")
            .into_response(),
        (52991, 4) => (StatusCode::TOO_MANY_REQUESTS, [("retry-after", "120")]).into_response(),
        (52991, 5) => StatusCode::BAD_GATEWAY.into_response(),
        (52991, 6) => "x".repeat(256 * 1024 + 1).into_response(),
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}

fn request(number: u32) -> GetPlaybackSegmentsRequest {
    let anime = MediaDomain::MEDIA_DOMAIN_ANIME;
    GetPlaybackSegmentsRequest {
        media: MessageField::some(CanonicalRef {
            canonical_id: "anime-1".into(),
            domain: anime.into(),
            external_ids: vec![ExternalId {
                domain: anime.into(),
                provider: "mal".into(),
                value: "52991".into(),
                ..Default::default()
            }],
            ..Default::default()
        }),
        episode: MessageField::some(EpisodeRef {
            canonical_media_id: "anime-1".into(),
            episode_number: Some(number),
            kind: EpisodeKind::EPISODE_KIND_REGULAR.into(),
            ..Default::default()
        }),
        ..Default::default()
    }
}

#[tokio::test]
async fn live_tcp_preserves_domain_episode_and_quota_boundaries() {
    let calls = Arc::new(AtomicUsize::new(0));
    let fake = bind_axum(
        "127.0.0.1:0".parse().unwrap(),
        Router::new()
            .route("/v2/skip-times/{mal}/{episode}", get(upstream))
            .with_state(calls.clone()),
    )
    .await
    .unwrap();
    let config =
        AniSkipConfig::default().with_api_base_url(format!("http://{}", fake.local_addr()));
    let plugin = bind_axum("127.0.0.1:0".parse().unwrap(), build_axum_router(config))
        .await
        .unwrap();
    let uri: Uri = format!("http://{}", plugin.local_addr()).parse().unwrap();
    let (shutdown, _) = tokio::sync::watch::channel(false);
    let mut stop1 = shutdown.subscribe();
    let mut stop2 = shutdown.subscribe();
    let api_task = tokio::spawn(fake.serve_until(async move {
        let _ = stop1.changed().await;
    }));
    let plugin_task = tokio::spawn(plugin.serve_until(async move {
        let _ = stop2.changed().await;
    }));
    let rpc = PlaybackEnrichmentPluginServiceClient::new(
        build_http_client(&uri).unwrap(),
        ClientConfig::new(uri.clone()),
    );
    let lifecycle = PluginServiceClient::new(
        build_http_client(&uri).unwrap(),
        ClientConfig::new(uri.clone()),
    );

    let caps = rpc
        .get_enrichment_capabilities(GetEnrichmentCapabilitiesRequest::default())
        .await
        .unwrap()
        .into_view()
        .to_owned_message()
        .capabilities
        .into_option()
        .expect("capabilities");
    assert!(caps.supports_segments && !caps.supports_chapters && !caps.supports_trickplay);

    use EpisodeKind::*;
    let mut unset_ep = request(2);
    unset_ep.episode.as_option_mut().unwrap().episode_number = None;
    let mut skipped = vec![request(0), unset_ep];
    for kind in [
        EPISODE_KIND_UNSPECIFIED,
        EPISODE_KIND_SPECIAL,
        EPISODE_KIND_CREDIT,
        EPISODE_KIND_TRAILER,
        EPISODE_KIND_PARODY,
        EPISODE_KIND_OTHER,
    ] {
        let mut req = request(2);
        req.episode.as_option_mut().unwrap().kind = kind.into();
        skipped.push(req);
    }
    for domain in [
        MediaDomain::MEDIA_DOMAIN_SHOW,
        MediaDomain::MEDIA_DOMAIN_MOVIE,
        MediaDomain::MEDIA_DOMAIN_UNSPECIFIED,
    ] {
        let mut req = request(2);
        req.media.as_option_mut().unwrap().domain = domain.into();
        skipped.push(req);
        let mut wrong_id = request(2);
        wrong_id.media.as_option_mut().unwrap().external_ids[0].domain = domain.into();
        skipped.push(wrong_id);
    }
    let mut mismatched = request(2);
    mismatched
        .episode
        .as_option_mut()
        .unwrap()
        .canonical_media_id = "another-entry".into();
    skipped.push(mismatched);
    for req in skipped {
        let reply = rpc
            .get_playback_segments(req)
            .await
            .unwrap()
            .into_view()
            .to_owned_message();
        assert!(reply.segments.is_empty());
    }
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    for n in [5, 6] {
        let e = rpc
            .get_playback_segments(request(n))
            .await
            .expect_err("bad upstream");
        assert_eq!(e.code, ErrorCode::Unavailable);
    }
    for n in [2, 3] {
        let msg = rpc
            .get_playback_segments(request(n))
            .await
            .unwrap()
            .into_view()
            .to_owned_message();
        assert_eq!(msg.segments.len(), 2);
        assert_eq!(
            msg.segments[0].kind.as_known(),
            Some(MediaSegmentKind::MEDIA_SEGMENT_KIND_INTRO)
        );
        assert_eq!(msg.segments[0].end_seconds, 96.576);
        assert_eq!(
            msg.segments[1].kind.as_known(),
            Some(MediaSegmentKind::MEDIA_SEGMENT_KIND_OUTRO)
        );
        assert_eq!(msg.segments[1].start_seconds, 1460.0);
    }
    let health = format!("http://{}/healthz", uri.authority().unwrap());
    let response = reqwest::get(&health)
        .await
        .unwrap()
        .json::<serde_json::Value>()
        .await
        .unwrap();
    assert_eq!(response["state"], "healthy");
    let before = calls.load(Ordering::SeqCst);
    for n in [4, 2] {
        let e = rpc
            .get_playback_segments(request(n))
            .await
            .expect_err("rate limited");
        assert_eq!(e.code, ErrorCode::ResourceExhausted);
    }
    let limits = lifecycle
        .get_rate_limit_status(GetRateLimitStatusRequest::default())
        .await
        .unwrap()
        .into_view()
        .to_owned_message();
    assert_eq!(limits.buckets.len(), 1);
    assert_eq!(limits.buckets[0].remaining, 0);
    assert!(limits.buckets[0].reset_at.seconds > time::OffsetDateTime::now_utc().unix_timestamp());
    let response = reqwest::get(&health)
        .await
        .unwrap()
        .json::<serde_json::Value>()
        .await
        .unwrap();
    assert_eq!(response["state"], "degraded");
    assert_eq!(calls.load(Ordering::SeqCst), before + 1);
    shutdown.send(true).unwrap();
    plugin_task.await.unwrap().unwrap();
    api_task.await.unwrap().unwrap();
}

#[test]
fn configuration_rejects_credential_bearing_or_ambiguous_base_urls() {
    for url in [
        "https://user@example.test",
        "https://example.test?x=y",
        "http://example.test/#path",
    ] {
        assert!(
            AniSkipConfig::default()
                .with_api_base_url(url)
                .validate()
                .is_err()
        );
    }
}
