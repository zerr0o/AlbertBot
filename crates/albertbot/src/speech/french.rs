//! Lecture à voix haute, en français, des heures, nombres, prix,
//! pourcentages et températures. Seul le texte destiné au TTS passe ici.
//! Prudence : un mot qui n'a pas exactement une forme connue reste tel quel
//! (versions, URL, dates, identifiants, numéros de téléphone).

/// Réécrit en toutes lettres les nombres et heures reconnus de `text`.
pub(crate) fn spoken(text: &str) -> String {
    let start = text.len() - text.trim_start().len();
    let mut out = String::from(&text[..start]);
    let toks = tokens(&text[start..]);
    let mut i = 0;
    while i < toks.len() {
        let (said, used) = read(&toks, i).unwrap_or_else(|| (toks[i].0.to_string(), 1));
        out.push_str(&said);
        out.push_str(toks[i + used - 1].1);
        i += used;
    }
    out
}

/// Mots et l'espace qui suit chacun.
fn tokens(s: &str) -> Vec<(&str, &str)> {
    let mut v = Vec::new();
    let mut rest = s;
    while !rest.is_empty() {
        let w = rest.find(char::is_whitespace).unwrap_or(rest.len());
        let after = &rest[w..];
        let ws = after.len() - after.trim_start().len();
        v.push((&rest[..w], &after[..ws]));
        rest = &after[ws..];
    }
    v
}

/// (ponctuation ouvrante, cœur, ponctuation finale).
fn punct(w: &str) -> (&str, &str, &str) {
    let core = w.trim_start_matches(|c: char| "(«\"'[“‘".contains(c));
    let pre = &w[..w.len() - core.len()];
    let c = core.trim_end_matches(|c: char| ".,;:!?)»\"'…]”’".contains(c));
    (pre, c, &core[c.len()..])
}

fn digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

/// Séparateur admis entre groupes de chiffres ou avant une unité.
fn thin(ws: &str) -> bool {
    matches!(ws, " " | "\u{a0}" | "\u{202f}")
}

/// Lit le mot `i` (et parfois les suivants) : texte dit et mots consommés.
fn read(t: &[(&str, &str)], i: usize) -> Option<(String, usize)> {
    let (pre, core, post) = punct(t[i].0);
    if !core.starts_with(|c: char| c.is_ascii_digit() || matches!(c, '-' | '−' | '+')) {
        return None;
    }
    if let Some(s) = time(core) {
        return Some((format!("{pre}{s}{post}"), 1));
    }
    let next = |k: usize| (k < t.len() && thin(t[k - 1].1)).then(|| punct(t[k].0));

    // « 14 h 05 », « 1 h »
    if digits(core) && core.len() <= 3 && post.is_empty() {
        if let Some(("", "h", hp)) = next(i + 1) {
            let h = core.parse().ok()?;
            if hp.is_empty() {
                if let Some(("", m, mp)) = next(i + 2) {
                    if m.len() == 2 && digits(m) {
                        if let Some(s) = hours(h, Some(m.parse().ok()?)) {
                            return Some((format!("{pre}{s}{mp}"), 3));
                        }
                    }
                }
            }
            return Some((format!("{pre}{}{hp}", hours(h, None)?), 2));
        }
    }

    // Suite de groupes de chiffres : téléphone (laissé tel quel) ou milliers.
    let mut n = 1;
    loop {
        let last = punct(t[i + n - 1].0).2;
        match next(i + n) {
            Some(("", c, _)) if last.is_empty() && digits(c) => n += 1,
            _ => break,
        }
    }
    let first = core.trim_start_matches('+');
    let groups_ok = first.len() <= 3
        && !first.starts_with('0')
        && (1..n).all(|k| punct(t[i + k].0).1.len() == 3);
    if digits(first) && (core.starts_with('+') || (n >= 3 && !groups_ok)) {
        let mut s = String::new();
        for k in i..i + n {
            s.push_str(t[k].0);
            if k + 1 < i + n {
                s.push_str(t[k].1);
            }
        }
        return Some((s, n));
    }

    let mut num = parse_num(core)?;
    let (mut post, mut k) = (post, i);
    if num.int.len() <= 3 && !num.int.starts_with('0') {
        while num.dec.is_none() && num.unit.is_none() && post.is_empty() {
            let Some(("", c, p)) = next(k + 1) else { break };
            let Some(g) = parse_num(c) else { break };
            if g.neg || g.int.len() != 3 {
                break;
            }
            num.int.push_str(&g.int);
            (num.dec, num.unit, post, k) = (g.dec, g.unit, p, k + 1);
        }
    }
    if num.unit.is_none() && post.is_empty() {
        if let Some(("", c, p)) = next(k + 1) {
            if let Some(u) = unit(c) {
                (num.unit, post, k) = (Some(u), p, k + 1);
            }
        }
    }
    if num.int.len() > 12 || (num.int.len() > 1 && num.int.starts_with('0')) {
        return None;
    }
    Some((format!("{pre}{}{post}", say(&num)), k - i + 1))
}

