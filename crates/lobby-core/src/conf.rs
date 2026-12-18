//! WireGuard .conf parsing (pure, unit-tested). Clean-room: the
//! format is the public wg-quick INI layout; no reference code.
//! Errors name the missing or invalid field only, never key
//! material. Semantic validation mirrors netd's route validation,
//! so a config netd would reject at assign time never imports.

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WgConf {
    pub private_key: String,
    pub addresses: Vec<String>,
    pub dns: Vec<String>,
    pub peer_public_key: String,
    pub preshared_key: Option<String>,
    pub endpoint: String,
    pub allowed_ips: Vec<String>,
    pub keepalive_seconds: Option<u32>,
}

fn list(value: &str) -> Vec<String> {
    value
        .split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

/// Parse one wg-quick config. Both sections and every required
/// field must be present or the whole import fails (atomic).
pub fn parse_wireguard_conf(text: &str) -> Result<WgConf, String> {
    let mut section = "";
    let (mut private_key, mut addresses, mut dns) = (None, Vec::new(), Vec::new());
    let (mut peer, mut psk, mut endpoint, mut allowed, mut keepalive) =
        (None, None, None, Vec::new(), None);
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if line.starts_with('[') {
            section = match line.to_ascii_lowercase().as_str() {
                "[interface]" => "interface",
                "[peer]" => "peer",
                _ => "other",
            };
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let (key, value) = (key.trim().to_ascii_lowercase(), value.trim());
        match (section, key.as_str()) {
            ("interface", "privatekey") => private_key = Some(value.to_string()),
            ("interface", "address") => addresses = list(value),
            ("interface", "dns") => dns = list(value),
            ("peer", "publickey") => peer = Some(value.to_string()),
            ("peer", "presharedkey") => psk = Some(value.to_string()),
            ("peer", "endpoint") => endpoint = Some(value.to_string()),
            ("peer", "allowedips") => allowed = list(value),
            ("peer", "persistentkeepalive") => keepalive = value.parse().ok(),
            _ => {}
        }
    }
    let need = |v: Option<String>, field: &str| {
        v.filter(|s| !s.is_empty())
            .ok_or_else(|| format!("missing {field}"))
    };
    if addresses.is_empty() {
        return Err("missing Address".to_string());
    }
    let conf = WgConf {
        private_key: need(private_key, "PrivateKey")?,
        addresses,
        dns,
        peer_public_key: need(peer, "PublicKey")?,
        preshared_key: psk.filter(|s| !s.is_empty()),
        endpoint: need(endpoint, "Endpoint")?,
        allowed_ips: if allowed.is_empty() {
            vec!["0.0.0.0/0".to_string(), "::/0".to_string()]
        } else {
            allowed
        },
        keepalive_seconds: keepalive,
    };
    validate(&conf)?;
    Ok(conf)
}

/// A WireGuard key is 32 bytes, base64 with one padding character
/// (44 characters). Charset and shape only; the value is never
/// echoed in an error.
fn valid_key(value: &str) -> bool {
    let bytes = value.trim().as_bytes();
    bytes.len() == 44
        && bytes[43] == b'='
        && bytes[..43]
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || *b == b'+' || *b == b'/')
}

fn valid_addr_or_prefix(value: &str) -> bool {
    match value.split_once('/') {
        None => value.parse::<std::net::IpAddr>().is_ok(),
        Some((addr, prefix)) => match addr.parse::<std::net::IpAddr>() {
            Ok(std::net::IpAddr::V4(_)) => prefix.parse::<u8>().is_ok_and(|n| n <= 32),
            Ok(std::net::IpAddr::V6(_)) => prefix.parse::<u8>().is_ok_and(|n| n <= 128),
            Err(_) => false,
        },
    }
}

/// Mirror of netd wgConfig.validate: same fields, same rules, so
/// import and assign can never disagree about a config.
fn validate(conf: &WgConf) -> Result<(), String> {
    if !valid_key(&conf.private_key) {
        return Err("PrivateKey is not a WireGuard key".to_string());
    }
    if !valid_key(&conf.peer_public_key) {
        return Err("PublicKey is not a WireGuard key".to_string());
    }
    if let Some(psk) = &conf.preshared_key {
        if !valid_key(psk) {
            return Err("PresharedKey is not a WireGuard key".to_string());
        }
    }
    let Some((host, port)) = conf.endpoint.rsplit_once(':') else {
        return Err("Endpoint must be an IP address and port".to_string());
    };
    let host = host
        .strip_prefix('[')
        .and_then(|h| h.strip_suffix(']'))
        .unwrap_or(host);
    if host.parse::<std::net::IpAddr>().is_err() {
        return Err("Endpoint host must be an IP address (a hostname would leak DNS)".to_string());
    }
    if !port.parse::<u16>().is_ok_and(|n| n >= 1) {
        return Err("Endpoint port is not valid".to_string());
    }
    if conf.addresses.iter().any(|a| !valid_addr_or_prefix(a)) {
        return Err("Address is not a valid IP address or prefix".to_string());
    }
    if conf
        .dns
        .iter()
        .any(|d| d.parse::<std::net::IpAddr>().is_err())
    {
        return Err("DNS must be IP addresses".to_string());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "[Interface]\nPrivateKey = AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=\nAddress = 10.2.0.2/32\nDNS = 10.2.0.1\n\n[Peer]\nPublicKey = AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=\nPresharedKey = AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=\nAllowedIPs = 0.0.0.0/0, ::/0\nEndpoint = 203.0.113.7:51820\nPersistentKeepalive = 25\n";

    #[test]
    fn parses_full_conf() {
        let c = parse_wireguard_conf(SAMPLE).unwrap();
        assert_eq!(c.addresses, ["10.2.0.2/32"]);
        assert_eq!(c.dns, ["10.2.0.1"]);
        assert_eq!(c.endpoint, "203.0.113.7:51820");
        assert_eq!(c.allowed_ips.len(), 2);
        assert_eq!(c.keepalive_seconds, Some(25));
        assert_eq!(
            c.preshared_key.as_deref(),
            Some("AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=")
        );
    }

    #[test]
    fn rejects_missing_sections_atomically() {
        assert!(parse_wireguard_conf("[Interface]\nPrivateKey = x\n").is_err());
        assert!(parse_wireguard_conf("not a conf").is_err());
        assert!(parse_wireguard_conf("").is_err());
    }

    #[test]
    fn rejects_semantically_invalid_conf() {
        // Bad key shape, hostname endpoint (DNS leak), bad port,
        // bad address, bad DNS: each rejected at import, the same
        // configs netd would reject at assign time.
        for bad in [
            SAMPLE.replace(&"A".repeat(43), "short"),
            SAMPLE.replace("203.0.113.7:51820", "vpn.example.com:51820"),
            SAMPLE.replace("203.0.113.7:51820", "203.0.113.7:99999"),
            SAMPLE.replace("203.0.113.7:51820", "203.0.113.7"),
            SAMPLE.replace("10.2.0.2/32", "not-an-address"),
            SAMPLE.replace("10.2.0.1", "dns.example.com"),
        ] {
            assert!(parse_wireguard_conf(&bad).is_err(), "accepted: {bad}");
        }
    }

    #[test]
    fn error_never_echoes_key_material() {
        let err = parse_wireguard_conf("[Interface]\nPrivateKey = SECRETVALUE\n").unwrap_err();
        assert!(!err.contains("SECRETVALUE"));
    }
}
