# Windows x64, PowerShell 5.1 ou 7. Aucune fenêtre Windows ni connexion.
# Construit une sonde isolée dans TEMP à partir des sources Cargo déjà présentes.
param([switch]$CudaLabels)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$root = (Resolve-Path (Join-Path $PSScriptRoot '../..')).Path
$src = Join-Path $root 'crates/albertbot/src'
$work = Join-Path ([IO.Path]::GetTempPath()) ('ab-ui-' + [guid]::NewGuid().ToString('N'))
$utf8 = New-Object Text.UTF8Encoding($false)

function Read-Source($path) { [IO.File]::ReadAllText($path).Replace("`r`n", "`n") }
function Save-Probe($name, $value) { [IO.File]::WriteAllText((Join-Path $work $name), $value, $utf8) }
# Ne jamais continuer à tester une ancienne version après un changement de structure.
function Replace-One([string]$text, [string]$from, [string]$to) {
    $i = $text.IndexOf($from, [StringComparison]::Ordinal)
    if ($i -lt 0 -or $i -ne $text.LastIndexOf($from, [StringComparison]::Ordinal)) { throw "Expected one match: $from" }
    $text.Replace($from, $to)
}
function Slice([string]$text, [string]$from, [string]$until) {
    $i = $text.IndexOf($from, [StringComparison]::Ordinal)
    $j = $text.IndexOf($until, [StringComparison]::Ordinal)
    if ($i -lt 0 -or $j -le $i) { throw "Missing source span: $from ... $until" }
    $text.Substring($i, $j - $i)
}

