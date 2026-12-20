use regex::Regex;
use std::sync::OnceLock;

fn token_flag_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(--accessToken\s+)(\S+)").unwrap())
}

fn json_token_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"(?i)("(?:access_?token|refresh_?token|sessionId|token)"\s*:\s*")([^"]+)(")"#)
            .unwrap()
    })
}

fn bearer_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)(Bearer\s+)([A-Za-z0-9\-\._~\+/]+=*)").unwrap())
}

fn unix_home_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"/(?:home|Users)/[A-Za-z0-9._\-]+").unwrap())
}

fn win_home_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)[A-Z]:\\Users\\[^\\\s]+").unwrap())
}

fn ipv4_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\b(\d{1,3})\.(\d{1,3})\.(\d{1,3})\.(\d{1,3})\b").unwrap())
}

fn is_private_or_non_ip(a: u8, b: u8, c: u8, _d: u8) -> bool {
    // Loopback, unspecified, RFC1918 private, link-local, multicast, or common Java/MC version tuples
    a == 0
        || a == 10
        || a == 127
        || (a == 172 && (16..=31).contains(&b))
        || (a == 192 && b == 168)
        || (a == 169 && b == 254)
        || (224..=255).contains(&a)
        || (a == 1 && b <= 25 && c <= 20) // e.g. 1.8.0.391 / 1.20.4.1 version-like
}

/// Redact sensitive tokens, OS user home paths, and public IPv4 addresses before uploading logs.
pub fn sanitize_log(input: &str) -> String {
    let s = token_flag_re().replace_all(input, "${1}[REDACTED_TOKEN]");
    let s = json_token_re().replace_all(&s, "${1}[REDACTED_TOKEN]${3}");
    let s = bearer_re().replace_all(&s, "${1}[REDACTED_TOKEN]");
    let s = unix_home_re().replace_all(&s, "~");
    let s = win_home_re().replace_all(&s, "~");
    let s = ipv4_re().replace_all(&s, |caps: &regex::Captures| {
        let octets: Option<(u8, u8, u8, u8)> = (|| {
            Some((
                caps.get(1)?.as_str().parse::<u8>().ok()?,
                caps.get(2)?.as_str().parse::<u8>().ok()?,
                caps.get(3)?.as_str().parse::<u8>().ok()?,
                caps.get(4)?.as_str().parse::<u8>().ok()?,
            ))
        })();
        match octets {
            Some((a, b, c, d)) if !is_private_or_non_ip(a, b, c, d) => "[REDACTED_IP]".to_string(),
            _ => caps.get(0).map(|m| m.as_str()).unwrap_or("").to_string(),
        }
    });
    s.into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_tokens_paths_and_public_ips_while_keeping_local_and_versions() {
        let raw = concat!(
            "Launch args: --username Steve --accessToken eyJhbGciOiJIUzI1NiJ9.secret\n",
            "Auth header: Bearer abcdef123456\n",
            "Config: {\"access_token\": \"tok_999\", \"name\": \"test\"}\n",
            "Path unix: /home/alex/.local/share/axylauncher/instances/pack\n",
            "Path win: C:\\Users\\Alex\\AppData\\Roaming\\AxyLauncher\n",
            "Connected to 203.0.113.42:25565 from 127.0.0.1 and 192.168.1.10\n",
            "Java version 1.8.0.255 Minecraft 1.21.4\n"
        );
        let clean = sanitize_log(raw);

        assert!(!clean.contains("eyJhbGciOiJIUzI1NiJ9.secret"));
        assert!(!clean.contains("abcdef123456"));
        assert!(!clean.contains("tok_999"));
        assert!(!clean.contains("/home/alex"));
        assert!(!clean.contains("C:\\Users\\Alex"));
        assert!(!clean.contains("203.0.113.42"));

        assert!(clean.contains("--accessToken [REDACTED_TOKEN]"));
        assert!(clean.contains("Bearer [REDACTED_TOKEN]"));
        assert!(clean.contains("\"access_token\": \"[REDACTED_TOKEN]\""));
        assert!(clean.contains("~/.local/share/axylauncher"));
        assert!(clean.contains("~\\AppData\\Roaming\\AxyLauncher"));
        assert!(clean.contains("[REDACTED_IP]:25565"));
        assert!(clean.contains("127.0.0.1"));
        assert!(clean.contains("192.168.1.10"));
        assert!(clean.contains("1.8.0.255"));
        assert!(clean.contains("1.21.4"));
    }
}
