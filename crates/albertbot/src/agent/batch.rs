//! Passe groupée : plusieurs actions indépendantes d’une même réponse du
//! modèle, pour limiter les allers-retours. Le lot natif (`Ctx::batch`) reste
//! la seule boucle : exécution une à une dans l’ordre, jamais en parallèle,
//! une confirmation par action, refus ou annulation terminal pour le reste.
use serde_json::Value;

use crate::i18n::tr;
use crate::llm::ToolCall;

/// Complète READ_BATCH sans le remplacer.
pub(super) const ACTION_BATCH: [&str; 2] = [
    "Réunis aussi dans une même réponse les actions indépendantes dont tous les paramètres sont connus, par exemple des modifications de fichiers distincts. Elles s’exécutent une à une dans l’ordre, chacune avec sa propre confirmation. Un refus ou une annulation arrête la suite du lot ; après une action en échec, les actions suivantes du lot ne sont pas exécutées. Ne groupe jamais une action avec une autre qui dépend de son résultat, ni avec finish_silently.",
    "Also group in one reply the independent actions whose parameters are all known, for example edits to separate files. They run one by one in order, each with its own confirmation. A refusal or a cancellation stops the rest of the batch; after a failed action, the later actions of the batch are not run. Never group an action with another that depends on its result, or with finish_silently.",
];

/// Lecture pure : peut suivre un échec du lot sans risque. Un outil inconnu
/// (MCP compris) compte comme une action.
fn read_only(call: &ToolCall) -> bool {
    let action = || serde_json::from_str::<Value>(&call.arguments).ok()
        .and_then(|v| v["action"].as_str().map(str::to_owned));
    match call.name.as_str() {
        "file_read" | "file_list" | "process_list" | "computer_observe" | "get_time" | "agent_read" | "agent_list"
        | "journal_read" | "notifications_read" | "log_read" => true,
        "computer_windows" => action().as_deref() != Some("focus"),
        "reminder" => action().as_deref() == Some("list"),
        _ => false,
    }
}

/// État d’une seule réponse du modèle. Rien n’est conservé d’une passe à l’autre.
#[derive(Default)]
pub(super) struct Pass {
    failed_effect: bool,
}

impl Pass {
    /// Avant toute confirmation : résultat `tool` à renvoyer sans exécuter.
    pub(super) fn hold(&self, call: &ToolCall) -> Option<&'static str> {
        (self.failed_effect && !read_only(call)).then(|| tr(
            "Non exécuté : une action précédente de ce lot a échoué. Vérifie l’état, puis relance seulement si c’est encore utile.",
            "Not run: an earlier action in this batch failed. Check the state, then retry only if still useful."))
    }

    /// Après exécution. Seul un échec explicite d’une action retient la suite.
    pub(super) fn record(&mut self, call: &ToolCall, result: &str) {
        self.failed_effect |= !read_only(call) && result.starts_with("erreur");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(name: &str, arguments: &str) -> ToolCall {
        ToolCall { id: "c".into(), name: name.into(), arguments: arguments.into() }
    }

    #[test]
    fn only_a_failed_action_holds_the_later_actions_of_the_same_pass() {
        let edit = call("file_edit", r#"{"path":"a","old":"x","new":"y"}"#);
        let mut pass = Pass::default();
        pass.record(&call("file_read", "{}"), "erreur : introuvable");
        pass.record(&edit, "modifié : a");
        pass.record(&call("file_write", "{}"), "Action déjà effectuée, non répétée.");
        assert!(pass.hold(&edit).is_none());
        pass.record(&call("mcp__agenda_creer", "{}"), "erreur : refus du serveur");
        assert!(pass.hold(&edit).is_some());
        for read in [call("file_read", "{}"), call("reminder", r#"{"action":"list"}"#), call("computer_windows", r#"{"action":"wait"}"#)] {
            assert!(pass.hold(&read).is_none(), "{}", read.name);
        }
        for effect in [call("reminder", r#"{"action":"create"}"#), call("computer_windows", r#"{"action":"focus"}"#),
            call("process_start", "{}"), call("unknown_mcp", "{}")] {
            assert!(pass.hold(&effect).is_some(), "{}", effect.name);
        }
        assert!(Pass::default().hold(&edit).is_none());
    }

    #[test]
    fn grouping_rule_keeps_order_confirmations_and_dependencies() {
        let [fr, en] = ACTION_BATCH;
        assert!(fr.contains("indépendantes") && fr.contains("une à une") && fr.contains("propre confirmation")
            && fr.contains("refus") && fr.contains("dépend de son résultat") && fr.contains("finish_silently"));
        assert!(en.contains("independent") && en.contains("one by one") && en.contains("own confirmation")
            && en.contains("refusal") && en.contains("depends on its result") && en.contains("finish_silently"));
    }
}
