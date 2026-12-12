//! Valide l'heure murale avant l'appel MCP. Aucune réémission : en cas de
//! décalage erroné, l'agent reçoit une correction avant toute création.
use chrono::{DateTime, Datelike, Local, NaiveDateTime, Offset, TimeZone};
use chrono_tz::Europe::Paris;
use serde_json::Value;

pub fn local_time() -> String {
    let now = Local::now();
    let day = ["lundi", "mardi", "mercredi", "jeudi", "vendredi", "samedi", "dimanche"][now.weekday().num_days_from_monday() as usize];
    format!("{day} {} (UTC{})", now.format("%Y-%m-%d %H:%M"), now.offset())
}

pub fn guarded(name: &str) -> bool {
    name == "agenda_creer" || name.ends_with("__agenda_creer")
}

pub fn check_agenda(args: &Value) -> Result<(), String> {
    check_with(args, Local).map_err(|why| format!("Avant envoi : aucun événement créé. {why}"))
}

fn check_with<T: TimeZone>(args: &Value, local: T) -> Result<(), String> {
    let zone = args["fuseau"].as_str().map(|name| name.parse::<chrono_tz::Tz>())
        .transpose().map_err(|_| "Précise un fuseau IANA comme Europe/Paris.")?;
    for key in ["debut", "fin"] {
        let Some(text) = args[key].as_str() else { continue };
        if let Ok(iso) = DateTime::parse_from_rfc3339(text) {
            if zone.is_some() {
                return Err("Avec fuseau, utilise deux horaires locaux sans décalage explicite.".into());
            }
            // La conversion de l'instant tient compte des deux occurrences à l'heure d'hiver.
            let here = iso.with_timezone(&local).fixed_offset();
            if here.offset() != iso.offset() {
                let expected = local.from_local_datetime(&iso.naive_local()).single()
                    .map(|dt| dt.fixed_offset().to_rfc3339()).unwrap_or_else(|| "heure ambiguë ou inexistante".into());
                return Err(format!("{key} : pour l'heure locale demandée, utilise {expected}. Si une autre zone a été explicitement demandée, l'instant équivalent ici est {}.", here.to_rfc3339()));
            }
        } else if let Ok(wall) = text.parse::<NaiveDateTime>() {
            // Le serveur interprète une heure sans fuseau à Paris. Les journées
            // entières ne passent pas ici et restent à la charge du serveur.
            let zoned = zone.unwrap_or(Paris).from_local_datetime(&wall).single()
                .ok_or_else(|| format!("{key} : heure locale ambiguë ou inexistante, précise l'heure."))?;
            if zone.is_none() {
                let here = local.from_local_datetime(&wall).single().ok_or_else(|| format!("{key} : heure locale ambiguë ou inexistante."))?;
                if here.offset().fix() != zoned.offset().fix() {
                    return Err(format!("{key} : le serveur suppose Paris. Pour cette heure locale utilise {}.", here.fixed_offset().to_rfc3339()));
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn agenda_uses_offset_at_the_target_date_for_both_bounds() {
        assert!(guarded("agenda__agenda_creer") && !guarded("agenda__agenda_lire"));
        for (day, offset) in [("2026-12-14", "+01:00"), ("2026-07-14", "+02:00")] {
            let mut args = json!({"debut":format!("{day}T09:00:00-05:00")});
            let err = check_with(&args, Paris).unwrap_err();
            assert!(err.contains(&format!("09:00:00{offset}")));
            args["debut"] = json!(format!("{day}T09:00:00{offset}"));
            assert!(check_with(&args, Paris).is_ok());
            args["fin"] = json!(format!("{day}T09:30:00-05:00"));
            assert!(check_with(&args, Paris).is_err());
        }
    }

    #[test]
    fn explicit_zones_and_daylight_saving() {
        assert!(check_with(&json!({"debut":"2026-03-29"}), Paris).is_ok());
        for day in ["2026-03-29", "2026-10-25"] {
            assert!(check_with(&json!({"debut":format!("{day}T02:30:00")}), Paris).is_err());
        }
        let mut a = json!({"debut":"2026-12-14T09:00:00"});
        assert!(check_with(&a, chrono_tz::America::New_York).is_err());
        a["fuseau"] = json!("America/New_York");
        assert!(check_with(&a, Paris).is_ok());
    }
}
