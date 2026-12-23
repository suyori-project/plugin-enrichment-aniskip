//! ConnectRPC `PluginLifecycle` and `PlaybackEnrichmentPluginService` implementations for AniSkip.

use std::sync::Arc;

use suyori_contracts::CONTRACT_VERSION;
use suyori_contracts::buffa::{EnumValue, MessageField};
use suyori_contracts::buffa_types::google::protobuf::{Struct, value};
use suyori_contracts::connectrpc::{
    ConnectError, Encodable, RequestContext, Response, ServiceRequest, ServiceResult,
};
use suyori_contracts::suyori::common::v1::{EpisodeKind, MediaDomain};
use suyori_contracts::suyori::plugin::v1::{
    EnrichmentCapabilities, GetChaptersRequest, GetChaptersResponse,
    GetEnrichmentCapabilitiesRequest, GetEnrichmentCapabilitiesResponse,
    GetPlaybackSegmentsRequest, GetPlaybackSegmentsResponse, GetTrickplayRequest,
    GetTrickplayResponse, MediaSegmentKind, PlaybackEnrichmentPluginService, PluginCategory,
    PluginManifest, RateLimitBucket,
};
use suyori_plugin_sdk::{ConfigValidation, HealthReport, ManifestBuilder, PluginLifecycle};
use tokio::sync::RwLock;

use crate::client::{self, AniSkipError, RateLimitSnapshot};
use crate::config::{AniSkipConfig, validate_http_url};

/// Plugin manifest identifier registered with Suyori Core.
pub const PLUGIN_ID: &str = "enrichment_aniskip";
/// Human-readable display name.
pub const PLUGIN_NAME: &str = "AniSkip Playback Enrichment";
/// SPDX license identifier matching the repository `LICENSE`.
pub const PLUGIN_LICENSE_SPDX: &str = "AGPL-3.0-or-later";

/// Suyori playback enrichment plugin backed by the AniSkip v2 API.
#[derive(Clone)]
pub struct AniSkipPlugin {
    inner: Arc<AniSkipInner>,
}

struct AniSkipInner {
    manifest: PluginManifest,
    config: AniSkipConfig,
    http: Result<reqwest::Client, String>,
    rate_limit: RwLock<Option<RateLimitSnapshot>>,
}

impl AniSkipPlugin {
    /// Construct a new [`AniSkipPlugin`] from declarative configuration.
    pub fn new(config: AniSkipConfig) -> Self {
        let manifest = build_manifest(&config);
        let http = config
            .validate()
            .map_err(|err| err.to_string())
            .and_then(|_| {
                reqwest::Client::builder()
                    .redirect(reqwest::redirect::Policy::none())
                    .timeout(config.request_timeout)
                    .build()
                    .map_err(|err| format!("failed to construct HTTP client: {err}"))
            });

        Self {
            inner: Arc::new(AniSkipInner {
                manifest,
                config,
                http,
                rate_limit: RwLock::new(None),
            }),
        }
    }

    fn http_client(&self) -> Result<&reqwest::Client, ConnectError> {
        self.inner
            .http
            .as_ref()
            .map_err(|msg| ConnectError::internal(msg.clone()))
    }
}

impl PluginLifecycle for AniSkipPlugin {
    fn manifest(&self) -> &PluginManifest {
        &self.inner.manifest
    }

    async fn health_check(&self) -> HealthReport {
        let Ok(http) = self.http_client() else {
            return HealthReport::unhealthy("HTTP client initialization failed");
        };

        match client::check_health(
            http,
            &self.inner.config.api_base_url,
            &self.inner.config.user_agent,
            &self.inner.rate_limit,
        )
        .await
        {
            Ok(()) => HealthReport::healthy("AniSkip v2 API reachable")
                .with_detail("api_base_url", self.inner.config.api_base_url.clone()),
            Err(AniSkipError::RateLimited(msg)) => HealthReport::degraded(msg)
                .with_detail("api_base_url", self.inner.config.api_base_url.clone()),
            Err(err) => HealthReport::unhealthy(format!("AniSkip API unreachable: {err}"))
                .with_detail("api_base_url", self.inner.config.api_base_url.clone()),
        }
    }

    async fn validate_config(&self, config: Option<&Struct>) -> ConfigValidation {
        let mut validation = ConfigValidation::ok();

        if let Err(err) = self.inner.config.validate() {
            validation = validation.with_error(err.to_string());
        }

        if let Some(cfg) = config
            && let Some(raw_url) = string_field(cfg, "api_base_url")
            && let Err(err) = validate_http_url(raw_url, "api_base_url")
        {
            validation = validation.with_error(err.to_string());
        }

        validation
    }

    async fn rate_limits(&self) -> Vec<RateLimitBucket> {
        self.inner
            .rate_limit
            .read()
            .await
            .as_ref()
            .map(|snap| vec![snap.to_proto()])
            .unwrap_or_default()
    }
}

