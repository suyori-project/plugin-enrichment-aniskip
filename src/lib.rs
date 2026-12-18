//! Official Suyori AniSkip playback enrichment plugin.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod client;
pub mod config;
pub mod service;

use std::sync::Arc;

use suyori_contracts::connectrpc::Router;
use suyori_contracts::suyori::plugin::v1::PlaybackEnrichmentPluginServiceExt;
use suyori_plugin_sdk::PluginServer;

pub use config::{AniSkipConfig, AniSkipConfigError};
pub use service::{AniSkipPlugin, PLUGIN_ID, PLUGIN_LICENSE_SPDX, PLUGIN_NAME};

fn server(config: AniSkipConfig) -> PluginServer {
    let plugin = AniSkipPlugin::new(config);
    let shared = Arc::new(plugin.clone());
    PluginServer::with_lifecycle(plugin)
        .register(|router| PlaybackEnrichmentPluginServiceExt::register(shared, router))
}

/// Assemble the lifecycle and enrichment services for in-process ConnectRPC consumers.
pub fn build_router(config: AniSkipConfig) -> Router {
    server(config).into_router()
}

/// Mount the same RPCs and a live health probe on the standalone or multiplexed server.
pub fn build_axum_router(config: AniSkipConfig) -> suyori_plugin_sdk::axum::Router {
    server(config).into_axum_router()
}
