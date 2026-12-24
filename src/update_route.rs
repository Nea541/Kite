//! User-selectable route for update checks and downloads.
//!
//! The route is deliberately local to the updater. It never changes how the
//! rest of Kite talks to the network.
//!
//! - Empty text means GitHub directly.
//! - `https://mirror.example.com/` prefixes every GitHub update URL.
//! - `host:port` (including `[::1]:7890`) is an HTTP proxy.
//!
//! A configured route is tried first. If it cannot carry the request, Kite
//! falls back to GitHub directly and reports that fallback to the UI instead of
//! switching silently.

use std::fmt;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use url::Url;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdateRoute {
    Direct,
    HttpsPrefix { prefix: String, host: String },
    HttpProxy { address: String },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpdateRouteError {
    NotHttps,
    Socks,
    Unrecognized,
}

impl UpdateRouteError {
    pub const fn code(self) -> &'static str {
        match self {
            Self::NotHttps => "update_route_not_https",
            Self::Socks => "update_route_socks_unsupported",
            Self::Unrecognized => "update_route_unrecognized",
        }
    }
}

impl fmt::Display for UpdateRouteError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::NotHttps => "镜像地址必须以 https:// 开头",
            Self::Socks => "更新路线不支持 SOCKS 代理，请填写 HTTP 代理，例如 127.0.0.1:7890",
            Self::Unrecognized => "请输入 HTTPS 镜像地址或 HTTP 代理 host:port",
        })
    }
}

impl std::error::Error for UpdateRouteError {}

impl UpdateRoute {
    pub fn parse(input: &str) -> Result<Self, UpdateRouteError> {
        let text = input.trim();
        if text.is_empty() {
            return Ok(Self::Direct);
        }
        let lower = text.to_ascii_lowercase();
        if lower.starts_with("socks") {
            return Err(UpdateRouteError::Socks);
        }
        if lower.starts_with("https://") {
            if text.contains(char::is_whitespace) {
                return Err(UpdateRouteError::Unrecognized);
            }
            let url = Url::parse(text).map_err(|_| UpdateRouteError::Unrecognized)?;
            if url.scheme() != "https" {
                return Err(UpdateRouteError::NotHttps);
            }
            let host = url
                .host_str()
                .filter(|host| !host.is_empty())
                .ok_or(UpdateRouteError::Unrecognized)?;
            if url.query().is_some() || url.fragment().is_some() {
                return Err(UpdateRouteError::Unrecognized);
            }
            let mut prefix = text.to_string();
            if !prefix.ends_with('/') {
                prefix.push('/');
            }
            return Ok(Self::HttpsPrefix {
                prefix,
                host: host.to_string(),
            });
        }
        if lower.contains("://") {
            return Err(UpdateRouteError::NotHttps);
        }
        if is_host_port(text) {
            return Ok(Self::HttpProxy {
                address: text.to_string(),
            });
        }
        Err(UpdateRouteError::Unrecognized)
    }

    /// Settings may contain a half-written route. Invalid text behaves as a
    /// direct connection, while Settings itself shows the validation message.
    pub fn from_setting(input: &str) -> Self {
        Self::parse(input).unwrap_or(Self::Direct)
    }

    pub fn requested_url(&self, url: &str) -> String {
        match self {
            Self::HttpsPrefix { prefix, .. } => format!("{prefix}{url}"),
            Self::Direct | Self::HttpProxy { .. } => url.to_string(),
        }
    }

    pub fn proxy_url(&self) -> Option<String> {
        match self {
            Self::HttpProxy { address } => Some(format!("http://{address}")),
            Self::Direct | Self::HttpsPrefix { .. } => None,
        }
    }

    pub fn host(&self) -> Option<&str> {
        match self {
            Self::Direct => None,
            Self::HttpsPrefix { host, .. } => Some(host),
            Self::HttpProxy { address } => Some(address),
        }
    }

    pub const fn kind(&self) -> &'static str {
        match self {
            Self::Direct => "direct",
            Self::HttpsPrefix { .. } => "https_prefix",
            Self::HttpProxy { .. } => "http_proxy",
        }
    }

    pub const fn is_direct(&self) -> bool {
        matches!(self, Self::Direct)
    }
}

fn is_host_port(text: &str) -> bool {
    let Some((host, port)) = text.rsplit_once(':') else {
        return false;
    };
    let port_ok = port.parse::<u16>().is_ok_and(|port| port > 0);
    let host_ok = if let Some(inner) = host
        .strip_prefix('[')
        .and_then(|host| host.strip_suffix(']'))
    {
        inner.parse::<std::net::Ipv6Addr>().is_ok()
    } else {
        !host.is_empty()
            && host.chars().all(|character| {
                character.is_ascii_alphanumeric() || character == '.' || character == '-'
            })
    };
    port_ok && host_ok
}