#[derive(Clone, Copy, PartialEq)]
enum Unit {
    Percent,
    Euro,
    Degree,
    Celsius,
}

fn unit(s: &str) -> Option<Unit> {
    match s {
        "%" => Some(Unit::Percent),
        "€" => Some(Unit::Euro),
        "°" => Some(Unit::Degree),
        "°C" => Some(Unit::Celsius),
        _ => None,
    }
}

struct Num<'a> {
    neg: bool,
    int: String,
    dec: Option<&'a str>,
    unit: Option<Unit>,
}

/// `-12,5°C`, `85%`, `19,99€`, `3,14`, `42`.
fn parse_num(s: &str) -> Option<Num<'_>> {
    let (neg, s) = match s.strip_prefix(|c: char| c == '-' || c == '−') {
        Some(r) => (true, r),
        None => (false, s),
    };
    let lead = |s: &str| s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len());
    let (int, rest) = s.split_at(lead(s));
    if int.is_empty() {
        return None;
    }
    let (dec, rest) = match rest.strip_prefix(',') {
        Some(r) if lead(r) > 0 => (Some(&r[..lead(r)]), &r[lead(r)..]),
        Some(_) => return None,
        None => (None, rest),
    };
    let unit = if rest.is_empty() {
        None
    } else {
        Some(unit(rest)?)
    };
    Some(Num {
        neg,
        int: int.into(),
        dec,
        unit,
    })
}

fn say(n: &Num) -> String {
    let v: u64 = n.int.parse().unwrap_or(0);
    let mut s = String::from(if n.neg { "moins " } else { "" });
    if n.unit == Some(Unit::Euro) && n.dec.is_none_or(|d| d.len() <= 2) {
        let cents = n.dec.map_or(0, |d| {
            d.parse::<u64>().unwrap_or(0) * if d.len() == 1 { 10 } else { 1 }
        });
        if v == 0 && cents > 0 {
            return s + &cardinal(cents) + if cents > 1 { " centimes" } else { " centime" };
        }
        s += &cardinal(v);
        let noun = if ["million", "millions", "milliard", "milliards"]
            .iter()
            .any(|w| s.ends_with(*w))
        {
            " d'euros"
        } else if v > 1 {
            " euros"
        } else {
            " euro"
        };
        s += noun;
        if cents > 0 {
            s = s + " et " + &cardinal(cents) + if cents == 1 { " centime" } else { " centimes" };
        }
        return s;
    }
    s += &cardinal(v);
    if let Some(d) = n.dec {
        s = s + " virgule " + &decimals(d);
    }
    let plural = if v > 1 { "s" } else { "" };
    match n.unit {
        None => {}
        Some(Unit::Percent) => s += " pour cent",
        Some(Unit::Euro) => s = s + " euro" + plural,
        Some(Unit::Degree) => s = s + " degré" + plural,
        Some(Unit::Celsius) => s = s + " degré" + plural + " Celsius",
    }
    s
}

/// Partie décimale : zéros de tête dits un à un, puis le reste en nombre
/// (chiffre par chiffre au-delà de trois chiffres).
fn decimals(d: &str) -> String {
    let rest = d.trim_start_matches('0');
    let mut w = vec!["zéro".to_string(); d.len() - rest.len()];
    if rest.len() <= 3 {
        if !rest.is_empty() {
            w.push(cardinal(rest.parse().unwrap_or(0)));
        }
    } else {
        w.extend(rest.bytes().map(|b| cardinal((b - b'0') as u64)));
    }
    w.join(" ")
}

