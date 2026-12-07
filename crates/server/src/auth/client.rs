//! Contexte de requête : provenance réelle, connexion permise, `next` sûr, même origine.

use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Result, bail};
use axum::http::{HeaderMap, header};

/// Reverse proxy de confiance : une adresse ou une plage CIDR.
#[derive(Debug, Clone, Copy)]
pub struct TrustedProxy {
    net: IpAddr,
    prefix: u8,
}

impl TrustedProxy {
    /// # Errors
    /// Si `raw` n'est ni une IP ni un CIDR valide.
    pub fn parse(raw: &str) -> Result<Self> {
        let raw = raw.trim();
        let (addr, bits) = raw
            .split_once('/')
            .map_or((raw, None), |(a, b)| (a, Some(b)));
        let Ok(net) = addr.parse::<IpAddr>() else {
            bail!(
                "adresse ou plage CIDR invalide : « {raw} » (attendu : 172.18.0.1 ou 172.18.0.0/16)"
            );
        };
        let net = net.to_canonical();
        let max = if net.is_ipv4() { 32 } else { 128 };
        let prefix = match bits {
            None => max,
            Some(b) => match b.parse::<u8>() {
                Ok(0) => bail!(
                    "plage trop large : « {raw} » croirait tous les pairs (préfixe 1 minimum)"
                ),
                Ok(n) if n <= max => n,
                _ => bail!("longueur de préfixe invalide : « {raw} » (0 à {max})"),
            },
        };
        Ok(Self { net, prefix })
    }

    /// La plage dépasse-t-elle un /24 (IPv4) ou un /64 (IPv6) ?
    #[must_use]
    pub fn is_wide(&self) -> bool {
        self.prefix < if self.net.is_ipv4() { 24 } else { 64 }
    }

    /// `ip` est-elle dans la plage ?
    #[must_use]
    pub fn contains(&self, ip: IpAddr) -> bool {
        match (self.net, ip.to_canonical()) {
            (IpAddr::V4(n), IpAddr::V4(i)) => prefix_matches(&n.octets(), &i.octets(), self.prefix),
            (IpAddr::V6(n), IpAddr::V6(i)) => prefix_matches(&n.octets(), &i.octets(), self.prefix),
            _ => false,
        }
    }
}

/// Les `prefix` premiers bits de `a` et `b` sont-ils égaux ?
fn prefix_matches(a: &[u8], b: &[u8], prefix: u8) -> bool {
    let full = usize::from(prefix / 8);
    let rest = prefix % 8;
    if a[..full] != b[..full] {
        return false;
    }
    rest == 0 || (a[full] ^ b[full]) >> (8 - rest) == 0
}

/// Ce que l'on sait du visiteur.
#[derive(Debug, Clone, Copy)]
pub struct ClientInfo {
    /// IP du visiteur.
    pub ip: IpAddr,
    /// Le visiteur est venu en HTTPS (annoncé par le proxy de confiance).
    pub https: bool,
    /// La requête vient du proxy de confiance.
    pub via_proxy: bool,
    /// La requête vient de la boucle locale (sans proxy).
    pub local: bool,
}

/// L'avertissement « sans X-Forwarded-For » n'est journalisé qu'une fois par processus.
static WARNED_NO_FORWARDED_FOR: AtomicBool = AtomicBool::new(false);

/// `true` au premier appel sur `flag`, `false` ensuite.
pub(super) fn first_time(flag: &AtomicBool) -> bool {
    !flag.swap(true, Ordering::Relaxed)
}

