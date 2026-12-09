//! A terminal color, and the SGR parameters that select it.

/// A terminal color: an ANSI 256-color palette index or 24-bit RGB.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Color {
    /// ANSI 256-color palette index (`0..=255`).
    Ansi256(u8),
    /// 24-bit RGB color.
    Rgb {
        /// Red channel.
        r: u8,
        /// Green channel.
        g: u8,
        /// Blue channel.
        b: u8,
    },
}

/// The channel values of the 6x6x6 color cube at palette entries `16..=231`.
const CUBE_LEVELS: [u8; 6] = [0, 95, 135, 175, 215, 255];

/// The first palette entry of the color cube.
const CUBE_START: u8 = 16;

/// The first palette entry of the 24-step gray ramp, `232..=255`.
const GRAY_START: u8 = 232;

/// The number of steps in the gray ramp.
const GRAY_STEPS: u8 = 24;

/// The channel value of the first gray.
const GRAY_BASE: u8 = 8;

/// The difference in channel value between two neighboring grays.
const GRAY_STEP: u8 = 10;

impl Color {
    /// Map an RGB color to the nearest entry in the 256-color palette.
    ///
    /// Selects between the nearest entry in the 6x6x6 color cube and the
    /// nearest step in the 24-step gray ramp by squared Euclidean distance in
    /// RGB.
    /// Entries `0..=15` are excluded because terminals redefine them.
    /// Returns `Ansi256` colors unchanged.
    #[must_use]
    pub fn to_ansi256(self) -> Self {
        let Self::Rgb { r, g, b } = self else {
            return self;
        };

        let level = |value: u8| {
            (0..CUBE_LEVELS.len())
                .min_by_key(|&i| CUBE_LEVELS[i].abs_diff(value))
                .unwrap_or_default()
        };
        let (ri, gi, bi) = (level(r), level(g), level(b));
        let cube = (CUBE_LEVELS[ri], CUBE_LEVELS[gi], CUBE_LEVELS[bi]);

        let distance = |(cr, cg, cb): (u8, u8, u8)| {
            let d = |a: u8, b: u8| u32::from(a.abs_diff(b)).pow(2);
            d(cr, r) + d(cg, g) + d(cb, b)
        };

        let gray_of = |step: u8| GRAY_BASE + GRAY_STEP * step;
        let step = (0..GRAY_STEPS)
            .min_by_key(|&step| {
                let gray = gray_of(step);
                distance((gray, gray, gray))
            })
            .unwrap_or_default();
        let gray = gray_of(step);

        if distance((gray, gray, gray)) < distance(cube) {
            return Self::Ansi256(GRAY_START + step);
        }

        // Each index is below the cube's side, so the sum stays within its 216
        // entries.
        let side = CUBE_LEVELS.len();
        let index = side * side * ri + side * gi + bi;
        Self::Ansi256(CUBE_START + u8::try_from(index).unwrap_or(u8::MAX - CUBE_START))
    }

    /// Return the SGR foreground parameter string (without `\x1b[` and `m`).
    #[must_use]
    pub fn fg_param(self) -> String {
        match self {
            Self::Ansi256(n) => format!("38;5;{n}"),
            Self::Rgb { r, g, b } => format!("38;2;{r};{g};{b}"),
        }
    }

    /// Return the SGR background parameter string (without `\x1b[` and `m`).
    #[must_use]
    pub fn bg_param(self) -> String {
        match self {
            Self::Ansi256(n) => format!("48;5;{n}"),
            Self::Rgb { r, g, b } => format!("48;2;{r};{g};{b}"),
        }
    }
}

#[cfg(test)]
#[path = "color_tests.rs"]
mod tests;