# Le TestWindow n'utilise ni le bureau ni une vraie police. Il faut donner des
# identifiants distincts et une surface non vide aux glyphes, sinon la scène
# ne contient aucun caractère. Ne changer ni Taffy ni les composants de saisie.
function Prepare-Gpui($source) {
    $copy = Join-Path $work 'gpui'
    $null = New-Item -ItemType Directory -Path $copy
    foreach ($item in 'src','resources','build.rs','LICENSE-APACHE','README.md') {
        Copy-Item -LiteralPath (Join-Path $source $item) -Destination $copy -Recurse
    }
    # Le support git2 des tests de gpui_util n'est pas nécessaire au TestWindow.
    $manifest = Read-Source (Join-Path $source 'Cargo.toml')
    Save-Probe 'gpui/Cargo.toml' (Replace-One $manifest '"util/test-support",' '')
    $noop = Read-Source (Join-Path $copy 'src/platform.rs')
    $noop = Replace-One $noop '600.0 * glyph_id.0 as f32' 'std::env::args().nth(2).unwrap().parse::<f32>().unwrap() * (if glyph_id.0 > 0xffff {2.} else {1.})'
    $noop = Replace-One $noop 'GlyphId(ch.len_utf16() as u32)' 'GlyphId(ch as u32)'
    $noop = Replace-One $noop 'is_emoji: glyph.0 == 2,' 'is_emoji: c.len_utf16() == 2,'
    $noop = Replace-One $noop 'if glyph.0 == 2 {' 'if c.len_utf16() == 2 {'
    $raster = 'fn glyph_raster_bounds(&self, _params: &RenderGlyphParams) -> Result<Bounds<DevicePixels>> {'
    $noop = Replace-One $noop ($raster + "`n        Ok(Default::default())") ($raster + '
        Ok(Bounds { origin: Point { x: DevicePixels(1), y: DevicePixels(-3) }, size: size(DevicePixels(1), DevicePixels(1)) })')
    $noop = Replace-One $noop 'Ok((raster_bounds.size, Vec::new()))' 'Ok((raster_bounds.size, vec![255]))'
    Save-Probe 'gpui/src/platform.rs' $noop
    $test = Read-Source (Join-Path $copy 'src/platform/test/window.rs')
    $test = Replace-One $test "fn scale_factor(&self) -> f32 {`n        2.0" 'fn scale_factor(&self) -> f32 { std::env::args().nth(1).unwrap().parse().unwrap()'
    # Champ inutilisé de la tuile de test : préserver tri et identité des tuiles.
    $test = Replace-One $test 'padding: 0,' 'padding: match key { AtlasKey::Glyph(p) => p.glyph_id.0, _ => 0 },'
    Save-Probe 'gpui/src/platform/test/window.rs' $test
    # Observer les limites de chaque bloc de texte avant peinture. Le test compare
    # leur contenu aux glyphes de la trame, y compris les boutons et les erreurs.
    $text = Read-Source (Join-Path $copy 'src/elements/text.rs')
    $mark = 'element_state.bounds = Some(bounds);'
    Save-Probe 'gpui/src/elements/text.rs' (Replace-One $text $mark ($mark + ' Window::trace_test_text(bounds, text);'))
    $window = Read-Source (Join-Path $copy 'src/window.rs')
    $swap = 'mem::swap(&mut self.rendered_frame, &mut self.next_frame);'
    $window = Replace-One $window $swap ($swap + ' self.trace_glyphs();')
    Save-Probe 'gpui/src/window.rs' ($window + "`n" + (Read-Source (Join-Path $PSScriptRoot 'glyphs.rs')))
}

# Importer uniquement la vue, les états et les libellés, sans aucun appel Win32.
function Prepare-Hud {
    $hud = Read-Source (Join-Path $src 'hud.rs')
    $parts = (Slice $hud '/// État affiché par le HUD.' '/// Messages destinés au HUD') +
        (Slice $hud 'pub(crate) const DETAIL_LIMIT:' "/// Poignée d'envoi vers le HUD") +
        (Slice $hud 'pub fn unread_label(' '/// Copie `text`') +
        (Slice $hud 'struct Hud {' '// ------------------------------------------------------------------- app')
    $parts = Replace-One $parts '.size_full()' '.size_full().on_children_prepainted(|b,_,_| BOXES.set(Some((b[0], b[1]))))'
    $parts = Replace-One $parts '.child(marker)' '.on_children_prepainted(|b,_,_| MARKER.set(Some(b[0]))).child(marker)'
    Save-Probe 'hud_view.rs' $parts
    Save-Probe 'hud.rs' (Read-Source (Join-Path $PSScriptRoot 'hud.rs'))
}

# Importer la vue entière, le catalogue et les libellés, mais pas les lecteurs de
# fichiers, le réseau, les moteurs de transcription ou le lecteur audio.
function Prepare-Install {
    Save-Probe 'install_view.rs' (Replace-One (Read-Source (Join-Path $src 'settings/install.rs')) '//! Page' '// Page')
    Save-Probe 'install.rs' (Read-Source (Join-Path $PSScriptRoot 'install.rs'))
    $catalog = Read-Source (Join-Path $src 'models.rs')
    $checksum = Slice $catalog 'if sha256(path)? != f.sha256 {' 'fn sha256(path:'
    $message = Slice $checksum 'crate::tr_fmt!' ');'
    Save-Probe 'packs.rs' ((Slice $catalog 'pub struct File {' 'fn dir()') +
        (Slice $catalog 'pub fn pack(' '/// Lot de transcription à charger') +
        (Slice $catalog 'pub const PACKS:' '#[cfg(test)]') +
        "pub fn mismatch(f: &File) -> String { $message }")
    $stt = Read-Source (Join-Path $src 'stt.rs')
    Save-Probe 'load.rs' ('#[derive(Clone, Copy, PartialEq)]' + (Slice $stt 'pub(crate) enum Load {' 'struct Preparation {'))
    $transcription = Read-Source (Join-Path $src 'settings/transcription.rs')
    # Vraie page Transcription (options, badges, états) ; lots et moteur simulés par transcription.rs.
    $view = Slice $transcription 'fn selectable(' '#[cfg(test)]'
    $view = Replace-One $view 'crate::stt::load_error()' 'load_error()'
    $view = Replace-One $view 'transcriptions().iter().map(|&t| option_row(s, cx, t))' 'rows().into_iter().map(|t| option_row(s, cx, t))'
    $view = Replace-One $view 'div().child(row)' 'div().on_children_prepainted(move |b,_,_| ROW_BOUNDS.with(|r| { r.borrow_mut().insert(value, b[0]); })).child(row)'
    Save-Probe 'transcription_view.rs' $view
    Save-Probe 'transcription.rs' (Read-Source (Join-Path $PSScriptRoot 'transcription.rs'))
}

function Prepare-Form {
    foreach ($item in 'theme.rs','i18n.rs') { Save-Probe $item (Read-Source (Join-Path $src $item)) }
    $ui = Read-Source (Join-Path $src 'settings/ui.rs')
    $ui = Replace-One $ui 'let measured = bounds.clone();' 'let measured = bounds.clone(); let field=crate::FIELD.take();'
    $ui = Replace-One $ui 'measured.set(children.into_iter()' 'if let Some(id)=field { assert_eq!(children.len(),1); crate::INPUTS.with(|i|i.borrow_mut().insert(id,children[0])); } measured.set(children.into_iter()'
    $status = 'pub fn status(color: u32, word: impl Into<SharedString>) -> Div {'
    $ui = Replace-One $ui ($status + "`n    div()") ($status + '
        let word: SharedString=word.into(); let name=word.to_string();
        div().on_children_prepainted(move |b,_,_| crate::WORDS.with(|w| w.borrow_mut().push((name.clone(), b[1]))))')
    $ui = Replace-One $ui '.child(word.into())' '.child(word)'
    $ui = Replace-One $ui 'div().flex_none().child(control)' 'div().flex_none().on_children_prepainted(move |b,_,_| crate::SWITCHES.with(|r| { r.borrow_mut().insert(title, b[0]); })).child(control)'
    Save-Probe 'ui.rs' $ui

    $page = Read-Source (Join-Path $src 'settings/model.rs')
    $page = Replace-One $page '//! Page' '// Page'
    $page = Replace-One $page (Slice $page 'fn list_models(' '/// Ce que l') 'fn list_models(_: &mut Settings, _: &mut Context<Settings>) { panic!("no real list") }'
    $page = Replace-One $page 'reqwest::Url' 'gpui::http_client::Url'
    $list = '.children(s.cfg.providers.keys().map('
    $page = Replace-One $page $list ('.on_children_prepainted(|b,_,_| crate::ROWS.with(|r| *r.borrow_mut() = b.into_iter().take(3).collect()))' + $list)
    $page = Replace-One $page '.items_end()' '.items_end().on_children_prepainted(|b,_,_|crate::COLUMN.set(Some(b[0].union(&b[1]))))'
    $page = Replace-One $page 'div().flex().gap(px(8.)).child(' 'div().flex().gap(px(8.)).on_children_prepainted(|b,_,_|crate::BUTTON.set(Some(b[1]))).child('
    Save-Probe 'provider.rs' $page
    Save-Probe 'choices.rs' (Read-Source (Join-Path $src 'settings/choices.rs'))
    $profile = Read-Source (Join-Path $src 'config.rs')
    $decision = Slice $profile 'pub const OPENROUTER:' 'pub struct Hud {'
    Save-Probe 'decision_config.rs' ($decision.Substring(0, $decision.LastIndexOf('#[derive(')))
    $api = Read-Source (Join-Path $src 'decision.rs')
    Save-Probe 'decision_api.rs' ((Slice $api 'pub(crate) fn key(' '#[derive(Clone)]') +
        (Slice $api 'pub(crate) struct Model {' '/// Catalogue public'))
    $picker = Read-Source (Join-Path $src 'settings/decision_picker.rs')
    Save-Probe 'decision_picker.rs' (Replace-One $picker (Slice $picker 'fn load(' 'fn price(') 'fn load(_: &mut Settings, _: &mut Context<Settings>) { panic!("no real list") }')


    $s = Read-Source (Join-Path $src 'settings/mod.rs')
    $fields = (Slice $s 'pub fn field_on(' '/// Enregistre une clé') + (Slice $s 'pub fn key_block(' '/// Affiche une page')
    $inputFn = 'pub fn input(state: &Entity<InputState>, mono: bool) -> Div {'
    $fields = Replace-One $fields $inputFn ($inputFn + ' FIELD.set(Some(state.entity_id()));')
    $fields += (Slice $s 'pub fn unique_name<' '/// Une modification externe') + (Slice $s 'fn apply_theme(' 'struct Speaker(')
    $render = Slice $s 'impl Render for Settings {' '/// Impose les jetons Studio'
    $toolPage = Read-Source (Join-Path $src 'settings/pages.rs')
    Save-Probe 'tools_view.rs' ((Slice $toolPage 'use super::ui::' 'pub struct Behavior {') +
        (Slice $toolPage 'impl Tools {' 'impl Behavior {') + (Slice $toolPage 'fn add_dir(' 'pub fn render_behavior('))
    $render = Replace-One $render (Slice $render 'let page = match self.page {' "        div()`n            .size_full()") 'let page = match self.page { Page::Tools => pages::render_tools(self, cx), Page::Install => install::render(self, cx), Page::Transcription => transcription::render(self, cx), Page::Model => model::render(self, window, cx), Page::Decisions => decision_picker::render(self, cx), _ => panic!("unexpected page") };'
    # Vrais contrôles de navigation, observateurs du clavier et pied. Exclure les accès
    # au profil et le rafraîchissement périodique, qui masquerait une régression.
    $pages = Slice $s '#[derive(Clone, Copy, PartialEq)]' 'pub struct Settings {'
    $nav = Slice $s '    fn language_control(' 'impl Render for Settings {'
    Save-Probe 'settings.rs' ($pages + $fields + 'impl Settings {' + $nav + $render)
    $focus = Slice $s '        this.focus.focus(window);' '        // Deux fois par seconde'
    Save-Probe 'focus.rs' ('{ let this = &s;' + $focus + '}')

    # Réutiliser le vrai libellé d'échec et la largeur du statut de mission, sans charger de journal.
    $journal = Read-Source (Join-Path $src 'settings/journal.rs')
    $failure = (Slice $journal 'Erased::Failed => ' 'Erased::Unavailable => ').Trim().TrimEnd(',')
    $failure = Replace-One $failure 'Erased::Failed => ' ''
    $missions = Read-Source (Join-Path $src 'settings/subagents.rs')
    $label = (Slice $missions 'State::Interrupted => tr(' "    }`n}`n`nfn color(").Trim().TrimEnd(',')
    $label = Replace-One $label 'State::Interrupted => ' ''
    $badge = Slice $missions '.child(ui::status(color(&info.state)' '.child(ui::mono(info.id.'
    $badge = Replace-One $badge 'color(&info.state), state_text(&info.state)' ('AMBER, ' + $label)
    # Réglages des sous-agents avant les listes (la page entière n'est pas importée).
    $order = Slice $missions 'pub fn render(' 'fn render_list('
    $settingsAt = $order.IndexOf('"Mission settings"', [StringComparison]::Ordinal)
    $listsAt = $order.IndexOf('tr("Missions", "Missions")', [StringComparison]::Ordinal)
    if ($settingsAt -lt 0 -or $listsAt -lt $settingsAt) { throw 'Activity settings must precede the mission list' }
    # Vraie liste « Activité » : arrêt et reprise passent par les bouchons de activity.rs.
    $view = (Slice $missions '/// Les sous-agents sont listés' '/// Fournisseur retenu') +
        (Slice $missions '/// Libellé affiché' 'pub fn render(') + (Slice $missions 'fn render_list(' '#[cfg(test)]')
    Save-Probe 'activity_view.rs' (Replace-One $view 'crate::orchestrator::resume_mission' 'orchestrator::resume_mission')
    Save-Probe 'activity.rs' (Read-Source (Join-Path $PSScriptRoot 'activity.rs'))
    # Vraie fiche de méthode (nom court, description, exemple vocal), sans dossier skills.
    $skills = Read-Source (Join-Path $src 'settings/skills.rs')
    Save-Probe 'method_view.rs' (Slice $skills 'fn method_name(' 'pub fn render(')
    Save-Probe 'skills.rs' (Read-Source (Join-Path $PSScriptRoot 'skills.rs'))
    # Vraies sections « Surveillances » et « Surveillances personnalisées », vrai interrupteur
    # « Pluie » ; état, règles et commandes simulés par watches.rs.
    $notifications = Read-Source (Join-Path $src 'settings/notifications.rs')
    # Avec la ligne « Pluie » (vrai switch_row).
    $watches = (Slice $notifications 'fn switch_row(' '/// Actions immédiates') + (Slice $notifications '/// Libellé d''une surveillance' 'pub fn render(')
    if (-not $watches.Contains('crate::inbox::watch::')) { throw 'Expected watch view imports' }
    $watches = $watches.Replace('crate::inbox::watch::', 'inbox::watch::')
    Save-Probe 'watches_view.rs' $watches
    Save-Probe 'watches.rs' (Read-Source (Join-Path $PSScriptRoot 'watches.rs'))
    # Vraie option « Mains libres » de la page Touches, brouillon factice dans hands_free.rs.
    Save-Probe 'keys_view.rs' (Slice (Read-Source (Join-Path $src 'settings/keys.rs')) '/// Mains libres' 'pub fn render(')
    Save-Probe 'hands_free.rs' (Read-Source (Join-Path $PSScriptRoot 'hands_free.rs'))
    # Vrais interrupteurs d'annonces de la page Voix, brouillon factice dans main.rs.
    Save-Probe 'voice_view.rs' (Slice (Read-Source (Join-Path $src 'settings/voice.rs')) '/// Annonces vocales' 'pub fn render(')
    Save-Probe 'samples.rs' ("fn failure() -> (u32, &'static str) { $failure }`n" +
        "fn mission() -> Div { div().flex().items_center().h(px(ROW_H))$badge }")
    Save-Probe 'main.rs' (Read-Source (Join-Path $PSScriptRoot 'main.rs'))
}

# PowerShell 5.1 sinon décode les chemins Cargo avec la page de codes OEM.
$previousEncoding = [Console]::OutputEncoding
try {
    [Console]::OutputEncoding = $utf8
    $meta = cargo metadata --format-version 1 --locked --offline --filter-platform x86_64-pc-windows-msvc --manifest-path (Join-Path $root 'Cargo.toml')
    if ($LASTEXITCODE) { throw 'Cargo metadata failed (offline)' }
} finally {
    [Console]::OutputEncoding = $previousEncoding
}
$data = $meta | ConvertFrom-Json
$gpui = @($data.packages | Where-Object { $_.name -eq 'gpui' -and $_.version -eq '0.2.2' })
$widgets = @($data.packages | Where-Object { $_.name -eq 'gpui-component' -and $_.version -eq '0.5.1' })
if ($gpui.Count -ne 1 -or $widgets.Count -ne 1) { throw 'Check instrumented GPUI versions' }
$target = Join-Path $data.target_directory 'ui-probe'
$null = New-Item -ItemType Directory -Path $work
try {
    Prepare-Gpui (Split-Path $gpui[0].manifest_path)
    Prepare-Form
    Prepare-Install
    Prepare-Hud
    Save-Probe 'Cargo.toml' @'
[package]
name = "albertbot-ui-probe"
version = "0.0.0"
edition = "2024"
publish = false
[[bin]]
name = "albertbot-ui-probe"
path = "main.rs"
[features]
# Libellés de la vue seulement. Aucun moteur de calcul dans ce projet.
cuda = []
[dependencies]
gpui = { version = "=0.2.2", default-features = false, features = ["windows-manifest", "test-support"] }
gpui-component = "=0.5.1"
serde = { version = "1", features = ["derive"] }
serde_json = "1"
[patch.crates-io]
gpui = { path = "gpui" }
'@
    # Seule la copie du verrou peut être ajustée pour test-support.
    Copy-Item -LiteralPath (Join-Path $root 'Cargo.lock') -Destination $work
    $labels = @()
    if ($CudaLabels) { $labels = @('--features', 'cuda') }
    cargo build --release --offline @labels --manifest-path (Join-Path $work 'Cargo.toml') --target-dir $target
    if ($LASTEXITCODE) { throw 'GPUI test build failed' }
    foreach ($scale in '1.25','1.0','1.5') {
        foreach ($advance in '450','600') {
            Write-Output "GPUI scale=$scale em=$advance/1000"
            & (Join-Path $target 'release/albertbot-ui-probe.exe') $scale $advance
            if ($LASTEXITCODE) { throw "GPUI failure: scale=$scale, em=$advance/1000" }
        }
    }
} finally {
    Remove-Item -LiteralPath $work -Recurse -Force
}
