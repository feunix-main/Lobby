//! WireGuard .conf parsing (pure, unit-tested). Clean-room: the
//! format is the public wg-quick INI layout; no reference code.
//! Errors name the missing field only, never key material.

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
    Ok(WgConf {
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
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "[Interface]\nPrivateKey = cHJpdmF0ZQ==\nAddress = 10.2.0.2/32\nDNS = 10.2.0.1\n\n[Peer]\nPublicKey = cHVibGlj\nPresharedKey = cHNr\nAllowedIPs = 0.0.0.0/0, ::/0\nEndpoint = 203.0.113.7:51820\nPersistentKeepalive = 25\n";

    #[test]
    fn parses_full_conf() {
        let c = parse_wireguard_conf(SAMPLE).unwrap();
        assert_eq!(c.addresses, ["10.2.0.2/32"]);
        assert_eq!(c.dns, ["10.2.0.1"]);
        assert_eq!(c.endpoint, "203.0.113.7:51820");
        assert_eq!(c.allowed_ips.len(), 2);
        assert_eq!(c.keepalive_seconds, Some(25));
        assert_eq!(c.preshared_key.as_deref(), Some("cHNr"));
    }

    #[test]
    fn rejects_missing_sections_atomically() {
        assert!(parse_wireguard_conf("[Interface]\nPrivateKey = x\n").is_err());
        assert!(parse_wireguard_conf("not a conf").is_err());
        assert!(parse_wireguard_conf("").is_err());
    }

    #[test]
    fn error_never_echoes_key_material() {
        let err = parse_wireguard_conf("[Interface]\nPrivateKey = SECRETVALUE\n").unwrap_err();
        assert!(!err.contains("SECRETVALUE"));
    }
}
