//! AniSkip v2 API HTTP client and `MediaSegment` translation.

use reqwest::header::{ACCEPT, HeaderMap, USER_AGENT};
use reqwest::{Client, StatusCode};
use serde::Deserialize;
use suyori_contracts::buffa::{EnumValue, MessageField};
use suyori_contracts::buffa_types::google::protobuf::Timestamp;
use suyori_contracts::suyori::common::v1::{ExternalId, MediaDomain};
use suyori_contracts::suyori::plugin::v1::{MediaSegment, MediaSegmentKind, RateLimitBucket};
use thiserror::Error;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use tokio::sync::RwLock;
use url::Url;

use crate::config::validate_http_url;
use crate::service::PLUGIN_ID;

/// Tracked AniSkip HTTP rate-limit snapshot reported in `GetRateLimitStatus`.
#[derive(Debug, Clone)]
pub struct RateLimitSnapshot {
    /// Maximum budget for the window.
    pub limit: u32,
    /// Remaining budget for the window.
    pub remaining: u32,
    /// Optional reset time in Unix epoch seconds.
    pub reset_at_unix: Option<i64>,
}

impl RateLimitSnapshot {
    fn blocked(&self) -> bool {
        self.remaining == 0
            && self
                .reset_at_unix
                .is_some_and(|t| t > OffsetDateTime::now_utc().unix_timestamp())
    }

    /// Convert this snapshot into a Protobuf [`RateLimitBucket`].
    pub fn to_proto(&self) -> RateLimitBucket {
        RateLimitBucket {
            bucket_name: "aniskip_api".to_owned(),
            limit: self.limit,
            remaining: self.remaining,
            reset_at: match self.reset_at_unix {
                Some(secs) => MessageField::some(Timestamp {
                    seconds: secs,
                    nanos: 0,
                    ..Default::default()
                }),
                None => MessageField::none(),
            },
            ..Default::default()
        }
    }
}

/// Errors returned while querying the AniSkip v2 API.
#[derive(Debug, Error)]
pub enum AniSkipError {
    /// Upstream rate limit exceeded.
    #[error("AniSkip rate limit exceeded: {0}")]
    RateLimited(String),

    /// Upstream connectivity, status, or JSON decoding failure.
    #[error("AniSkip upstream error: {0}")]
    Upstream(String),
}

/// Extract a numeric MyAnimeList ID from a slice of [`ExternalId`] entries.
pub fn extract_mal_id(external_ids: &[ExternalId]) -> Option<u64> {
    external_ids.iter().find_map(|ext| {
        if ext.domain != EnumValue::from(MediaDomain::MEDIA_DOMAIN_ANIME) {
            return None;
        }
        let provider = ext.provider.trim();
        if provider.eq_ignore_ascii_case("mal") || provider.eq_ignore_ascii_case("myanimelist") {
            let parsed = ext.value.trim().parse::<u64>().ok()?;
            if parsed > 0 { Some(parsed) } else { None }
        } else {
            None
        }
    })
}

/// Probe AniSkip API reachability (both `200 OK` and `404 Not Found` indicate a healthy API).
pub async fn check_health(
    http: &Client,
    api_base_url: &str,
    user_agent: &str,
    rate_limit: &RwLock<Option<RateLimitSnapshot>>,
) -> Result<(), AniSkipError> {
    fetch_skip_segments(http, api_base_url, user_agent, 1, 1, None, rate_limit)
        .await
        .map(|_| ())
}

