use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "kebab-case")]
pub enum ThemeKind {
    #[default]
    Dark,
    Light,
    HighContrast,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct Theme {
    pub kind: ThemeKind,
    pub background: (u8, u8, u8),
    pub foreground: (u8, u8, u8),
    pub accent: (u8, u8, u8),
    pub success: (u8, u8, u8),
    pub warning: (u8, u8, u8),
    pub error: (u8, u8, u8),
}

impl Theme {
    pub const fn dark() -> Self {
        Self {
            kind: ThemeKind::Dark,
            background: (12, 16, 24),
            foreground: (218, 226, 239),
            accent: (74, 196, 255),
            success: (80, 220, 150),
            warning: (255, 190, 75),
            error: (255, 93, 112),
        }
    }

    pub const fn light() -> Self {
        Self {
            kind: ThemeKind::Light,
            background: (245, 247, 250),
            foreground: (32, 42, 56),
            accent: (0, 111, 184),
            success: (0, 132, 91),
            warning: (157, 92, 0),
            error: (186, 36, 54),
        }
    }

    pub const fn high_contrast() -> Self {
        Self {
            kind: ThemeKind::HighContrast,
            background: (0, 0, 0),
            foreground: (255, 255, 255),
            accent: (0, 255, 255),
            success: (0, 255, 0),
            warning: (255, 255, 0),
            error: (255, 70, 70),
        }
    }

    pub fn from_kind(kind: ThemeKind) -> Self {
        match kind {
            ThemeKind::Dark => Self::dark(),
            ThemeKind::Light => Self::light(),
            ThemeKind::HighContrast => Self::high_contrast(),
        }
    }
}

impl Default for Theme {
    fn default() -> Self {
        Self::dark()
    }
}
