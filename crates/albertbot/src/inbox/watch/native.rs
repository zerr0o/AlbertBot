//! Lecteurs natifs : pluie dans l’heure (Open-Meteo) et fin de build Unreal (journal UBT local).
//! Aucun texte de réponse ni chemin n’est journalisé ; toute anomalie donne None.
use crate::storage;
use sha2::{Digest, Sha256};
use std::{fs, io::{Read, Seek, SeekFrom}, os::windows::fs::{MetadataExt, OpenOptionsExt}, path::{Component, Path, Prefix}, time::{Duration, SystemTime, UNIX_EPOCH}};

const GEO: &str = "https://geocoding-api.open-meteo.com/v1/search";
const FORECAST: &str = "https://api.open-meteo.com/v1/forecast";
const MAX_BODY: usize = 64 * 1024;
const SLOT: i64 = 15 * 60;
const TAIL: u64 = 64 * 1024;

pub(super) fn valid_city(city: &str) -> bool {
    let n = city.chars().count();
    (1..=60).contains(&n) && city.starts_with(char::is_alphabetic) && city == city.trim()
        && city.chars().all(|c| c.is_alphabetic() || matches!(c, ' ' | '-' | '\'' | '.'))
}

fn valid_coords([lat, lon]: [i32; 2]) -> bool {
    lat.unsigned_abs() <= 90_000_000 && lon.unsigned_abs() <= 180_000_000
}

fn micro(v: &serde_json::Value) -> Option<i32> {
    let v = v.as_f64()? * 1e6;
    (v.is_finite() && v.abs() <= 180e6).then(|| v.round() as i32)
}

/// Première ville dont le nom correspond exactement (sans casse).
fn pick(body: &[u8], city: &str) -> Option<[i32; 2]> {
    let json: serde_json::Value = serde_json::from_slice(body).ok()?;
    let city = city.to_lowercase();
    let hit = json["results"].as_array()?.iter()
        .find(|r| r["name"].as_str().is_some_and(|n| n.to_lowercase() == city))?;
    Some([micro(&hit["latitude"])?, micro(&hit["longitude"])?]).filter(|c| valid_coords(*c))
}

/// Les cumuls Open-Meteo portent sur le quart d’heure précédant la date donnée.
/// Les quatre prochains créneaux doivent être là ; ne pas alerter pour la pluie passée.
fn wet(body: &[u8], now: i64) -> Option<bool> {
    let json: serde_json::Value = serde_json::from_slice(body).ok()?;
    let m = &json["minutely_15"];
    let (time, rain, showers) = (m["time"].as_array()?, m["rain"].as_array()?, m["showers"].as_array()?);
    if time.len() != rain.len() || time.len() != showers.len() { return None; }
    let mut next = now.checked_sub(now.rem_euclid(SLOT))?.checked_add(SLOT)?;
    let mut wet = false;
    let mut count = 0;
    for ((t, r), s) in time.iter().zip(rain).zip(showers) {
        let t = t.as_i64()?;
        if t <= now { continue; }
        if t != next { return None; }
        let (rain, showers) = (r.as_f64()?, s.as_f64()?);
        if rain < 0.0 || showers < 0.0 { return None; }
        wet |= rain > 0.0 || showers > 0.0;
        count += 1;
        if count == 4 { return Some(wet); }
        next = next.checked_add(SLOT)?;
    }
    None
}

async fn get(http: &reqwest::Client, url: &str, query: &[(&str, &str)]) -> Option<Vec<u8>> {
    let mut resp = http.get(url).query(query).send().await.ok()?;
    if !resp.status().is_success() || resp.content_length().is_some_and(|n| n > MAX_BODY as u64) { return None; }
    let mut body = Vec::new();
    while let Some(chunk) = resp.chunk().await.ok()? {
        if body.len() + chunk.len() > MAX_BODY { return None; }
        body.extend_from_slice(&chunk);
    }
    Some(body)
}

pub(super) async fn rain(city: &str, coords: Option<[i32; 2]>, active: impl Fn() -> bool) -> Option<([i32; 2], bool)> {
    let http = reqwest::Client::builder().https_only(true).redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(5)).timeout(Duration::from_secs(10)).build().ok()?;
    let coords = match coords {
        Some(c) => Some(c).filter(|c| valid_coords(*c))?,
        None if valid_city(city) => pick(&get(&http, GEO, &[("name", city), ("count", "10"), ("format", "json")]).await?, city)?,
        None => return None,
    };
    if !active() { return None; }
    let deg = |v: i32| format!("{:.6}", v as f64 / 1e6);
    let (lat, lon) = (deg(coords[0]), deg(coords[1]));
    let body = get(&http, FORECAST, &[("latitude", lat.as_str()), ("longitude", lon.as_str()), ("minutely_15", "rain,showers"),
        ("timeformat", "unixtime"), ("timezone", "GMT"), ("past_minutely_15", "1"), ("forecast_minutely_15", "6")]).await?;
    let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs() as i64;
    Some((coords, wet(&body, now)?))
}

pub(super) fn unreal() -> Option<Option<([u8; 32], bool)>> {
    let base = std::path::PathBuf::from(std::env::var_os("LOCALAPPDATA")?);
    read_log(&base.join("UnrealBuildTool").join("Log.txt"))
}

