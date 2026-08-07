#[derive(Copy, Clone, PartialEq, Eq, Debug)]
pub enum Lang {
    Pt,
    En,
}

pub fn tr(lang: Lang, key: &str) -> &'static str {
    use Lang::*;
    match (lang, key) {
        (Pt, "loading") => "Claude Usage — carregando…",
        (En, "loading") => "Claude Usage — loading…",
        (Pt, "refresh") => "Atualizar agora",
        (En, "refresh") => "Refresh now",
        (Pt, "open_usage") => "Abrir página de uso (claude.ai)",
        (En, "open_usage") => "Open usage page (claude.ai)",
        (Pt, "open_config") => "Abrir configurações",
        (En, "open_config") => "Open settings",
        (Pt, "quit") => "Sair",
        (En, "quit") => "Quit",
        (Pt, "used") => "usado",
        (En, "used") => "used",
        (Pt, "resets") => "reseta",
        (En, "resets") => "resets",
        (Pt, "error") => "erro ao consultar uso",
        (En, "error") => "error fetching usage",
        (Pt, "notif_title") => "Uso do Claude",
        (En, "notif_title") => "Claude usage",
        (Pt, "reset_body") => "Nova janela de 5h — cota 100% disponível.",
        (En, "reset_body") => "New 5h window — 100% of your quota available.",
        _ => "",
    }
}