pub fn validate_update_route(input: &str) -> Result<(), String> {
    UpdateRoute::parse(input)
        .map(|_| ())
        .map_err(|error| error.to_string())
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct UpdateRouteStatus {
    pub kind: String,
    pub host: String,
    #[serde(default)]
    pub fell_back: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback_reason: Option<String>,
}

impl UpdateRouteStatus {
    fn route(route: &UpdateRoute) -> Option<Self> {
        route.host().map(|host| Self {
            kind: route.kind().to_string(),
            host: host.to_string(),
            fell_back: false,
            fallback_reason: None,
        })
    }

    fn fell_back(route: &UpdateRoute, reason: String) -> Option<Self> {
        route.host().map(|host| Self {
            kind: route.kind().to_string(),
            host: host.to_string(),
            fell_back: true,
            fallback_reason: Some(reason.chars().take(400).collect()),
        })
    }
}

#[derive(Debug)]
pub(crate) struct RouteTrace {
    route: UpdateRoute,
    status: Mutex<Option<UpdateRouteStatus>>,
}

impl RouteTrace {
    pub(crate) fn new(route: UpdateRoute) -> Self {
        Self {
            route,
            status: Mutex::new(None),
        }
    }

    pub(crate) fn record_route_success(&self) {
        if self.route.is_direct() {
            return;
        }
        let Ok(mut status) = self.status.lock() else {
            return;
        };
        if status.is_none() {
            *status = UpdateRouteStatus::route(&self.route);
        }
    }

    pub(crate) fn record_fallback(&self, reason: impl Into<String>) {
        if self.route.is_direct() {
            return;
        }
        let Ok(mut status) = self.status.lock() else {
            return;
        };
        if status.as_ref().is_some_and(|status| status.fell_back) {
            return;
        }
        *status = UpdateRouteStatus::fell_back(&self.route, reason.into());
    }

    pub(crate) fn status(&self) -> Option<UpdateRouteStatus> {
        self.status.lock().ok().and_then(|status| status.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_https_address_is_a_prefix() {
        assert_eq!(
            UpdateRoute::parse(" https://mirror.example.com ").unwrap(),
            UpdateRoute::HttpsPrefix {
                prefix: "https://mirror.example.com/".into(),
                host: "mirror.example.com".into(),
            }
        );
        let route = UpdateRoute::parse("https://mirror.example.com/gh/").unwrap();
        assert_eq!(
            route.requested_url("https://github.com/o/r/releases/download/v1/a.zip"),
            "https://mirror.example.com/gh/https://github.com/o/r/releases/download/v1/a.zip"
        );
        assert_eq!(route.proxy_url(), None);
    }

    #[test]
    fn a_host_and_port_is_an_http_proxy() {
        for text in ["127.0.0.1:7890", "proxy.example.com:8080", "[::1]:7890"] {
            let route = UpdateRoute::parse(text).unwrap();
            let expected = format!("http://{text}");
            assert_eq!(route.proxy_url().as_deref(), Some(expected.as_str()));
            assert_eq!(
                route.requested_url("https://github.com/x"),
                "https://github.com/x"
            );
        }
    }

    #[test]
    fn empty_is_github_directly() {
        assert_eq!(UpdateRoute::parse("  ").unwrap(), UpdateRoute::Direct);
        assert_eq!(UpdateRoute::Direct.host(), None);
        assert_eq!(
            UpdateRoute::Direct.requested_url("https://github.com/x"),
            "https://github.com/x"
        );
        assert_eq!(
            UpdateRoute::from_setting("socks5://127.0.0.1:7890"),
            UpdateRoute::Direct
        );
    }

    #[test]
    fn unusable_routes_say_why() {
        assert_eq!(
            UpdateRoute::parse("http://mirror.example.com/"),
            Err(UpdateRouteError::NotHttps)
        );
        assert_eq!(
            UpdateRoute::parse("socks5://127.0.0.1:7891"),
            Err(UpdateRouteError::Socks)
        );
        for text in [
            "127.0.0.1",
            "127.0.0.1:0",
            "127.0.0.1:99999",
            "mirror",
            "https://",
            "a b:80",
            "https://mirror.example.com/?token=x",
        ] {
            assert_eq!(
                UpdateRoute::parse(text),
                Err(UpdateRouteError::Unrecognized),
                "{text}"
            );
        }
    }

    #[test]
    fn trace_preserves_route_success_and_reports_fallback() {
        let route = UpdateRoute::parse("127.0.0.1:7890").unwrap();
        let trace = RouteTrace::new(route.clone());
        trace.record_route_success();
        let status = trace.status().unwrap();
        assert_eq!(status.kind, "http_proxy");
        assert_eq!(status.host, "127.0.0.1:7890");
        assert!(!status.fell_back);

        let trace = RouteTrace::new(route);
        trace.record_route_success();
        trace.record_fallback("connection refused");
        let status = trace.status().unwrap();
        assert!(status.fell_back);
        assert_eq!(
            status.fallback_reason.as_deref(),
            Some("connection refused")
        );
    }
}