/// Déduit le visiteur ; `X-Forwarded-*` n'est cru que du proxy de confiance.
#[must_use]
pub fn client_info(
    peer: SocketAddr,
    headers: &HeaderMap,
    proxy: Option<&TrustedProxy>,
) -> ClientInfo {
    let peer_ip = peer.ip().to_canonical();
    if !proxy.is_some_and(|p| p.contains(peer_ip)) {
        return ClientInfo {
            ip: peer_ip,
            https: false,
            via_proxy: false,
            // Un en-tête de transfert venant de la boucle locale trahit un proxy non déclaré.
            local: peer_ip.is_loopback() && !has_forwarding_headers(headers),
        };
    }
    // Dernière valeur : celle ajoutée par le proxy ; les précédentes viennent du visiteur.
    let ip = last_value(headers, "x-forwarded-for")
        .and_then(|v| v.parse::<IpAddr>().ok())
        .map_or_else(
            || {
                if first_time(&WARNED_NO_FORWARDED_FOR) {
                    tracing::warn!(
                        "proxy de confiance sans X-Forwarded-For lisible : tous les visiteurs partagent la même limite"
                    );
                }
                peer_ip
            },
            |ip| ip.to_canonical(),
        );
    let https =
        last_value(headers, "x-forwarded-proto").is_some_and(|v| v.eq_ignore_ascii_case("https"));
    ClientInfo {
        ip,
        https,
        via_proxy: true,
        local: false,
    }
}

fn has_forwarding_headers(headers: &HeaderMap) -> bool {
    [
        "x-forwarded-for",
        "x-forwarded-proto",
        "x-forwarded-host",
        "x-real-ip",
        "forwarded",
    ]
    .iter()
    .any(|name| headers.contains_key(*name))
}

/// Dernière valeur (séparée par virgule) de la dernière occurrence de l'en-tête.
fn last_value<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    let raw = headers.get_all(name).iter().next_back()?.to_str().ok()?;
    raw.rsplit(',').next().map(str::trim)
}

/// La connexion est-elle permise ?
#[must_use]
pub fn may_log_in(info: &ClientInfo) -> bool {
    (info.via_proxy && info.https) || info.local
}

/// Chemin local sûr pour une redirection, sinon `/`.
#[must_use]
pub fn safe_next(raw: Option<&str>) -> String {
    raw.filter(|r| {
        r.is_ascii()
            && is_local_path(r)
            && percent_decode(r).is_some_and(|d| d.is_ascii() && is_local_path(&d))
    })
    .map_or_else(|| "/".to_owned(), str::to_owned)
}

/// Commence par `/`, pas suivi de `/` ni `\`, sans `\` ni caractère de contrôle.
fn is_local_path(s: &str) -> bool {
    let mut chars = s.chars();
    chars.next() == Some('/')
        && !matches!(chars.next(), Some('/' | '\\'))
        && !s.chars().any(|c| c == '\\' || c.is_control())
}

