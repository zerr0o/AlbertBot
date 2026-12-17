//! Archive Windows officielle d'une version GitHub : choix strict de l'entrée,
//! téléchargement HTTPS borné et vérification SHA-256 avant tout usage.
//! L'URL est reconstruite ici : celle fournie par l'API n'est jamais suivie.
use super::{Failure, INVALID, NETWORK, REFUSED};
use sha2::{Digest, Sha256};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

const REPO: &str = "zerr0o/AlbertBot";
/// Taille maximale acceptée pour l'archive, gardée en mémoire.
const MAX_SIZE: u64 = 1 << 30;
const MAX_REDIRECTS: usize = 5;
/// Hôtes officiels de GitHub qui servent les fichiers des versions.
const HOSTS: [&str; 4] = [
    "github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
    "github-releases.githubusercontent.com",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Asset {
    tag: String,
    name: String,
    size: u64,
    sha256: [u8; 32],
}

/// `v` suivi d'une version SemVer valide (lettres, chiffres, points, tirets).
fn valid_tag(tag: &str) -> bool {
    tag.len() <= 64 && tag.starts_with('v') && super::parse(tag).is_some()
}

/// `sha256:` suivi de 64 chiffres hexadécimaux (casse indifférente).
fn sha256(digest: &str) -> Option<[u8; 32]> {
    let hex = digest.strip_prefix("sha256:")?.as_bytes();
    if hex.len() != 64 { return None; }
    let nibble = |b: u8| (b as char).to_digit(16).map(|d| d as u8);
    let mut out = [0u8; 32];
    for (i, pair) in hex.chunks(2).enumerate() {
        out[i] = nibble(pair[0])? << 4 | nibble(pair[1])?;
    }
    Some(out)
}

fn allowed(url: &reqwest::Url) -> bool {
    url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.port().is_none()
        && url.host_str().is_some_and(|h| HOSTS.contains(&h))
}

/// Entrée `AlbertBot-<tag>-Windows-x64.zip` de la version `tag`, unique,
/// envoyée, avec une taille et une empreinte SHA-256 publiées par GitHub.
pub(super) fn asset(release: &serde_json::Value, tag: &str) -> Option<Asset> {
    if !valid_tag(tag) || release.get("tag_name")?.as_str()? != tag {
        return None;
    }
    let name = format!("AlbertBot-{tag}-Windows-x64.zip");
    let mut found = release.get("assets")?.as_array()?.iter()
        .filter(|a| a.get("name").and_then(|n| n.as_str()) == Some(name.as_str()));
    let entry = found.next()?;
    if found.next().is_some() { return None; }
    if entry.get("state").is_some_and(|s| s.as_str() != Some("uploaded")) {
        return None;
    }
    let size = entry.get("size")?.as_u64().filter(|&n| n > 0 && n <= MAX_SIZE)?;
    let sha256 = sha256(entry.get("digest")?.as_str()?)?;
    let asset = Asset { tag: tag.to_string(), name, size, sha256 };
    // L'URL publiée, si présente, doit être exactement celle reconstruite.
    if let Some(url) = entry.get("browser_download_url") {
        if url.as_str()? != asset.url() { return None; }
    }
    Some(asset)
}

impl Asset {
    fn url(&self) -> String {
        format!("https://github.com/{REPO}/releases/download/{}/{}", self.tag, self.name)
    }

    /// Taille exacte publiée, en octets.
    pub(super) fn size(&self) -> u64 {
        self.size
    }

    /// Empreinte SHA-256 attendue, en hexadécimal minuscule.
    pub(super) fn digest(&self) -> String {
        self.sha256.iter().map(|b| format!("{b:02x}")).collect()
    }

    /// Taille exacte et empreinte SHA-256 identiques à celles publiées.
    fn verify(&self, body: &[u8]) -> Result<(), Failure> {
        let ok = body.len() as u64 == self.size && Sha256::digest(body)[..] == self.sha256[..];
        if ok { Ok(()) } else { Err(INVALID) }
    }

    /// Requête anonyme sans cookie. Redirections limitées aux hôtes officiels
    /// en HTTPS, corps borné à la taille annoncée puis vérifié. `received`
    /// suit les octets reçus, pour la barre de progression.
    pub(super) async fn download(&self, received: &AtomicU64) -> Result<Vec<u8>, Failure> {
        received.store(0, Ordering::Relaxed);
        let policy = reqwest::redirect::Policy::custom(|attempt| {
            if attempt.previous().len() >= MAX_REDIRECTS {
                attempt.error("too many redirects")
            } else if allowed(attempt.url()) {
                attempt.follow()
            } else {
                attempt.stop()
            }
        });
        let http = reqwest::Client::builder()
            .https_only(true)
            .redirect(policy)
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(30 * 60))
            .user_agent(concat!("AlbertBot/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|_| NETWORK)?;
        let mut resp = http.get(self.url())
            .header("Accept", "application/octet-stream")
            .send().await.map_err(|_| NETWORK)?;
        if !allowed(resp.url()) { return Err(INVALID); }
        match resp.status().as_u16() {
            200 => {}
            403 | 429 => return Err(REFUSED),
            _ => return Err(INVALID),
        }
        if resp.content_length().is_some_and(|n| n != self.size) {
            return Err(INVALID);
        }
        let mut body = Vec::with_capacity(self.size.min(64 << 20) as usize);
        loop {
            let chunk = tokio::time::timeout(Duration::from_secs(60), resp.chunk()).await
                .map_err(|_| NETWORK)?
                .map_err(|_| NETWORK)?;
            let Some(chunk) = chunk else { break };
            if (body.len() + chunk.len()) as u64 > self.size { return Err(INVALID); }
            body.extend_from_slice(&chunk);
            received.store(body.len() as u64, Ordering::Relaxed);
        }
        self.verify(&body)?;
        Ok(body)
    }
}

#[cfg(test)]
mod tests {
    use super::{allowed, asset, Asset, Digest, Sha256, INVALID, MAX_SIZE};
    use serde_json::{json, Value};

    const TAG: &str = "v1.0.0-beta.4";
    const NAME: &str = "AlbertBot-v1.0.0-beta.4-Windows-x64.zip";
    const URL: &str = "https://github.com/zerr0o/AlbertBot/releases/download/v1.0.0-beta.4/AlbertBot-v1.0.0-beta.4-Windows-x64.zip";

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }

    fn release(entry: Value) -> Value {
        json!({ "tag_name": TAG, "assets": [
            { "name": "AlbertBot-v1.0.0-beta.4-Linux.zip", "size": 1, "digest": format!("sha256:{}", "0".repeat(64)) },
            entry,
        ]})
    }

    fn entry(body: &[u8]) -> Value {
        json!({ "name": NAME, "size": body.len(), "state": "uploaded",
                "digest": format!("sha256:{}", hex(&Sha256::digest(body))),
                "browser_download_url": URL })
    }

    fn with(body: &[u8], key: &str, value: Value) -> Value {
        let mut e = entry(body);
        if value.is_null() { e.as_object_mut().unwrap().remove(key); } else { e[key] = value; }
        release(e)
    }

    #[test]
    fn official_windows_asset_is_selected_and_verified() {
        let body = b"fake zip";
        let a = asset(&release(entry(body)), TAG).unwrap();
        assert_eq!(a.url(), URL);
        assert_eq!(a.digest(), hex(&Sha256::digest(body)));
        assert_eq!(a.verify(body), Ok(()));
        assert_eq!(a.verify(b"fake zap"), Err(INVALID));
        assert_eq!(a.verify(b"fake zip!"), Err(INVALID));
        assert_eq!(a.verify(b""), Err(INVALID));
    }

    #[test]
    fn uppercase_digest_is_normalized_and_optional_fields_may_be_absent() {
        let body = b"abc";
        let upper = format!("sha256:{}", hex(&Sha256::digest(body)).to_uppercase());
        let a = asset(&with(body, "digest", json!(upper)), TAG).unwrap();
        assert_eq!(a.digest(), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        let mut e = entry(body);
        e.as_object_mut().unwrap().remove("browser_download_url");
        e.as_object_mut().unwrap().remove("state");
        assert!(asset(&release(e), TAG).is_some());
    }

    #[test]
    fn size_and_digest_are_mandatory_and_strict() {
        let b = b"x";
        let bad = [
            ("size", Value::Null), ("size", json!(0)), ("size", json!(MAX_SIZE + 1)), ("size", json!(-1)), ("size", json!("1")),
            ("digest", Value::Null), ("digest", json!("")), ("digest", json!(format!("sha1:{}", "a".repeat(40)))),
            ("digest", json!(format!("sha256:{}", "a".repeat(63)))), ("digest", json!(format!("sha256:{}", "g".repeat(64)))),
            ("digest", json!(format!("sha256:{}", "é".repeat(32)))), ("digest", json!(hex(&Sha256::digest(b)))),
            ("state", json!("starter")), ("browser_download_url", json!("https://evil.example/x.zip")),
            ("browser_download_url", json!(URL.replace("https:", "http:"))), ("name", json!("AlbertBot-v1.0.0-beta.4-Windows-x64.zip.exe")),
        ];
        for (key, value) in bad {
            assert_eq!(asset(&with(b, key, value.clone()), TAG), None, "{key} = {value}");
        }
    }

    #[test]
    fn tag_must_match_and_be_a_safe_version() {
        let body = b"x";
        assert_eq!(asset(&release(entry(body)), "v1.0.0-beta.3"), None);
        for tag in ["1.0.0-beta.4", "v1.0.0-beta.4/../x", "v1.0.0-b?x", "", "v"] {
            let mut r = release(entry(body));
            r["tag_name"] = json!(tag);
            assert_eq!(asset(&r, tag), None, "{tag:?}");
        }
        let mut r = release(entry(body));
        r.as_object_mut().unwrap().remove("tag_name");
        assert_eq!(asset(&r, TAG), None);
    }

    #[test]
    fn duplicate_or_missing_assets_are_refused() {
        let body = b"x";
        let r = json!({ "tag_name": TAG, "assets": [entry(body), entry(body)] });
        assert_eq!(asset(&r, TAG), None);
        assert_eq!(asset(&json!({ "tag_name": TAG, "assets": [] }), TAG), None);
        assert_eq!(asset(&json!({ "tag_name": TAG }), TAG), None);
        assert_eq!(asset(&json!([]), TAG), None);
    }

    #[test]
    fn only_official_https_hosts_are_followed() {
        let ok = [URL, "https://objects.githubusercontent.com/a?b=c", "https://release-assets.githubusercontent.com/x"];
        let ko = ["http://github.com/x", "https://github.com:8443/x", "https://user@github.com/x", "https://evil.github.com/x",
                  "https://github.com.evil.example/x", "https://githubusercontent.com/x", "file:///C:/x.zip"];
        for u in ok { assert!(allowed(&u.parse().unwrap()), "{u}"); }
        for u in ko { assert!(!allowed(&u.parse().unwrap()), "{u}"); }
    }

    #[test]
    fn asset_is_cloneable_and_comparable() {
        let a: Asset = asset(&release(entry(b"x")), TAG).unwrap();
        assert_eq!(a.clone(), a);
        assert_eq!(a.size(), 1);
    }
}
