//! Session configuration and construction.
//!
//! Discovery and listening are configuration, not policy baked into the
//! adapter: a normal client uses [`SessionConfig::standard`], while tests use
//! [`SessionConfig::loopback`] and never touch the network beyond localhost.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::path::PathBuf;

use anon_engine_core::EngineError;
use rbtorrent::{AlertCategory, IpFilter, ListenEndpoint, Session, SessionParams, SettingsPack};

use crate::mapping::{map_engine_error, map_settings_error};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionConfig {
    /// Addresses to listen on; port `0` lets the system choose.
    pub listen: Vec<(String, u16)>,
    /// Interfaces for outgoing connections; empty means "let the engine choose".
    pub outgoing_interfaces: Vec<String>,
    pub enable_dht: bool,
    pub enable_lsd: bool,
    pub enable_upnp: bool,
    pub enable_natpmp: bool,
    pub enable_utp: bool,
    /// Where native resume data is kept; `None` restarts every torrent from
    /// its URI or `.torrent` without libtorrent resume data.
    pub resume_dir: Option<PathBuf>,
}

impl SessionConfig {
    /// Normal BitTorrent behaviour: listen everywhere, use DHT, LSD, UPnP,
    /// NAT-PMP and uTP.
    pub fn standard() -> SessionConfig {
        SessionConfig {
            // IPv4 only for now. Listening on [::] on a network without
            // global IPv6 makes libtorrent resolve trackers to AAAA,
            // mark the endpoints unreachable and report "skipping
            // tracker announce (unreachable)" for every tracker about a
            // minute in, even though IPv4 announces work. IPv6 returns
            // when connectivity can be detected instead of assumed.
            listen: vec![("0.0.0.0".to_owned(), 0)],
            outgoing_interfaces: Vec::new(),
            enable_dht: true,
            enable_lsd: true,
            enable_upnp: true,
            enable_natpmp: true,
            enable_utp: true,
            resume_dir: None,
        }
    }

    /// Keeps libtorrent resume data (pieces, priorities, metadata) below `dir`,
    /// so a restart does not re-check a finished torrent from zero.
    pub fn with_resume_dir(mut self, dir: impl Into<PathBuf>) -> SessionConfig {
        self.resume_dir = Some(dir.into());
        self
    }

    /// Loopback only, with every discovery mechanism disabled. Used by tests
    /// and local fixtures; never by the shipped application.
    pub fn loopback() -> SessionConfig {
        SessionConfig {
            listen: vec![("127.0.0.1".to_owned(), 0)],
            outgoing_interfaces: vec!["127.0.0.1".to_owned()],
            enable_dht: false,
            enable_lsd: false,
            enable_upnp: false,
            enable_natpmp: false,
            enable_utp: false,
            resume_dir: None,
        }
    }
}

impl Default for SessionConfig {
    fn default() -> Self {
        SessionConfig::standard()
    }
}

pub(crate) fn new_session(config: &SessionConfig) -> Result<Session, EngineError> {
    let mut settings = SettingsPack::new();
    let endpoints: Vec<ListenEndpoint> = config
        .listen
        .iter()
        .map(|(host, port)| ListenEndpoint::new(host, *port))
        .collect();
    settings
        .listen_interfaces(&endpoints)
        .map_err(map_settings_error)?;
    if !config.outgoing_interfaces.is_empty() {
        let outgoing: Vec<&str> = config
            .outgoing_interfaces
            .iter()
            .map(String::as_str)
            .collect();
        settings
            .outgoing_interfaces(&outgoing)
            .map_err(map_settings_error)?;
    }
    settings
        .enable_dht(config.enable_dht)
        .enable_lsd(config.enable_lsd)
        .enable_upnp(config.enable_upnp)
        .enable_natpmp(config.enable_natpmp)
        .enable_incoming_utp(config.enable_utp)
        .enable_outgoing_utp(config.enable_utp)
        .enable_incoming_tcp(true)
        .enable_outgoing_tcp(true)
        // Announce to one tracker of every tier, like qBittorrent. Without
        // this, a pasted list whose blank lines put every tracker in its
        // own tier (the ngosang trackers_all.txt format) only ever
        // announces to tier 0 and the rest look dead. Within a tier still
        // only one tracker is announced, so this is not announce-to-all.
        .announce_to_all_tiers(true);
    // Metadata and errors arrive as alerts; without STATUS a metadata event
    // would never leave the engine (found in the T0.4 PoC run). TRACKER
    // carries announce replies, errors, warnings and scrapes for the
    // tracker status shown in the details panel.
    let categories = AlertCategory::ERROR
        | AlertCategory::STATUS
        | AlertCategory::CONNECT
        | AlertCategory::PEER
        | AlertCategory::STORAGE
        | AlertCategory::TRACKER;
    settings.alert_mask(categories.bits_i32());

    let session = Session::new(
        SessionParams::new()
            .settings(&settings)
            .default_extensions(true, false, false),
    )
    .map_err(map_engine_error)?;
    // libtorrent exempts peers on the local network from the global rate
    // limits by default. A limit the user sets is meant for all traffic, so
    // every address is put in the global peer class; without this a LAN or
    // loopback peer simply ignores the setting.
    let mut classes = IpFilter::new().map_err(map_engine_error)?;
    classes
        .add_rule(
            IpAddr::V4(Ipv4Addr::UNSPECIFIED),
            IpAddr::V4(Ipv4Addr::BROADCAST),
            true,
        )
        .map_err(map_engine_error)?;
    classes
        .add_rule(
            IpAddr::V6(Ipv6Addr::UNSPECIFIED),
            IpAddr::V6(Ipv6Addr::from(u128::MAX)),
            true,
        )
        .map_err(map_engine_error)?;
    session
        .set_peer_class_filter(&classes)
        .map_err(map_engine_error)?;
    Ok(session)
}
