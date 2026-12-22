use platform::Color;

#[derive(Debug, Clone, Copy)]
pub struct Theme {
    pub is_dark: bool,
    pub bg_canvas: Color,
    pub page_bg: Color,
    pub strip_bg: Color,
    pub tab_active_bg: Color,
    pub tab_active_border: Color,
    pub tab_inactive_bg: Color,
    pub tab_inactive_border: Color,
    pub pill_bg: Color,
    pub card_bg: Color,
    pub border: Color,
    pub btn_hover: Color,
    pub btn_active: Color,
    pub accent: Color,
    /// Errores y acciones destructivas (ámbar: el rojo es el color principal de la app).
    pub danger: Color,
    pub text_primary: Color,
    pub text_muted: Color,
    pub separator: Color,
}

impl Theme {
    pub const fn dark() -> Self {
        Self {
            is_dark: true,
            bg_canvas: Color::from_hex(0x131316),
            page_bg: Color::from_hex(0x1D1D23),
            strip_bg: Color::from_hex(0x19191F),
            tab_active_bg: Color::from_hex(0x2C2C37),
            tab_active_border: Color::from_hex(0x434355),
            tab_inactive_bg: Color::from_hex(0x212129),
            tab_inactive_border: Color::from_hex(0x2D2D38),
            pill_bg: Color::from_hex(0x23232B),
            card_bg: Color::from_hex(0x1F1F27),
            border: Color::from_hex(0x32323E),
            btn_hover: Color::from_hex(0x2F2F3B),
            btn_active: Color::from_hex(0xDC2F2F),
            accent: Color::from_hex(0xF25555),
            danger: Color::from_hex(0xF5A524),
            text_primary: Color::from_hex(0xF4F4F5),
            text_muted: Color::from_hex(0x9CA3AF),
            separator: Color::from_hex(0x3A3A47),
        }
    }

    pub const fn light() -> Self {
        Self {
            is_dark: false,
            bg_canvas: Color::from_hex(0xE9ECEF),
            page_bg: Color::from_hex(0xFFFFFF),
            strip_bg: Color::from_hex(0xF1F3F6),
            tab_active_bg: Color::from_hex(0xFFFFFF),
            tab_active_border: Color::from_hex(0xC3C9D4),
            tab_inactive_bg: Color::from_hex(0xE4E8EF),
            tab_inactive_border: Color::from_hex(0xCFD5DF),
            pill_bg: Color::from_hex(0xFFFFFF),
            card_bg: Color::from_hex(0xFFFFFF),
            border: Color::from_hex(0xD2D6DE),
            btn_hover: Color::from_hex(0xE2E6EE),
            btn_active: Color::from_hex(0xD92B2B),
            accent: Color::from_hex(0xD92B2B),
            danger: Color::from_hex(0xB45309),
            text_primary: Color::from_hex(0x18181B),
            text_muted: Color::from_hex(0x52525B),
            separator: Color::from_hex(0xD2D6DE),
        }
    }

    /// Fondo tenue para opciones encendidas (el color pleno queda para la herramienta activa).
    pub fn accent_soft(&self) -> Color {
        self.accent.with_alpha(if self.is_dark { 0.20 } else { 0.13 })
    }
}