/// Décodage `%XX` ; `None` si mal formé ou non UTF-8.
fn percent_decode(s: &str) -> Option<String> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = s.get(i + 1..i + 3)?;
            // `from_str_radix` accepterait un « + » : deux chiffres hexadécimaux, pas moins.
            if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                return None;
            }
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// L'`Origin` (ou `Sec-Fetch-Site`) désigne-t-elle ce site ?
#[must_use]
pub fn same_origin(headers: &HeaderMap, info: &ClientInfo) -> bool {
    let Some(host) = headers.get(header::HOST).and_then(|v| v.to_str().ok()) else {
        return false;
    };
    if let Some(origin) = headers.get(header::ORIGIN) {
        let Ok(origin) = origin.to_str() else {
            return false;
        };
        return origin == format!("https://{host}")
            || (info.local && origin == format!("http://{host}"));
    }
    headers
        .get("sec-fetch-site")
        .is_some_and(|v| v.as_bytes() == b"same-origin")
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    fn proxy() -> TrustedProxy {
        TrustedProxy::parse("10.0.0.0/24").expect("cidr")
    }

    fn peer(ip: &str) -> SocketAddr {
        SocketAddr::new(ip.parse().expect("ip"), 5000)
    }

    fn headers(pairs: &[(&'static str, &'static str)]) -> HeaderMap {
        let mut h = HeaderMap::new();
        for (k, v) in pairs {
            h.append(*k, HeaderValue::from_static(v));
        }
        h
    }

    #[test]
    fn rightmost_forwarded_for_wins() {
        let h = headers(&[
            ("x-forwarded-for", "6.6.6.6, 203.0.113.7"),
            ("x-forwarded-proto", "https"),
        ]);
        let info = client_info(peer("10.0.0.5"), &h, Some(&proxy()));
        assert_eq!(info.ip, "203.0.113.7".parse::<IpAddr>().expect("ip"));
        assert!(info.via_proxy && info.https && may_log_in(&info));
    }

    #[test]
    fn untrusted_peer_headers_ignored() {
        let h = headers(&[
            ("x-forwarded-for", "203.0.113.7"),
            ("x-forwarded-proto", "https"),
        ]);
        let info = client_info(peer("192.168.1.5"), &h, Some(&proxy()));
        assert_eq!(info.ip, "192.168.1.5".parse::<IpAddr>().expect("ip"));
        assert!(!info.https && !info.via_proxy);
        assert!(!may_log_in(&info));
    }

    #[test]
    fn no_proxy_configured_only_loopback_logs_in() {
        let h = HeaderMap::new();
        assert!(may_log_in(&client_info(peer("127.0.0.1"), &h, None)));
        assert!(may_log_in(&client_info(peer("::1"), &h, None)));
        assert!(!may_log_in(&client_info(peer("192.168.1.5"), &h, None)));
        // Un en-tête de transfert trahit un proxy non déclaré, même en boucle locale.
        let proxied = headers(&[("x-forwarded-proto", "https")]);
        assert!(!may_log_in(&client_info(peer("127.0.0.1"), &proxied, None)));
    }

    #[test]
    fn proxy_over_http_cannot_log_in() {
        let h = headers(&[
            ("x-forwarded-for", "203.0.113.7"),
            ("x-forwarded-proto", "http"),
        ]);
        assert!(!may_log_in(&client_info(
            peer("10.0.0.5"),
            &h,
            Some(&proxy())
        )));
        let none = HeaderMap::new();
        assert!(!may_log_in(&client_info(
            peer("10.0.0.5"),
            &none,
            Some(&proxy())
        )));
    }

    #[test]
    fn loopback_proxy_over_http_cannot_log_in() {
        let lo = TrustedProxy::parse("127.0.0.1").expect("ip");
        let h = headers(&[("x-forwarded-proto", "http")]);
        assert!(!may_log_in(&client_info(peer("127.0.0.1"), &h, Some(&lo))));
    }

    #[test]
    fn loopback_with_forwarding_headers_is_not_local() {
        for (k, v) in [
            ("x-forwarded-for", "203.0.113.7"),
            ("forwarded", "for=203.0.113.7"),
            ("x-forwarded-proto", "https"),
            ("x-forwarded-host", "hub.example"),
            ("x-real-ip", "203.0.113.7"),
        ] {
            let info = client_info(peer("127.0.0.1"), &headers(&[(k, v)]), None);
            assert!(!info.local && !may_log_in(&info), "{k}");
        }
        let mapped = client_info(peer("::ffff:127.0.0.1"), &HeaderMap::new(), None);
        assert!(mapped.local && may_log_in(&mapped));
    }

    #[test]
    fn trusted_proxy_without_readable_forwarded_for_falls_back_to_proxy_ip() {
        for h in [
            headers(&[("x-forwarded-proto", "https")]),
            headers(&[
                ("x-forwarded-for", "pas-une-ip"),
                ("x-forwarded-proto", "https"),
            ]),
        ] {
            let info = client_info(peer("10.0.0.5"), &h, Some(&proxy()));
            assert_eq!(info.ip, "10.0.0.5".parse::<IpAddr>().expect("ip"));
            assert!(info.via_proxy);
        }
    }

    #[test]
    fn loopback_proxy_with_forwarded_headers_is_treated_as_proxy() {
        // NPM en `network_mode: host`, CuisineHub sur 127.0.0.1 : CUISINEHUB_TRUSTED_PROXY=127.0.0.1.
        let loopback = TrustedProxy::parse("127.0.0.1").expect("proxy");
        let h = headers(&[
            ("x-forwarded-for", "203.0.113.9"),
            ("x-forwarded-proto", "https"),
        ]);
        let info = client_info(peer("127.0.0.1"), &h, Some(&loopback));
        assert!(info.via_proxy && info.https && !info.local);
        assert_eq!(info.ip, "203.0.113.9".parse::<IpAddr>().expect("ip"));
        assert!(may_log_in(&info));
    }

    #[test]
    fn a_warning_flag_fires_once() {
        let flag = AtomicBool::new(false);
        assert!(first_time(&flag));
        assert!(!first_time(&flag));
        assert!(!first_time(&flag));
    }

    #[test]
    fn percent_decoding_accepts_only_two_hex_digits() {
        assert_eq!(percent_decode("%2f%41").as_deref(), Some("/A"));
        for bad in ["%+f", "%-1", "% 1", "%f", "%", "%zz", "%+%+"] {
            assert_eq!(percent_decode(bad), None, "{bad}");
        }
    }

    #[test]
    fn cidr_parsing() {
        let p = proxy();
        assert!(p.contains("10.0.0.9".parse().expect("ip")));
        assert!(!p.contains("10.0.1.1".parse().expect("ip")));
        assert!(!p.contains("fd00::1".parse().expect("ip")));
        let v6 = TrustedProxy::parse("fd00::/8").expect("v6");
        assert!(v6.contains("fd12::1".parse().expect("ip")));
        assert!(!v6.contains("fe80::1".parse().expect("ip")));
        assert!(p.contains("::ffff:10.0.0.9".parse().expect("ip")));
        let one = TrustedProxy::parse("172.18.0.1").expect("ip seule");
        assert!(one.contains("172.18.0.1".parse().expect("ip")));
        assert!(!one.contains("172.18.0.2".parse().expect("ip")));
        for bad in [
            "0.0.0.0/0",
            "::/0",
            "10.0.0.0/33",
            "abc",
            "",
            "::/129",
            "10.0.0.0/x",
            "10.0.0.0/",
        ] {
            assert!(TrustedProxy::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn safe_next_rejects_tricks() {
        assert_eq!(safe_next(Some("/stock")), "/stock");
        assert_eq!(safe_next(Some("/stock?a=1")), "/stock?a=1");
        let bad = [
            None,
            Some(""),
            Some("//x.com"),
            Some("/\\x.com"),
            Some("/%5Cx.com"),
            Some("/%5cx.com"),
            Some("/%2Fx.com"),
            Some("%2F%2Fx.com"),
            Some("https://x.com"),
            Some("/a%0d%0aSet-Cookie:x"),
            Some("/a\u{7}"),
            Some("/a%ffb"),
            Some("/a%+f"),
            Some("/é"),
            Some("%2F%C3%A9"),
            Some("/%C3%A9"),
        ];
        for raw in bad {
            assert_eq!(safe_next(raw), "/", "{raw:?}");
        }
    }

    #[test]
    fn origin_checks() {
        let https = client_info(
            peer("10.0.0.5"),
            &headers(&[("x-forwarded-proto", "https")]),
            Some(&proxy()),
        );
        let ok = headers(&[
            ("host", "hub.example.org"),
            ("origin", "https://hub.example.org"),
        ]);
        assert!(same_origin(&ok, &https));
        for origin in ["https://evil.org", "null", "http://hub.example.org"] {
            let h = headers(&[("host", "hub.example.org"), ("origin", origin)]);
            assert!(!same_origin(&h, &https), "{origin}");
        }
        let none = headers(&[("host", "hub.example.org")]);
        assert!(!same_origin(&none, &https));
        let cross = headers(&[
            ("host", "hub.example.org"),
            ("sec-fetch-site", "cross-site"),
        ]);
        assert!(!same_origin(&cross, &https));
        let same = headers(&[
            ("host", "hub.example.org"),
            ("sec-fetch-site", "same-origin"),
        ]);
        assert!(same_origin(&same, &https));
        // Origin présente et mauvaise : Sec-Fetch-Site ne la rattrape pas.
        let both = headers(&[
            ("host", "h.org"),
            ("origin", "https://evil.org"),
            ("sec-fetch-site", "same-origin"),
        ]);
        assert!(!same_origin(&both, &https));
        // En local, http:// est accepté.
        let local = client_info(peer("127.0.0.1"), &HeaderMap::new(), None);
        let h = headers(&[
            ("host", "localhost:8080"),
            ("origin", "http://localhost:8080"),
        ]);
        assert!(same_origin(&h, &local));
        assert!(!same_origin(&h, &https));
        // Pas de Host : refus.
        assert!(!same_origin(
            &headers(&[("origin", "https://x.org")]),
            &https
        ));
    }
}