/// Query AniSkip `/v2/skip-times/{mal_id}/{episode_number}` and map intervals to [`MediaSegment`].
///
/// A `404 Not Found` response or `found: false` degrades gracefully to an empty segment list.
pub async fn fetch_skip_segments(
    http: &Client,
    api_base_url: &str,
    user_agent: &str,
    mal_id: u64,
    episode_number: u32,
    duration_seconds: Option<f64>,
    rate_limit: &RwLock<Option<RateLimitSnapshot>>,
) -> Result<Vec<MediaSegment>, AniSkipError> {
    let url = build_skip_times_url(api_base_url, mal_id, episode_number, duration_seconds)?;
    if rate_limit
        .read()
        .await
        .as_ref()
        .is_some_and(RateLimitSnapshot::blocked)
    {
        return Err(AniSkipError::RateLimited(
            "waiting for AniSkip quota reset".into(),
        ));
    }
    let mut resp = http
        .get(url)
        .header(USER_AGENT, user_agent)
        .header(ACCEPT, "application/json")
        .send()
        .await
        .map_err(|err| AniSkipError::Upstream(format!("skip-times request failed: {err}")))?;

    record_rate_limit(resp.headers(), resp.status(), rate_limit).await;

    match resp.status() {
        StatusCode::NOT_FOUND => return Ok(Vec::new()),
        StatusCode::TOO_MANY_REQUESTS => {
            return Err(AniSkipError::RateLimited(
                "AniSkip API rate limit exceeded".into(),
            ));
        }
        status if !status.is_success() => {
            return Err(AniSkipError::Upstream(format!(
                "AniSkip API returned HTTP {}",
                status.as_u16()
            )));
        }
        _ => {}
    }

    const RESPONSE_LIMIT: usize = 256 * 1024;
    let mut body = Vec::new();
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|_| AniSkipError::Upstream("incomplete AniSkip response".into()))?
    {
        if chunk.len() > RESPONSE_LIMIT - body.len() {
            return Err(AniSkipError::Upstream(
                "AniSkip response exceeded 256 KiB".into(),
            ));
        }
        body.extend_from_slice(&chunk);
    }
    let dto: SkipTimesResponseDto = serde_json::from_slice(&body).map_err(|err| {
        AniSkipError::Upstream(format!("failed to decode AniSkip response JSON: {err}"))
    })?;

    if !dto.found {
        return Ok(Vec::new());
    }

    let mut segments: Vec<MediaSegment> = dto
        .results
        .into_iter()
        .filter_map(|entry| {
            let kind = map_skip_type(&entry.skip_type)?;
            let start = entry.interval.start_time;
            let end = entry.interval.end_time;
            if !start.is_finite() || !end.is_finite() || start < 0.0 || end <= start {
                return None;
            }
            Some(MediaSegment {
                kind: EnumValue::from(kind),
                start_seconds: start,
                end_seconds: end,
                source_plugin_id: PLUGIN_ID.to_owned(),
                ..Default::default()
            })
        })
        .collect();

    segments.sort_by(|a, b| {
        a.start_seconds
            .total_cmp(&b.start_seconds)
            .then_with(|| a.end_seconds.total_cmp(&b.end_seconds))
    });

    Ok(segments)
}

fn build_skip_times_url(
    api_base_url: &str,
    mal_id: u64,
    episode_number: u32,
    duration_seconds: Option<f64>,
) -> Result<Url, AniSkipError> {
    let base = api_base_url.trim_end_matches('/');
    let raw = format!("{base}/v2/skip-times/{mal_id}/{episode_number}");
    let mut url = validate_http_url(&raw, "ANISKIP_API_BASE")
        .map_err(|err| AniSkipError::Upstream(err.to_string()))?;

    let ep_len = duration_seconds
        .filter(|d| d.is_finite() && *d >= 0.0)
        .unwrap_or(0.0);
    let ep_len_str = format_episode_length(ep_len);

    url.query_pairs_mut()
        .append_pair("types", "op")
        .append_pair("types", "ed")
        .append_pair("types", "recap")
        .append_pair("types", "mixed-op")
        .append_pair("types", "mixed-ed")
        .append_pair("episodeLength", &ep_len_str);

    Ok(url)
}

fn format_episode_length(seconds: f64) -> String {
    if (seconds.fract()).abs() < f64::EPSILON {
        format!("{:.0}", seconds)
    } else {
        format!("{seconds:.3}")
            .trim_end_matches('0')
            .trim_end_matches('.')
            .to_owned()
    }
}

fn map_skip_type(skip_type: &str) -> Option<MediaSegmentKind> {
    match skip_type.trim().to_ascii_lowercase().as_str() {
        "op" | "mixed-op" => Some(MediaSegmentKind::MEDIA_SEGMENT_KIND_INTRO),
        "ed" | "mixed-ed" => Some(MediaSegmentKind::MEDIA_SEGMENT_KIND_OUTRO),
        "recap" => Some(MediaSegmentKind::MEDIA_SEGMENT_KIND_RECAP),
        _ => None,
    }
}

