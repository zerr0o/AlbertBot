//! Jetons visuels de Prime Agent Studio (thème sombre), partagés par le HUD
//! et l'app de réglages. Couleurs en `0xRRGGBB` pour `gpui::rgb`.

// Surfaces, de l'arrière vers l'avant.
pub const SIDEBAR: u32 = 0x151618;
pub const BG: u32 = 0x1b1c1e;
pub const SURFACE: u32 = 0x222326;
pub const SURFACE_RAISED: u32 = 0x26272b;
pub const SURFACE_HOVER: u32 = 0x2b2c30;

// Lignes de 1 px.
pub const LINE: u32 = 0x303135;
pub const LINE_SOFT: u32 = 0x28292d;

// Texte.
pub const TEXT: u32 = 0xededea;
pub const MUTED: u32 = 0x96979d;
pub const FAINT: u32 = 0x777983;

// Accent lavande : rare, une action principale par vue.
pub const ACCENT: u32 = 0xb7b2e7;
pub const ACCENT_STRONG: u32 = 0xcbc7f3;
pub const ACCENT_BG: u32 = 0x302e40;
pub const ACCENT_TEXT: u32 = 0xd4d0f4;
pub const ACCENT_INK: u32 = 0x252132;

// États : un point de 6 px et un mot court.
pub const GREEN: u32 = 0x96bca5;
pub const BLUE: u32 = 0x88b6f6;
pub const AMBER: u32 = 0xdab982;
pub const RED: u32 = 0xe8a2a2;

pub const FONT_UI: &str = "Segoe UI Variable Text";
pub const FONT_MONO: &str = "Cascadia Code";

// Tailles en px.
pub const TEXT_UI: f32 = 12.;
pub const TEXT_READ: f32 = 13.;
pub const TEXT_META: f32 = 11.;
pub const TEXT_CAPTION: f32 = 10.;
pub const ROW_H: f32 = 38.;
pub const CONTROL_H: f32 = 32.;
pub const RADIUS: f32 = 7.;
pub const RADIUS_CARD: f32 = 12.;