fn read_log(path: &Path) -> Option<Option<([u8; 32], bool)>> {
    // Disque local uniquement : ni UNC ni \\?\UNC, ni lien ou jonction sur le chemin.
    if !path.is_absolute() || !matches!(path.components().next(),
        Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))) { return None; }
    storage::check_erase_path(path).ok()?;
    const OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    let mut file = match fs::OpenOptions::new().read(true).custom_flags(OPEN_REPARSE_POINT).open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Some(None),
        Err(_) => return None,
    };
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.file_attributes() & 0x400 != 0 { return None; }
    file.seek(SeekFrom::Start(meta.len().saturating_sub(TAIL))).ok()?;
    let mut tail = Vec::new();
    file.take(TAIL).read_to_end(&mut tail).ok()?;
    Some(terminal(&tail))
}

/// Marqueur UBT : « Result: … » suivi en dernière ligne de « Total execution time: ».
fn terminal(tail: &[u8]) -> Option<([u8; 32], bool)> {
    let text = String::from_utf8_lossy(tail);
    let mut lines = text.lines().map(str::trim).filter(|l| !l.is_empty()).rev();
    if !lines.next()?.contains("Total execution time:") { return None; }
    let result = lines.take(20).find_map(|l| l.split_once("Result: ").map(|(_, r)| r))?;
    let ok = if result.starts_with("Succeeded") { true }
        else if result.starts_with("Failed") || result.starts_with("Cancelled") { false }
        else { return None };
    Some((Sha256::digest(tail).into(), ok))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn city_and_coords_are_bounded() {
        assert!(valid_city("Saint-Étienne") && valid_city("L'Haÿ-les-Roses"));
        for bad in ["", " Paris", "Paris?x=1", "a/b", "1Paris", &"x".repeat(61)] { assert!(!valid_city(bad)); }
        assert!(valid_coords([48_856_600, 2_352_200]) && !valid_coords([90_000_001, 0]) && !valid_coords([0, -180_000_001]));
    }

    #[test]
    fn picks_first_matching_city() {
        let body = br#"{"results":[{"name":"Parisot","latitude":44.2,"longitude":1.8},
            {"name":"Paris","latitude":48.85341,"longitude":2.3488},{"name":"Paris","latitude":33.66,"longitude":-95.55}]}"#;
        assert_eq!(pick(body, "paris"), Some([48_853_410, 2_348_800]));
        assert_eq!(pick(body, "Lyon"), None);
        assert_eq!(pick(br#"{"generationtime_ms":0.1}"#, "Paris"), None);
        assert_eq!(pick(br#"{"results":[{"name":"Paris","latitude":"x","longitude":2}]}"#, "Paris"), None);
    }

    #[test]
    fn rain_needs_four_future_slots() {
        let now = 100;
        let body = |rain: &str| format!(r#"{{"minutely_15":{{"time":[0,900,1800,2700,3600,4500],
            "rain":[5.0,{rain},0.0,0.0,0.0,9.0],"showers":[0,0,0,0,0,0]}}}}"#).into_bytes();
        assert_eq!(wet(&body("0.0"), now), Some(false));
        assert_eq!(wet(&body("0.2"), now), Some(true));
        assert_eq!(wet(&body("null"), now), None);
        assert_eq!(wet(&body("0.0"), now + 4 * 3600), None);
        let showers = br#"{"minutely_15":{"time":[900,1800,2700,3600],"rain":[0,0,0,0],"showers":[0,0,0,0.1]}}"#;
        assert_eq!(wet(showers, now), Some(true));
        assert_eq!(wet(br#"{"minutely_15":{"time":[900],"rain":[],"showers":[0]}}"#, now), None);
    }

    fn temp(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("albertbot-native-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn unreal_log_markers() {
        let dir = temp("ubt");
        let log = dir.join("Log.txt");
        assert_eq!(read_log(&log), Some(None));
        fs::write(&log, "Building Game...\r\n[1/3] Compile A.cpp\r\n").unwrap();
        assert_eq!(read_log(&log), Some(None));
        fs::write(&log, "Building Game...\nResult: Succeeded\nTotal execution time: 3.41 seconds\n\n").unwrap();
        let ok = read_log(&log).unwrap().unwrap();
        assert!(ok.1 && read_log(&log) == Some(Some(ok)));
        fs::write(&log, "error C2065\nResult: Failed (OtherCompilationError)\nTotal execution time: 9.02 seconds\n").unwrap();
        let ko = read_log(&log).unwrap().unwrap();
        assert!(!ko.1 && ko.0 != ok.0);
        fs::write(&log, "Result: Mystery\nTotal execution time: 1 seconds\n").unwrap();
        assert_eq!(read_log(&log), Some(None));
        let big = format!("{}Result: Succeeded\nTotal execution time: 1.00 seconds\n", "x\n".repeat(100_000));
        fs::write(&log, big).unwrap();
        assert!(read_log(&log).unwrap().unwrap().1);
        assert_eq!(read_log(&dir), None);
        assert_eq!(read_log(Path::new(r"\\server\share\Log.txt")), None);
        assert_eq!(read_log(Path::new("Log.txt")), None);
        fs::remove_dir_all(dir).unwrap();
    }
}