async fn record_rate_limit(
    headers: &HeaderMap,
    status: StatusCode,
    store: &RwLock<Option<RateLimitSnapshot>>,
) {
    let limit = first_u32_header(headers, &["x-ratelimit-limit", "ratelimit-limit"]);
    let remaining = first_u32_header(headers, &["x-ratelimit-remaining", "ratelimit-remaining"]);

    let limited = status == StatusCode::TOO_MANY_REQUESTS;
    if !limited && remaining.is_none() {
        return;
    }
    let reset_at_unix = first_reset_header(
        headers,
        &["retry-after", "x-ratelimit-reset", "ratelimit-reset"],
    );
    let mut current = store.write().await;
    // A previous request may complete out of order. Do not shorten an
    // active cooldown, even if the provider sends a second, shorter one.
    if current.as_ref().is_some_and(|bucket| {
        bucket.blocked() && (!limited || bucket.reset_at_unix >= reset_at_unix)
    }) {
        return;
    }
    *current = Some(RateLimitSnapshot {
        limit: limit.unwrap_or(0),
        remaining: if limited { 0 } else { remaining.unwrap_or(0) },
        reset_at_unix,
    });
}

fn first_u32_header(headers: &HeaderMap, names: &[&str]) -> Option<u32> {
    names.iter().find_map(|name| {
        headers
            .get(*name)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.trim().parse::<u32>().ok())
    })
}

fn first_reset_header(headers: &HeaderMap, names: &[&str]) -> Option<i64> {
    names.iter().find_map(|name| {
        let raw = headers.get(*name)?.to_str().ok()?.trim();
        if let Ok(parsed) = raw.parse::<i64>() {
            if *name != "retry-after" && (1_000_000_001..=253_402_300_799).contains(&parsed) {
                return Some(parsed);
            }
            if parsed >= 0 {
                // Round up relative seconds, so callers never retry early.
                let now = OffsetDateTime::now_utc();
                return now
                    .unix_timestamp()
                    .checked_add(parsed)?
                    .checked_add(i64::from(parsed > 0 && now.nanosecond() > 0))
                    .filter(|t| *t <= 253_402_300_799);
            }
        }
        OffsetDateTime::parse(raw, &Rfc3339)
            .or_else(|_| OffsetDateTime::parse(raw, &time::format_description::well_known::Rfc2822))
            .ok()
            .map(OffsetDateTime::unix_timestamp)
    })
}

#[derive(Debug, Deserialize)]
struct SkipTimesResponseDto {
    found: bool,
    #[serde(default)]
    results: Vec<SkipTimeEntryDto>,
}

#[derive(Debug, Deserialize)]
struct SkipTimeEntryDto {
    interval: SkipIntervalDto,
    #[serde(rename = "skipType")]
    skip_type: String,
}

#[derive(Debug, Deserialize)]
struct SkipIntervalDto {
    #[serde(rename = "startTime")]
    start_time: f64,
    #[serde(rename = "endTime")]
    end_time: f64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn stale_success_cannot_shorten_retry_after_and_expired_limits_recover() {
        let store = RwLock::new(None);
        let mut headers = HeaderMap::new();
        headers.insert("retry-after", "60".parse().unwrap());
        record_rate_limit(&headers, StatusCode::TOO_MANY_REQUESTS, &store).await;
        let first_reset = store.read().await.as_ref().unwrap().reset_at_unix;

        headers.insert("retry-after", "1".parse().unwrap());
        record_rate_limit(&headers, StatusCode::TOO_MANY_REQUESTS, &store).await;
        headers.clear();
        headers.insert("x-ratelimit-remaining", "16".parse().unwrap());
        record_rate_limit(&headers, StatusCode::OK, &store).await;
        {
            let mut current = store.write().await;
            let previous = current.as_mut().unwrap();
            assert_eq!(previous.reset_at_unix, first_reset);
            assert!(previous.blocked());
            previous.reset_at_unix = Some(0);
            assert!(!previous.blocked());
        }
        record_rate_limit(&headers, StatusCode::OK, &store).await;
        assert_eq!(store.read().await.as_ref().unwrap().remaining, 16);
    }

    #[test]
    fn retry_after_accepts_http_date() {
        let mut headers = HeaderMap::new();
        headers.insert(
            "retry-after",
            "Wed, 21 Oct 2015 07:28:00 GMT".parse().unwrap(),
        );
        assert_eq!(
            first_reset_header(&headers, &["retry-after"]),
            Some(1_445_412_480)
        );
    }
}