/// `14h05`, `14h`, `14:05`.
fn time(s: &str) -> Option<String> {
    let (h, m) = s.split_once(|c: char| c == 'h' || c == ':')?;
    if !digits(h) || h.len() > 3 {
        return None;
    }
    if m.is_empty() {
        return if s.ends_with('h') {
            hours(h.parse().ok()?, None)
        } else {
            None
        };
    }
    if m.len() != 2 || !digits(m) || h.len() > 2 {
        return None;
    }
    let h: u32 = h.parse().ok()?;
    if s.contains(':') && h > 23 {
        return None;
    }
    hours(h, Some(m.parse().ok()?))
}

fn hours(h: u32, m: Option<u32>) -> Option<String> {
    if let Some(m) = m {
        if h > 24 || m > 59 {
            return None;
        }
    }
    let m = m.unwrap_or(0);
    let named = match h {
        0 => Some("minuit"),
        12 => Some("midi"),
        _ => None,
    };
    let mut s = match named {
        Some(n) => n.to_string(),
        None => fem(cardinal(h.into())) + if h > 1 { " heures" } else { " heure" },
    };
    match (named.is_some(), m) {
        (_, 0) => {}
        (true, 15) => s += " et quart",
        (true, 30) => s += " et demi",
        _ => s = s + " " + &fem(cardinal(m.into())),
    }
    Some(s)
}

fn fem(s: String) -> String {
    if s.ends_with("un") { s + "e" } else { s }
}

const UNITS: [&str; 17] = [
    "zéro", "un", "deux", "trois", "quatre", "cinq", "six", "sept", "huit", "neuf", "dix", "onze",
    "douze", "treize", "quatorze", "quinze", "seize",
];

fn cardinal(mut n: u64) -> String {
    if n == 0 {
        return "zéro".into();
    }
    let mut parts = Vec::new();
    for (scale, name) in [(1_000_000_000, "milliard"), (1_000_000, "million")] {
        let q = n / scale;
        if q > 0 {
            parts.push(format!(
                "{} {name}{}",
                hundreds(q, true),
                if q > 1 { "s" } else { "" }
            ));
            n %= scale;
        }
    }
    match n / 1000 {
        0 => {}
        1 => parts.push("mille".into()),
        q => parts.push(format!("{} mille", hundreds(q, false))),
    }
    if n % 1000 > 0 {
        parts.push(hundreds(n % 1000, true));
    }
    parts.join(" ")
}

/// `end` : rien ne suit, ou « millions » (accord de « cents », « vingts »).
fn hundreds(n: u64, end: bool) -> String {
    let (h, r) = (n / 100, n % 100);
    let c = match h {
        0 => return tens(r, end),
        1 => "cent".to_string(),
        _ => format!("{} cent", UNITS[h as usize]),
    };
    match r {
        0 if h > 1 && end => c + "s",
        0 => c,
        _ => format!("{c} {}", tens(r, end)),
    }
}