impl PlaybackEnrichmentPluginService for AniSkipPlugin {
    async fn get_enrichment_capabilities<'a>(
        &'a self,
        _ctx: RequestContext,
        _request: ServiceRequest<'_, GetEnrichmentCapabilitiesRequest>,
    ) -> ServiceResult<impl Encodable<GetEnrichmentCapabilitiesResponse> + Send + use<'a>> {
        Ok(Response::new(GetEnrichmentCapabilitiesResponse {
            capabilities: MessageField::some(EnrichmentCapabilities {
                supported_domains: vec![EnumValue::from(MediaDomain::MEDIA_DOMAIN_ANIME)],
                supported_segment_kinds: vec![
                    EnumValue::from(MediaSegmentKind::MEDIA_SEGMENT_KIND_INTRO),
                    EnumValue::from(MediaSegmentKind::MEDIA_SEGMENT_KIND_OUTRO),
                    EnumValue::from(MediaSegmentKind::MEDIA_SEGMENT_KIND_RECAP),
                ],
                supports_segments: true,
                supports_chapters: false,
                supports_trickplay: false,
                ..Default::default()
            }),
            ..Default::default()
        }))
    }

    async fn get_playback_segments<'a>(
        &'a self,
        _ctx: RequestContext,
        request: ServiceRequest<'_, GetPlaybackSegmentsRequest>,
    ) -> ServiceResult<impl Encodable<GetPlaybackSegmentsResponse> + Send + use<'a>> {
        let req = request.to_owned_message();

        let Some(media) = req.media.as_option() else {
            return Ok(Response::new(GetPlaybackSegmentsResponse::default()));
        };

        // AniSkip only serves Anime entries; degrade gracefully for other domains.
        if media.domain != EnumValue::from(MediaDomain::MEDIA_DOMAIN_ANIME) {
            return Ok(Response::new(GetPlaybackSegmentsResponse::default()));
        }

        let Some(mal_id) = client::extract_mal_id(&media.external_ids) else {
            return Ok(Response::new(GetPlaybackSegmentsResponse::default()));
        };

        let Some(episode) = req.episode.as_option() else {
            return Ok(Response::new(GetPlaybackSegmentsResponse::default()));
        };
        // AniSkip v2 has no episode-kind parameter and requires positive 1-based
        // regular episode numbers. Special 1 and Episode 0 must never select
        // timings for regular episodes.
        let Some(episode_number) = episode.episode_number.filter(|&n| n > 0) else {
            return Ok(Response::new(GetPlaybackSegmentsResponse::default()));
        };
        if episode.kind != EnumValue::from(EpisodeKind::EPISODE_KIND_REGULAR)
            || (!episode.canonical_media_id.is_empty()
                && !media.canonical_id.is_empty()
                && episode.canonical_media_id != media.canonical_id)
        {
            return Ok(Response::new(GetPlaybackSegmentsResponse::default()));
        }

        let http = self.http_client()?;
        let segments = client::fetch_skip_segments(
            http,
            &self.inner.config.api_base_url,
            &self.inner.config.user_agent,
            mal_id,
            episode_number,
            req.duration_seconds,
            &self.inner.rate_limit,
        )
        .await
        .map_err(map_error)?;

        Ok(Response::new(GetPlaybackSegmentsResponse {
            segments,
            ..Default::default()
        }))
    }

    async fn get_chapters<'a>(
        &'a self,
        _ctx: RequestContext,
        _request: ServiceRequest<'_, GetChaptersRequest>,
    ) -> ServiceResult<impl Encodable<GetChaptersResponse> + Send + use<'a>> {
        Ok(Response::new(GetChaptersResponse {
            chapters: Vec::new(),
            ..Default::default()
        }))
    }

    async fn get_trickplay<'a>(
        &'a self,
        _ctx: RequestContext,
        _request: ServiceRequest<'_, GetTrickplayRequest>,
    ) -> ServiceResult<impl Encodable<GetTrickplayResponse> + Send + use<'a>> {
        Ok(Response::new(GetTrickplayResponse {
            sheet: MessageField::none(),
            ..Default::default()
        }))
    }
}

fn build_manifest(config: &AniSkipConfig) -> PluginManifest {
    let mut builder = ManifestBuilder::new(
        PLUGIN_ID,
        PLUGIN_NAME,
        env!("CARGO_PKG_VERSION"),
        PLUGIN_LICENSE_SPDX,
    )
    .category(PluginCategory::PLUGIN_CATEGORY_PLAYBACK_ENRICHMENT)
    .domain(MediaDomain::MEDIA_DOMAIN_ANIME)
    .supports_batching(false);

    if let Some(host) = config.egress_host_hint() {
        builder = builder.egress_host(host);
    }

    builder.build().unwrap_or_else(|_| PluginManifest {
        id: PLUGIN_ID.to_owned(),
        name: PLUGIN_NAME.to_owned(),
        version: env!("CARGO_PKG_VERSION").to_owned(),
        contract_version: CONTRACT_VERSION.to_owned(),
        license_spdx: PLUGIN_LICENSE_SPDX.to_owned(),
        categories: vec![EnumValue::from(
            PluginCategory::PLUGIN_CATEGORY_PLAYBACK_ENRICHMENT,
        )],
        supported_domains: vec![EnumValue::from(MediaDomain::MEDIA_DOMAIN_ANIME)],
        egress_hosts_hint: config.egress_host_hint().into_iter().collect(),
        supports_batching: false,
        ..Default::default()
    })
}

fn map_error(err: AniSkipError) -> ConnectError {
    match err {
        AniSkipError::RateLimited(msg) => ConnectError::resource_exhausted(msg),
        AniSkipError::Upstream(msg) => ConnectError::unavailable(msg),
    }
}

fn string_field<'a>(cfg: &'a Struct, key: &str) -> Option<&'a str> {
    match cfg.fields.get(key).and_then(|v| v.kind.as_ref()) {
        Some(value::Kind::StringValue(s)) => Some(s.as_str()),
        _ => None,
    }
}
