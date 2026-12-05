//! Client IP address, aware of reverse proxies.
//!
//! The TCP peer of a request behind a reverse proxy (nginx, a load balancer,
//! Docker's port forwarding) is the proxy, not the client. Proxies append the
//! address they received the request from to `X-Forwarded-For`. Only entries
//! added by **our** proxies can be trusted: the client controls everything
//! further left.
//!
//! `TRUSTED_PROXY_HOPS` is the number of proxies in front of the app:
//!
//! | Setup | `TRUSTED_PROXY_HOPS` | Client IP |
//! |---|---|---|
//! | Clients connect directly | `0` | TCP peer; `X-Forwarded-For` ignored |
//! | One proxy (nginx) | `1` | last `X-Forwarded-For` entry |
//! | CDN then nginx | `2` | second-to-last entry |
//!
//! A too high value lets clients spoof their IP; a too low value makes all
//! clients share the proxy's IP.

use std::convert::Infallible;
use std::net::{IpAddr, SocketAddr};

use axum::extract::{ConnectInfo, FromRequestParts};
use axum::http::HeaderMap;
use axum::http::request::Parts;

/// Number of trusted proxies, inserted into request extensions by the `fw`
/// crate. Absent means 0.
#[derive(Debug, Clone, Copy, Default)]
pub struct TrustedProxies(pub usize);

/// Best known client address; `None` only when the server runs without
/// `ConnectInfo` (e.g. in tests) and no trusted header is present.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClientIp(pub Option<IpAddr>);

impl<S: Send + Sync> FromRequestParts<S> for ClientIp {
    type Rejection = Infallible;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        Ok(ClientIp(client_ip(parts)))
    }
}

pub fn client_ip(parts: &Parts) -> Option<IpAddr> {
    from_parts(&parts.extensions, &parts.headers)
}

/// Same as [`client_ip`], for middleware that holds a whole request.
pub fn from_request<B>(req: &axum::http::Request<B>) -> Option<IpAddr> {
    from_parts(req.extensions(), req.headers())
}

fn from_parts(extensions: &axum::http::Extensions, headers: &HeaderMap) -> Option<IpAddr> {
    let peer = extensions
        .get::<ConnectInfo<SocketAddr>>()
        .map(|ConnectInfo(addr)| addr.ip());
    let hops = extensions
        .get::<TrustedProxies>()
        .copied()
        .unwrap_or_default()
        .0;
    resolve(peer, headers, hops)
}

/// Walks from the TCP peer leftwards through `X-Forwarded-For`, one entry per
/// trusted hop, and stops early at a missing or unparsable entry.
fn resolve(peer: Option<IpAddr>, headers: &HeaderMap, hops: usize) -> Option<IpAddr> {
    if hops == 0 {
        return peer;
    }
    let forwarded: Vec<&str> = headers
        .get_all("x-forwarded-for")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .map(str::trim)
        .collect();

    let mut current = peer;
    for entry in forwarded.iter().rev().take(hops) {
        match entry.parse::<IpAddr>() {
            Ok(ip) => current = Some(ip),
            Err(_) => break,
        }
    }
    current
}

#[cfg(test)]
mod tests {
    use axum::http::HeaderValue;

    use super::*;

    fn headers(values: &[&str]) -> HeaderMap {
        let mut h = HeaderMap::new();
        for v in values {
            h.append("x-forwarded-for", HeaderValue::from_str(v).unwrap());
        }
        h
    }

    fn ip(s: &str) -> Option<IpAddr> {
        Some(s.parse().unwrap())
    }

    #[test]
    fn ignores_header_without_trusted_proxies() {
        let h = headers(&["1.1.1.1"]);
        assert_eq!(resolve(ip("10.0.0.1"), &h, 0), ip("10.0.0.1"));
    }

    #[test]
    fn takes_entries_added_by_trusted_proxies() {
        // client spoofed 6.6.6.6; real client 1.1.1.1 was added by the CDN,
        // the CDN address 2.2.2.2 by nginx, nginx is the peer.
        let h = headers(&["6.6.6.6, 1.1.1.1", "2.2.2.2"]);
        assert_eq!(resolve(ip("10.0.0.1"), &h, 1), ip("2.2.2.2"));
        assert_eq!(resolve(ip("10.0.0.1"), &h, 2), ip("1.1.1.1"));
    }

    #[test]
    fn stops_at_missing_or_invalid_entries() {
        assert_eq!(resolve(ip("10.0.0.1"), &headers(&[]), 1), ip("10.0.0.1"));
        let h = headers(&["1.1.1.1, garbage"]);
        assert_eq!(resolve(ip("10.0.0.1"), &h, 2), ip("10.0.0.1"));
    }
}
