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

/// The Rec. 709 luma weights of the red, green, and blue channels, scaled to
/// integers that sum to 10000.
const LUMA_WEIGHTS: [u32; 3] = [2126, 7152, 722];

/// Half the luminance of white, the line between a light and a dark color.
const MID_LUMINANCE: u32 = 10_000 * 255 / 2;

impl Color {
    /// Blend this color `percent`% toward `toward`, rounding each channel to
    /// the nearest value.
    ///
    /// Returns `None` unless both colors are RGB: a palette entry has no fixed
    /// RGB value, since the terminal decides what it looks like.
    /// Values of `percent` above `100` are clamped to `100`.
    #[must_use]
    pub fn blend(self, toward: Self, percent: u8) -> Option<Self> {
        let (
            Self::Rgb { r, g, b },
            Self::Rgb {
                r: tr,
                g: tg,
                b: tb,
            },
        ) = (self, toward)
        else {
            return None;
        };

        let percent = u16::from(percent.min(100));
        let mix = |from: u8, to: u8| {
            // Half of the divisor is added so the division rounds to nearest.
            let mixed = (u16::from(from) * (100 - percent) + u16::from(to) * percent + 50) / 100;

            // A weighted average of two `u8` values is itself within `u8`.
            u8::try_from(mixed).unwrap_or(u8::MAX)
        };

        Some(Self::Rgb {
            r: mix(r, tr),
            g: mix(g, tg),
            b: mix(b, tb),
        })
    }

    /// The RGB value of this color, or `None` for palette entries `0..=15`.
    ///
    /// Entries `16..=255` are the 6x6x6 color cube and the gray ramp, which
    /// xterm-compatible terminals draw with fixed RGB values.
    /// Entries `0..=15` are the terminal's own colors, which it defines itself.
    /// An RGB color is returned unchanged.
    #[must_use]
    pub fn to_rgb(self) -> Option<Self> {
        let Self::Ansi256(index) = self else {
            return Some(self);
        };

        if index >= GRAY_START {
            let gray = GRAY_BASE + GRAY_STEP * (index - GRAY_START);
            return Some(Self::Rgb {
                r: gray,
                g: gray,
                b: gray,
            });
        }

        let cube = usize::from(index.checked_sub(CUBE_START)?);
        let side = CUBE_LEVELS.len();
        Some(Self::Rgb {
            r: CUBE_LEVELS[cube / (side * side)],
            g: CUBE_LEVELS[cube / side % side],
            b: CUBE_LEVELS[cube % side],
        })
    }

    /// Relative luminance as the Rec. 709 weighted sum of the RGB channels, or
    /// `None` for a color without a known RGB value (see [`to_rgb`]).
    ///
    /// Sufficient for comparing brightness between two colors; not a perceptual
    /// lightness scale.
    ///
    /// [`to_rgb`]: Self::to_rgb
    #[must_use]
    pub fn luminance(self) -> Option<u32> {
        let Self::Rgb { r, g, b } = self.to_rgb()? else {
            return None;
        };

        let [wr, wg, wb] = LUMA_WEIGHTS;
        Some(wr * u32::from(r) + wg * u32::from(g) + wb * u32::from(b))
    }

    /// Whether this color is lighter than mid-gray, or `None` for a color
    /// without a known RGB value (see [`to_rgb`]).
    ///
    /// [`to_rgb`]: Self::to_rgb
    #[must_use]
    pub fn is_light(self) -> Option<bool> {
        self.luminance().map(|luminance| luminance > MID_LUMINANCE)
    }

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
