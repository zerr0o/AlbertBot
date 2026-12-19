//! Lecteur natif : pluie dans l’heure (Open-Meteo).
//! Aucun texte de réponse n’est journalisé ; toute anomalie donne None.
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const GEO: &str = "https://geocoding-api.open-meteo.com/v1/search";
const FORECAST: &str = "https://api.open-meteo.com/v1/forecast";
const MAX_BODY: usize = 64 * 1024;
const SLOT: i64 = 15 * 60;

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
}
