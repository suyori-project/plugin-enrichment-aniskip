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

/// Assemble a ConnectRPC [`Router`] exposing `PluginService` and
/// `PlaybackEnrichmentPluginService`.
///
/// Suitable for mounting in-process inside `plugin-runner` or testing in memory.
pub fn build_router(config: AniSkipConfig) -> Router {
    let plugin = AniSkipPlugin::new(config);
    let shared = Arc::new(plugin.clone());
    PluginServer::with_lifecycle(plugin)
        .register(|router| PlaybackEnrichmentPluginServiceExt::register(shared, router))
        .into_router()
}
