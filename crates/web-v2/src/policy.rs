//! URL policy: only http/https, and never a literal private, loopback,
//! link-local, or carrier-grade-NAT address. This is a synchronous, network-free
//! guard so it is fully unit-testable; it stops the common SSRF vectors
//! (cloud metadata IPs, localhost services, `file://`) before a browser is
//! pointed at a URL.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use url::Url;

use crate::error::{Result, WebError};

/// Validate a URL for browser navigation.
pub fn validate_url(raw: &str) -> Result<Url> {
    let trimmed = raw.trim();
    let url = Url::parse(trimmed)
        .map_err(|e| WebError::InvalidUrl(trimmed.to_string(), e.to_string()))?;
    match url.scheme() {
        "http" | "https" => {}
        other => {
            return Err(WebError::BlockedUrl(
                trimmed.to_string(),
                format!("scheme '{other}' is not allowed; only http and https"),
            ));
        }
    }
    let host = url
        .host_str()
        .ok_or_else(|| WebError::BlockedUrl(trimmed.to_string(), "missing host".into()))?;
    if is_blocked_host(host) {
        return Err(WebError::BlockedUrl(
            trimmed.to_string(),
            "host is a private, loopback, or internal address".into(),
        ));
    }
    Ok(url)
}

/// True when the host must not be navigated to.
fn is_blocked_host(host: &str) -> bool {
    let host = host.trim().trim_end_matches('.').to_ascii_lowercase();
    if host.is_empty() {
        return true;
    }
    // Internal names that never belong on the public web.
    if host == "localhost"
        || host.ends_with(".localhost")
        || host.ends_with(".local")
        || host.ends_with(".internal")
        || host == "metadata"
        || host == "metadata.google.internal"
    {
        return true;
    }
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    if let Ok(ip) = bare.parse::<IpAddr>() {
        return is_private_ip(ip);
    }
    false
}

/// True for loopback, private (RFC1918 / ULA), link-local, unspecified,
/// multicast, and carrier-grade-NAT (100.64/10) addresses.
fn is_private_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || v4.is_unspecified()
                || v4.is_multicast()
                || in_cgnat(v4)
        }
        IpAddr::V6(v6) => {
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || is_unique_local(v6)
                || is_ipv6_link_local(v6)
                || ipv4_mapped_is_private(v6)
        }
    }
}

fn in_cgnat(v4: Ipv4Addr) -> bool {
    let [a, b, ..] = v4.octets();
    a == 100 && (64..=127).contains(&b)
}

fn is_unique_local(v6: Ipv6Addr) -> bool {
    // fc00::/7
    (v6.segments()[0] & 0xfe00) == 0xfc00
}

fn is_ipv6_link_local(v6: Ipv6Addr) -> bool {
    // fe80::/10
    (v6.segments()[0] & 0xffc0) == 0xfe80
}

fn ipv4_mapped_is_private(v6: Ipv6Addr) -> bool {
    // ::ffff:a.b.c.d
    if let Some(v4) = v6.to_ipv4_mapped() {
        return is_private_ip(IpAddr::V4(v4));
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allows_public_http_and_https() {
        assert!(validate_url("https://example.com").is_ok());
        assert!(validate_url("http://example.org/path?q=1").is_ok());
    }

    #[test]
    fn rejects_non_http_schemes() {
        assert!(validate_url("file:///etc/passwd").is_err());
        assert!(validate_url("ftp://example.com").is_err());
        assert!(validate_url("javascript:alert(1)").is_err());
    }

    #[test]
    fn rejects_invalid_urls() {
        assert!(validate_url("not a url").is_err());
        assert!(validate_url("https://").is_err());
    }

    #[test]
    fn rejects_localhost_and_internal_names() {
        assert!(validate_url("http://localhost/").is_err());
        assert!(validate_url("http://service.local/").is_err());
        assert!(validate_url("http://foo.internal/").is_err());
        assert!(validate_url("http://metadata.google.internal/").is_err());
    }

    #[test]
    fn rejects_private_and_loopback_ipv4() {
        for host in [
            "http://127.0.0.1/",
            "http://10.0.0.5/",
            "http://172.16.0.1/",
            "http://192.168.1.1/",
            "http://169.254.169.254/", // cloud metadata
            "http://100.64.0.1/",      // CGNAT
            "http://0.0.0.0/",
            "http://224.0.0.1/",
        ] {
            assert!(validate_url(host).is_err(), "expected block for {host}");
        }
    }

    #[test]
    fn rejects_private_and_loopback_ipv6() {
        for host in [
            "http://[::1]/",
            "http://[fc00::1]/",
            "http://[fd12:3456::1]/",
            "http://[fe80::1]/",
            "http://[::ffff:127.0.0.1]/",
        ] {
            assert!(validate_url(host).is_err(), "expected block for {host}");
        }
    }

    #[test]
    fn allows_public_ipv4_literal() {
        assert!(validate_url("http://8.8.8.8/").is_ok());
        assert!(validate_url("http://93.184.216.34/").is_ok());
    }

    #[test]
    fn trims_surrounding_whitespace_and_trailing_dot() {
        assert!(validate_url("  https://example.com/  ").is_ok());
        assert!(validate_url("http://example.com./").is_ok());
    }
}
