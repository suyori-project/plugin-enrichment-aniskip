//! Integration tests for `suyori-plugin-enrichment-aniskip` against a loopback mock AniSkip API.

use std::sync::Arc;

use axum::extract::{Path, RawQuery, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::routing::get;
use axum::{Json, Router as AxumRouter};
use http::Uri;
use serde_json::{Value, json};
use suyori_contracts::buffa::{EnumValue, MessageField};
use suyori_contracts::connectrpc::client::{ClientConfig, ServiceTransport};
use suyori_contracts::connectrpc::{ConnectRpcService, Protocol};
use suyori_contracts::suyori::common::v1::{
    CanonicalRef, EpisodeKind, EpisodeRef, ExternalId, HealthState, MediaDomain,
};
use suyori_contracts::suyori::plugin::v1::{
    GetChaptersRequest, GetEnrichmentCapabilitiesRequest, GetManifestRequest,
    GetPlaybackSegmentsRequest, GetRateLimitStatusRequest, GetTrickplayRequest, HealthCheckRequest,
    MediaSegmentKind, PlaybackEnrichmentPluginServiceClient, PluginCategory, PluginServiceClient,
};
use suyori_plugin_enrichment_aniskip::{AniSkipConfig, PLUGIN_ID, build_router};
use suyori_plugin_sdk::conformance::assert_plugin_conformance;
use tokio::net::TcpListener;
use tokio::sync::Mutex;

#[derive(Clone)]
struct MockState {
    base_url: String,
    last_request: Arc<Mutex<Option<(u64, u32, String)>>>,
}

async fn spawn_mock_aniskip() -> (MockState, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind loopback mock AniSkip");
    let addr = listener.local_addr().expect("read local addr");
    let base_url = format!("http://{addr}");

    let state = MockState {
        base_url: base_url.clone(),
        last_request: Arc::new(Mutex::new(None)),
    };

    let app = AxumRouter::new()
        .route("/v2/skip-times/{mal_id}/{episode}", get(mock_skip_times))
        .with_state(state.clone());

    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    (state, handle)
}

async fn mock_skip_times(
    State(state): State<MockState>,
    Path((mal_id, episode)): Path<(u64, u32)>,
    RawQuery(raw_query): RawQuery,
) -> (StatusCode, HeaderMap, Json<Value>) {
    let query = raw_query.unwrap_or_default();
    *state.last_request.lock().await = Some((mal_id, episode, query));

    let mut headers = HeaderMap::new();
    headers.insert("x-ratelimit-limit", HeaderValue::from_static("500"));
    headers.insert("x-ratelimit-remaining", HeaderValue::from_static("498"));
    headers.insert("x-ratelimit-reset", HeaderValue::from_static("60"));

    match (mal_id, episode) {
        (5114, 12) => (
            StatusCode::OK,
            headers,
            Json(json!({
                "found": true,
                "results": [
                    {
                        "interval": { "startTime": 1310.5, "endTime": 1400.5 },
                        "skipType": "ed",
                        "skipId": "ed-1",
                        "episodeLength": 1440.0
                    },
                    {
                        "interval": { "startTime": 0.0, "endTime": 35.0 },
                        "skipType": "recap",
                        "skipId": "recap-1",
                        "episodeLength": 1440.0
                    },
                    {
                        "interval": { "startTime": 90.0, "endTime": 180.0 },
                        "skipType": "op",
                        "skipId": "op-1",
                        "episodeLength": 1440.0
                    }
                ],
                "message": "success",
                "statusCode": 200
            })),
        ),
        _ => (
            StatusCode::NOT_FOUND,
            headers,
            Json(json!({
                "found": false,
                "results": [],
                "message": "No skip times found",
                "statusCode": 404
            })),
        ),
    }
}

fn make_client_config() -> ClientConfig {
    let uri: Uri = "http://localhost".parse().expect("valid localhost URI");
    ClientConfig::new(uri).with_protocol(Protocol::Connect)
}

fn anime_ref(mal_id: Option<&str>) -> CanonicalRef {
    let external_ids = mal_id
        .map(|val| {
            vec![ExternalId {
                provider: "mal".into(),
                domain: EnumValue::from(MediaDomain::MEDIA_DOMAIN_ANIME),
                value: val.into(),
                confidence: 1.0,
                source_plugin_id: "mapping_ids".into(),
                ..Default::default()
            }]
        })
        .unwrap_or_default();

    CanonicalRef {
        canonical_id: "01950000-0000-7000-8000-000000000100".into(),
        domain: EnumValue::from(MediaDomain::MEDIA_DOMAIN_ANIME),
        external_ids,
        ..Default::default()
    }
}

fn episode_ref(ep_num: u32) -> EpisodeRef {
    EpisodeRef {
        canonical_episode_id: format!("01950000-0000-7000-8000-0000000001{ep_num:02}"),
        canonical_media_id: "01950000-0000-7000-8000-000000000100".into(),
        kind: EnumValue::from(EpisodeKind::EPISODE_KIND_REGULAR),
        episode_number: Some(ep_num),
        ..Default::default()
    }
}

#[tokio::test]
async fn conformance_manifest_and_health() {
    let (mock, handle) = spawn_mock_aniskip().await;
    let cfg = AniSkipConfig::default().with_api_base_url(mock.base_url.clone());

    assert_plugin_conformance(build_router(cfg.clone()))
        .await
        .expect("AniSkip plugin must satisfy base conformance");

    let transport = ServiceTransport::new(ConnectRpcService::new(build_router(cfg)));
    let client = PluginServiceClient::new(transport.clone(), make_client_config());
    let enrich_client = PlaybackEnrichmentPluginServiceClient::new(transport, make_client_config());

    let manifest = client
        .get_manifest(GetManifestRequest::default())
        .await
        .expect("get_manifest")
        .into_view()
        .to_owned_message()
        .manifest
        .into_option()
        .expect("manifest set");
    assert_eq!(manifest.id, PLUGIN_ID);
    assert_eq!(manifest.license_spdx, "AGPL-3.0-or-later");
    assert_eq!(
        manifest.categories,
        vec![EnumValue::from(
            PluginCategory::PLUGIN_CATEGORY_PLAYBACK_ENRICHMENT
        )]
    );
    assert_eq!(
        manifest.supported_domains,
        vec![EnumValue::from(MediaDomain::MEDIA_DOMAIN_ANIME)]
    );

    let caps = enrich_client
        .get_enrichment_capabilities(GetEnrichmentCapabilitiesRequest::default())
        .await
        .expect("get_enrichment_capabilities")
        .into_view()
        .to_owned_message()
        .capabilities
        .into_option()
        .expect("enrichment capabilities set");
    assert_eq!(
        caps.supported_domains,
        vec![EnumValue::from(MediaDomain::MEDIA_DOMAIN_ANIME)]
    );
    assert_eq!(
        caps.supported_segment_kinds,
        vec![
            EnumValue::from(MediaSegmentKind::MEDIA_SEGMENT_KIND_INTRO),
            EnumValue::from(MediaSegmentKind::MEDIA_SEGMENT_KIND_OUTRO),
            EnumValue::from(MediaSegmentKind::MEDIA_SEGMENT_KIND_RECAP),
        ]
    );
    assert!(caps.supports_segments);
    assert!(!caps.supports_chapters);
    assert!(!caps.supports_trickplay);

    let health = client
        .health_check(HealthCheckRequest::default())
        .await
        .expect("health_check")
        .into_view()
        .to_owned_message();
    // Mock returns 404 for mal_id=1 ep=1, which confirms API reachability.
    assert_eq!(
        health.state,
        EnumValue::from(HealthState::HEALTH_STATE_HEALTHY)
    );

    handle.abort();
}

#[tokio::test]
async fn maps_intro_outro_recap_and_handles_404_and_empty_chapters_trickplay() {
    let (mock, handle) = spawn_mock_aniskip().await;
    let cfg = AniSkipConfig::default().with_api_base_url(mock.base_url.clone());

    let transport = ServiceTransport::new(ConnectRpcService::new(build_router(cfg)));
    let enrich_client =
        PlaybackEnrichmentPluginServiceClient::new(transport.clone(), make_client_config());
    let plugin_client = PluginServiceClient::new(transport, make_client_config());

    let resp = enrich_client
        .get_playback_segments(GetPlaybackSegmentsRequest {
            media: MessageField::some(anime_ref(Some("5114"))),
            episode: MessageField::some(episode_ref(12)),
            duration_seconds: Some(1440.0),
            ..Default::default()
        })
        .await
        .expect("get_playback_segments")
        .into_view()
        .to_owned_message();

    let last = mock
        .last_request
        .lock()
        .await
        .clone()
        .expect("recorded request");
    assert_eq!(last.0, 5114);
    assert_eq!(last.1, 12);
    assert_eq!(
        last.2,
        "types=op&types=ed&types=recap&types=mixed-op&types=mixed-ed&episodeLength=1440"
    );

    // Segments must be sorted chronologically: recap -> intro -> outro.
    assert_eq!(resp.segments.len(), 3);
    assert_eq!(
        resp.segments[0].kind,
        EnumValue::from(MediaSegmentKind::MEDIA_SEGMENT_KIND_RECAP)
    );
    assert_eq!(resp.segments[0].start_seconds, 0.0);
    assert_eq!(resp.segments[0].end_seconds, 35.0);
    assert_eq!(resp.segments[0].source_plugin_id, PLUGIN_ID);

    assert_eq!(
        resp.segments[1].kind,
        EnumValue::from(MediaSegmentKind::MEDIA_SEGMENT_KIND_INTRO)
    );
    assert_eq!(resp.segments[1].start_seconds, 90.0);
    assert_eq!(resp.segments[1].end_seconds, 180.0);

    assert_eq!(
        resp.segments[2].kind,
        EnumValue::from(MediaSegmentKind::MEDIA_SEGMENT_KIND_OUTRO)
    );
    assert_eq!(resp.segments[2].start_seconds, 1310.5);
    assert_eq!(resp.segments[2].end_seconds, 1400.5);

    // 404 Not Found degrades gracefully to empty segments without returning an RPC error.
    let missing = enrich_client
        .get_playback_segments(GetPlaybackSegmentsRequest {
            media: MessageField::some(anime_ref(Some("999999"))),
            episode: MessageField::some(episode_ref(1)),
            duration_seconds: None,
            ..Default::default()
        })
        .await
        .expect("404 must degrade to empty response")
        .into_view()
        .to_owned_message();
    assert!(missing.segments.is_empty());

    // Missing MAL ID degrades gracefully without contacting upstream.
    let no_mal = enrich_client
        .get_playback_segments(GetPlaybackSegmentsRequest {
            media: MessageField::some(anime_ref(None)),
            episode: MessageField::some(episode_ref(1)),
            duration_seconds: None,
            ..Default::default()
        })
        .await
        .expect("missing MAL ID must degrade to empty response")
        .into_view()
        .to_owned_message();
    assert!(no_mal.segments.is_empty());

    // Chapters and Trickplay return clean empty responses.
    let chapters = enrich_client
        .get_chapters(GetChaptersRequest {
            media: MessageField::some(anime_ref(Some("5114"))),
            episode: MessageField::some(episode_ref(12)),
            stream_url: "https://media.example/ep12.mkv".into(),
            ..Default::default()
        })
        .await
        .expect("get_chapters")
        .into_view()
        .to_owned_message();
    assert!(chapters.chapters.is_empty());

    let trickplay = enrich_client
        .get_trickplay(GetTrickplayRequest {
            media: MessageField::some(anime_ref(Some("5114"))),
            episode: MessageField::some(episode_ref(12)),
            ..Default::default()
        })
        .await
        .expect("get_trickplay")
        .into_view()
        .to_owned_message();
    assert!(!trickplay.sheet.is_set());

    let limits = plugin_client
        .get_rate_limit_status(GetRateLimitStatusRequest::default())
        .await
        .expect("get_rate_limit_status")
        .into_view()
        .to_owned_message();
    assert_eq!(limits.buckets.len(), 1);
    assert_eq!(limits.buckets[0].bucket_name, "aniskip_api");
    assert_eq!(limits.buckets[0].limit, 500);
    assert_eq!(limits.buckets[0].remaining, 498);

    handle.abort();
}