fn tens(n: u64, end: bool) -> String {
    let (t, u) = ((n / 10) as usize, (n % 10) as usize);
    match n {
        0..=16 => UNITS[n as usize].into(),
        17..=19 => format!("dix-{}", UNITS[u]),
        80 if end => "quatre-vingts".into(),
        80 => "quatre-vingt".into(),
        81..=99 => format!("quatre-vingt-{}", tens(n - 80, end)),
        _ => {
            let base = [
                "",
                "",
                "vingt",
                "trente",
                "quarante",
                "cinquante",
                "soixante",
                "soixante",
            ][t];
            let r = if t == 7 { u + 10 } else { u };
            match r {
                0 => base.into(),
                1 | 11 => format!("{base} et {}", UNITS[r]),
                _ => format!("{base}-{}", tens(r as u64, end)),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::spoken;

    fn check(cases: &[(&str, &str)]) {
        for (input, want) in cases {
            assert_eq!(spoken(input), *want, "entrée : {input:?}");
        }
    }

    #[test]
    fn times() {
        check(&[
            (
                "Rendez-vous à 14h05.",
                "Rendez-vous à quatorze heures cinq.",
            ),
            ("à 14 h 05", "à quatorze heures cinq"),
            ("à 14:05", "à quatorze heures cinq"),
            ("12h30", "midi et demi"),
            ("00h15", "minuit et quart"),
            ("0h", "minuit"),
            ("12h", "midi"),
            ("12h05", "midi cinq"),
            ("18h45", "dix-huit heures quarante-cinq"),
            ("dans 1 h", "dans une heure"),
            ("1h01", "une heure une"),
            ("21h21", "vingt et une heures vingt et une"),
            ("14h00", "quatorze heures"),
            ("(9h30)", "(neuf heures trente)"),
            ("48 h", "quarante-huit heures"),
            ("25h70 3:2 24:00", "25h70 3:2 24:00"),
        ]);
    }

    #[test]
    fn cardinals() {
        check(&[
            (
                "0, 1, 16, 17, 21, 70, 71, 80, 81, 91, 99",
                "zéro, un, seize, dix-sept, vingt et un, soixante-dix, soixante et onze, quatre-vingts, quatre-vingt-un, quatre-vingt-onze, quatre-vingt-dix-neuf",
            ),
            (
                "100, 101, 200, 280, 1000, 1001",
                "cent, cent un, deux cents, deux cent quatre-vingts, mille, mille un",
            ),
            ("2024", "deux mille vingt-quatre"),
            ("1 250", "mille deux cent cinquante"),
            ("80 000 et 200 000", "quatre-vingt mille et deux cent mille"),
            ("1 000 000", "un million"),
            ("2 200 000 000", "deux milliards deux cents millions"),
            ("-5", "moins cinq"),
            ("Il a 3 ans, pas 4.", "Il a trois ans, pas quatre."),
        ]);
    }

    #[test]
    fn decimals_and_units() {
        check(&[
            ("3,14", "trois virgule quatorze"),
            ("3,05", "trois virgule zéro cinq"),
            ("0,5", "zéro virgule cinq"),
            ("1 250 €", "mille deux cent cinquante euros"),
            ("19,99 €", "dix-neuf euros et quatre-vingt-dix-neuf centimes"),
            ("19,99€", "dix-neuf euros et quatre-vingt-dix-neuf centimes"),
            ("1,5 €", "un euro et cinquante centimes"),
            ("2,01 €", "deux euros et un centime"),
            ("0 €", "zéro euro"),
            ("0,50 €", "cinquante centimes"),
            ("1 000 000 €", "un million d'euros"),
            ("85 %", "quatre-vingt-cinq pour cent"),
            ("(85\u{a0}%)", "(quatre-vingt-cinq pour cent)"),
            ("22,5 °C", "vingt-deux virgule cinq degrés Celsius"),
            ("-3 °C", "moins trois degrés Celsius"),
            ("1,5 °C", "un virgule cinq degré Celsius"),
            ("90°", "quatre-vingt-dix degrés"),
        ]);
    }

    #[test]
    fn leaves_risky_tokens_alone() {
        check(&[
            ("version 1.2.3", "version 1.2.3"),
            ("Python 3.12", "Python 3.12"),
            ("https://exemple.com/a1?x=2", "https://exemple.com/a1?x=2"),
            ("le 12/05/2024", "le 12/05/2024"),
            ("le 2024-05-01", "le 2024-05-01"),
            ("06 12 34 56 78", "06 12 34 56 78"),
            ("Appelle le 01 23 45 67 89.", "Appelle le 01 23 45 67 89."),
            ("+33 6 12 34 56 78", "+33 6 12 34 56 78"),
            ("0612345678", "0612345678"),
            (
                "abc123 v2 GPT-4 007 1,2,3 10-12",
                "abc123 v2 GPT-4 007 1,2,3 10-12",
            ),
            ("192.168.0.1", "192.168.0.1"),
            ("1234567890123", "1234567890123"),
        ]);
    }

    #[test]
    fn keeps_spacing_and_text() {
        check(&[
            ("", ""),
            ("  bonjour\n", "  bonjour\n"),
            ("a  3\n4 b", "a  trois\nquatre b"),
            ("1  250", "un  deux cent cinquante"),
            ("1 2 3", "1 2 3"),
        ]);
    }
}
