//! The main window's optional desktop material, independent of its light or dark mode.

/// An opaque window or a tint over the desktop compositor's blurred backdrop.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WindowBackdrop {
    /// The regular, opaque PdfCraft interface.
    #[default]
    Solid,
    /// A clearer tint through which more of the blurred desktop is visible.
    Glassy,
    /// A stronger tint that softens the desktop further.
    Frosted,
    /// A cool blue tint over the blurred desktop.
    Cool,
    /// A warm tint over the blurred desktop.
    Warm,
}

impl WindowBackdrop {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Solid => "solid",
            Self::Glassy => "glassy",
            Self::Frosted => "frosted",
            Self::Cool => "cool",
            Self::Warm => "warm",
        }
    }

    pub(crate) fn from_name(name: &str) -> Option<Self> {
        match name {
            "solid" => Some(Self::Solid),
            "glassy" => Some(Self::Glassy),
            "frosted" => Some(Self::Frosted),
            "cool" => Some(Self::Cool),
            "warm" => Some(Self::Warm),
            _ => None,
        }
    }
}

#[cfg(any(windows, test))]
mod tint {
    use super::WindowBackdrop;
    use craft::theme::{ColorToken, Rgba, ThemeDef, ThemeId, builtins};
    use std::sync::{Arc, LazyLock};

    /// These are private runtime materials; regular and imported theme files still require
    /// opaque surfaces. Fields and page artwork keep their original colors.
    pub(crate) fn theme(style: WindowBackdrop) -> Option<Arc<ThemeDef>> {
        static GLASSY: LazyLock<Option<Arc<ThemeDef>>> = LazyLock::new(|| tint("pdfcraft.glassy", 224, [0; 3], [0; 3]));
        static FROSTED: LazyLock<Option<Arc<ThemeDef>>> = LazyLock::new(|| tint("pdfcraft.frosted", 244, [0; 3], [0; 3]));
        static COOL: LazyLock<Option<Arc<ThemeDef>>> = LazyLock::new(|| tint("pdfcraft.cool", 238, [-14, -6, 0], [-1, 2, 12]));
        static WARM: LazyLock<Option<Arc<ThemeDef>>> = LazyLock::new(|| tint("pdfcraft.warm", 238, [0, -5, -14], [10, 3, -2]));
        match style {
            WindowBackdrop::Solid => None,
            WindowBackdrop::Glassy => GLASSY.clone(),
            WindowBackdrop::Frosted => FROSTED.clone(),
            WindowBackdrop::Cool => COOL.clone(),
            WindowBackdrop::Warm => WARM.clone(),
        }
    }

    fn tint(id: &str, alpha: u8, light: [i8; 3], dark: [i8; 3]) -> Option<Arc<ThemeDef>> {
        use ColorToken::{SurfaceBackground, SurfaceCanvas, SurfaceChrome, SurfacePanel};
        let mut theme = builtins().iter().find(|theme| theme.id.as_str() == "craft.graphite")?.clone();
        theme.id = ThemeId::parse(id).ok()?;
        let overrides = theme.apps.iter_mut().find(|(app, _)| app.as_str() == "pdfcraft")?.1;
        for (pins, offsets) in [(&mut overrides.pins.light, light), (&mut overrides.pins.dark, dark)] {
            for token in [SurfaceBackground, SurfaceCanvas, SurfaceChrome, SurfacePanel] {
                let color = &mut pins.colors.get_mut(&token)?.0;
                for (channel, offset) in color[..3].iter_mut().zip(offsets) {
                    *channel = channel.saturating_add_signed(offset);
                }
                color[3] = alpha;
            }
        }
        // The opaque palette can use softer secondary text. Preserve separation between
        // the text roles while allowing for a bright desktop in dark mode or vice versa.
        overrides.pins.light.colors.insert(ColorToken::TextMuted, Rgba::rgb(73, 73, 81));
        overrides.pins.light.colors.insert(ColorToken::TextFaint, Rgba::rgb(83, 83, 91));
        overrides.pins.dark.colors.insert(ColorToken::TextFaint, Rgba::rgb(178, 178, 186));
        Some(Arc::new(theme))
    }
}

#[cfg(windows)]
pub(crate) use tint::theme;

#[cfg(test)]
mod tests {
    use super::*;
    use craft::theme::{AppId, Appearance, Contrast, Mode, Rgba, Size, TextSize, contrast_ratio, over, resolve};

    #[test]
    fn text_and_focus_stay_readable_over_light_and_dark_desktops() {
        let app = AppId::parse("pdfcraft").ok();
        for mode in [Mode::Light, Mode::Dark] {
            let appearance =
                Appearance { mode, contrast: Contrast::Standard, size: Size::Comfortable, text_size: TextSize::Small, reduced_motion: true };
            for style in [WindowBackdrop::Glassy, WindowBackdrop::Frosted, WindowBackdrop::Cool, WindowBackdrop::Warm] {
                let Some(theme) = tint::theme(style) else {
                    unreachable!("the built-in Graphite palette must supply the backdrop colors");
                };
                let colors = resolve(&theme, appearance, app.as_ref()).tokens.color;
                let s = colors.surface;
                assert_eq!(s.raised.a(), 255);
                assert_eq!(s.sunken.a(), 255);
                for surface in [s.background, s.canvas, s.panel, s.chrome] {
                    assert!(surface.a() < 255);
                    for desktop in [Rgba::BLACK, Rgba::WHITE] {
                        let visible = over(surface, desktop);
                        for ink in [colors.text.normal, colors.text.muted, colors.text.faint] {
                            assert!(contrast_ratio(ink, visible) >= 4.5, "{style:?} {mode:?}: {ink:?} over {visible:?}");
                        }
                        assert!(contrast_ratio(colors.line.focus, visible) >= 3.0, "{style:?} {mode:?}: focus on {visible:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn tinted_backdrops_are_distinct_in_both_modes() {
        let app = AppId::parse("pdfcraft").ok();
        for mode in [Mode::Light, Mode::Dark] {
            let appearance =
                Appearance { mode, contrast: Contrast::Standard, size: Size::Comfortable, text_size: TextSize::Small, reduced_motion: true };
            let panel = |style| tint::theme(style).map(|theme| resolve(&theme, appearance, app.as_ref()).tokens.color.surface.panel);
            let Some(cool) = panel(WindowBackdrop::Cool) else {
                unreachable!("the cool theme is available");
            };
            let Some(warm) = panel(WindowBackdrop::Warm) else {
                unreachable!("the warm theme is available");
            };
            assert!(cool.0[2] > cool.0[0], "cool tint has more blue");
            assert!(warm.0[0] > warm.0[2], "warm tint has more red");
        }
    }
}
