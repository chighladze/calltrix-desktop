use std::net::{IpAddr, SocketAddr, ToSocketAddrs};
use std::sync::Arc;

use crate::models::AppSettings;

use super::SipEngine;

pub(super) fn get_local_ip() -> String {
    match std::net::UdpSocket::bind("0.0.0.0:0") {
        Ok(s) => {
            let _ = s.connect("8.8.8.8:53");
            s.local_addr()
                .map(|a| a.ip().to_string())
                .unwrap_or_else(|_| "127.0.0.1".into())
        }
        Err(_) => "127.0.0.1".into(),
    }
}

impl SipEngine {
    pub(super) fn signaling_contact(&self, peer: SocketAddr) -> (String, u16) {
        if let Some(local) = self
            .socket
            .as_ref()
            .and_then(|socket| socket.local_stream_addr(peer))
        {
            (local.ip().to_string(), local.port())
        } else {
            (self.contact_ip(), self.local_port())
        }
    }

    // A stream connects to the configured service, never a UDP SRV target.
    // For TLS, keep the original server name for certificate verification.
    pub(super) async fn resolve_stream_peer(&self, host: &str, port: u16) -> Option<SocketAddr> {
        let settings = self.get_current_settings().unwrap_or_default();
        let lookup = async {
            if settings.nameserver.trim().is_empty() {
                return tokio::net::lookup_host((host, port))
                    .await
                    .ok()?
                    .find(SocketAddr::is_ipv4);
            }
            use hickory_resolver::config::{NameServerConfig, ResolverConfig};
            use hickory_resolver::net::runtime::TokioRuntimeProvider;
            use hickory_resolver::Resolver;
            let ns = settings.nameserver.trim().parse().ok()?;
            let config = ResolverConfig::from_parts(None, vec![], vec![NameServerConfig::udp(ns)]);
            let resolver = Resolver::builder_with_config(config, TokioRuntimeProvider::default())
                .build()
                .ok()?;
            let answer = resolver.lookup_ip(host).await.ok()?;
            let ip = answer.iter().find(IpAddr::is_ipv4)?;
            Some(SocketAddr::new(ip, port))
        };
        tokio::time::timeout(std::time::Duration::from_secs(6), lookup)
            .await
            .ok()
            .flatten()
    }

    pub(super) fn contact_ip(&self) -> String {
        self.local_ip.clone()
    }

    pub(super) fn via_rport_param(&self) -> &'static str {
        if self
            .get_current_settings()
            .as_ref()
            .map(|s| s.rport)
            .unwrap_or(true)
        {
            ";rport"
        } else {
            ""
        }
    }

    pub fn set_settings_manager(&self, mgr: Arc<crate::settings::SettingsManager>) {
        *self.settings.write() = Some(mgr);
    }

    pub(super) fn get_current_settings(&self) -> Option<AppSettings> {
        self.settings.read().as_ref().map(|mgr| mgr.get_settings())
    }

    pub(super) fn local_port(&self) -> u16 {
        self.socket
            .as_ref()
            .and_then(|s| s.local_addr().ok())
            .map(|a| a.port())
            .unwrap_or(5060)
    }

    pub(super) fn resolve_sip_addr(&self, server: &str, default_port: u16) -> Option<SocketAddr> {
        let settings = self.get_current_settings().unwrap_or_default();
        resolve_addr_with_policy(server, default_port, &settings)
    }
}

fn resolve_addr(server: &str, default_port: u16) -> Option<SocketAddr> {
    let address = if server.contains(':') {
        server.to_string()
    } else {
        format!("{server}:{default_port}")
    };
    address.to_socket_addrs().ok()?.find(SocketAddr::is_ipv4)
}

fn resolve_addr_with_policy(
    server: &str,
    default_port: u16,
    settings: &AppSettings,
) -> Option<SocketAddr> {
    if settings.dns_srv && !server.contains(':') {
        if let Some(addr) = resolve_sip_srv(server, settings) {
            return Some(addr);
        }
    }

    resolve_addr_with_optional_nameserver(server, default_port, settings)
}

fn resolve_sip_srv(server: &str, settings: &AppSettings) -> Option<SocketAddr> {
    use hickory_resolver::config::{NameServerConfig, ResolverConfig};
    use hickory_resolver::net::runtime::TokioRuntimeProvider;
    use hickory_resolver::proto::rr::RData;
    use hickory_resolver::{Resolver, TokioResolver};

    let resolver = if settings.nameserver.trim().is_empty() {
        TokioResolver::builder_tokio().ok()?.build().ok()?
    } else {
        let ns_ip: IpAddr = settings.nameserver.trim().parse().ok()?;
        let cfg = ResolverConfig::from_parts(None, vec![], vec![NameServerConfig::udp(ns_ip)]);
        Resolver::builder_with_config(cfg, TokioRuntimeProvider::default())
            .build()
            .ok()?
    };

    let lookup = tauri::async_runtime::block_on(async {
        resolver
            .srv_lookup(format!("_sip._udp.{server}"))
            .await
            .ok()
    })?;
    for record in lookup.answers() {
        let RData::SRV(srv) = &record.data else {
            continue;
        };

        let target = srv.target.to_utf8();
        let host = target.trim_end_matches('.');
        let address = format!("{}:{}", host, srv.port);
        if let Some(addr) = address.to_socket_addrs().ok()?.find(SocketAddr::is_ipv4) {
            return Some(addr);
        }
    }

    None
}

fn resolve_addr_with_optional_nameserver(
    server: &str,
    default_port: u16,
    settings: &AppSettings,
) -> Option<SocketAddr> {
    if settings.nameserver.trim().is_empty() {
        return resolve_addr(server, default_port);
    }

    use hickory_resolver::config::{NameServerConfig, ResolverConfig};
    use hickory_resolver::net::runtime::TokioRuntimeProvider;
    use hickory_resolver::Resolver;

    let ns_ip: IpAddr = settings.nameserver.trim().parse().ok()?;
    let cfg = ResolverConfig::from_parts(None, vec![], vec![NameServerConfig::udp(ns_ip)]);
    let resolver = Resolver::builder_with_config(cfg, TokioRuntimeProvider::default())
        .build()
        .ok()?;

    let (host, port) = if server.contains(':') {
        let mut parts = server.rsplitn(2, ':');
        let p = parts.next().and_then(|v| v.parse::<u16>().ok())?;
        let h = parts.next()?.to_string();
        (h, p)
    } else {
        (server.to_string(), default_port)
    };

    let response = tauri::async_runtime::block_on(async { resolver.lookup_ip(host).await.ok() })?;
    let ip = response.iter().find(IpAddr::is_ipv4)?;
    Some(SocketAddr::new(ip, port))
}
