// Imports
use super::medium::{Medium, painted_length};
use super::textureddotsdistribution::TexturedDotsDistribution;
use crate::Color;
use crate::penpath::{Element, Segment};
use crate::style::PressureCurve;
use p2d::math::Vector2;
use serde::{Deserialize, Serialize};

/// Options for shapes that can be drawn in a textured style.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename = "textured_options")]
pub struct TexturedOptions {
    /// What the stroke is drawn with. The density and distribution only apply to dots.
    #[serde(rename = "medium")]
    pub medium: Medium,
    /// How much color the medium leaves.
    #[serde(rename = "intensity", with = "crate::serialize::f64_dp3")]
    pub intensity: f64,
    /// How much of the bare paper within the stroke is covered, from `0.0` to `1.0`.
    #[serde(rename = "fill_gaps", with = "crate::serialize::f64_dp3")]
    pub fill_gaps: f64,
    /// Pressing harder covers the bare paper, too.
    #[serde(rename = "press_to_fill")]
    pub press_to_fill: bool,
    /// An optional seed to generate reproducible shapes.
    #[serde(rename = "seed")]
    pub seed: Option<u64>,
    /// Stroke width.
    #[serde(rename = "stroke_width", with = "crate::serialize::f64_dp3")]
    pub stroke_width: f64,
    /// Stroke color. When set to None, the stroke is not drawn.
    #[serde(rename = "stroke_color")]
    pub stroke_color: Option<Color>,
    /// Amount of dots of the texture per 10x10 area.
    #[serde(rename = "density", with = "crate::serialize::f64_dp3")]
    pub density: f64,
    /// Size multiplier of the texture.
    #[serde(rename = "grain", with = "crate::serialize::f64_dp3")]
    pub grain: f64,
    /// How wet a watercolor brush is.
    #[serde(rename = "water", with = "crate::serialize::f64_dp3")]
    pub water: f64,
    /// Take water off the watercolor below instead of painting.
    #[serde(rename = "sponge")]
    pub sponge: bool,
    /// Leave bare paper where the watercolor below is.
    #[serde(rename = "erases")]
    pub erases: bool,
    /// For how many steps the watercolor below dried before this stroke.
    #[serde(rename = "rest")]
    pub rest: u16,
    /// No water evaporates from the watercolor below while this stroke is painted.
    #[serde(rename = "stays_wet")]
    pub stays_wet: bool,
    /// Texture dots distribution type.
    #[serde(rename = "distribution")]
    pub distribution: TexturedDotsDistribution,
    /// Pressure curve.
    #[serde(rename = "pressure_curve")]
    pub pressure_curve: PressureCurve,
    /// Distance between the dots of a halftone.
    #[serde(rename = "dot_spacing", with = "crate::serialize::f64_dp3")]
    pub dot_spacing: f64,
    /// Length of what was erased in front of the stroke, so that the marks along it stay in place.
    #[serde(rename = "start_distance")]
    pub start_distance: f64,
}

impl Default for TexturedOptions {
    fn default() -> Self {
        Self {
            medium: Medium::default(),
            intensity: 1.0,
            fill_gaps: 0.0,
            press_to_fill: false,
            seed: None,
            stroke_width: 6.0,
            density: 5.0,
            grain: 1.0,
            water: 1.0,
            sponge: false,
            erases: false,
            rest: u16::MAX,
            stays_wet: false,
            stroke_color: Some(Color::BLACK),
            distribution: TexturedDotsDistribution::default(),
            pressure_curve: PressureCurve::default(),
            dot_spacing: 4.0,
            start_distance: 0.0,
        }
    }
}

impl TexturedOptions {
    /// Dots dadii default, without width weight.
    pub(super) const DOTS_RADII_DEFAULT: Vector2 = Vector2::new(0.77, 0.21);
    /// Weight factor the stroke width has to the radii of the dots.
    pub(super) const STROKE_WIDTH_RADII_WEIGHT: f64 = 0.1;
    /// Minimum dots density.
    pub const DENSITY_MIN: f64 = 0.1;
    /// Maximum dots density.
    pub const DENSITY_MAX: f64 = 100.0;

    /// Minimum grain size.
    pub const GRAIN_MIN: f64 = 0.5;
    /// Maximum grain size.
    pub const GRAIN_MAX: f64 = 3.0;
    /// The dots radii vary between these factors.
    pub(super) const DOTS_RADII_VARIATION: std::ops::Range<f64> = 0.8..1.25;

    /// Minimum intensity.
    pub const INTENSITY_MIN: f64 = 0.2;
    /// Maximum intensity.
    pub const INTENSITY_MAX: f64 = 2.0;

    pub(super) fn clamped_intensity(&self) -> f64 {
        self.intensity
            .clamp(Self::INTENSITY_MIN, Self::INTENSITY_MAX)
    }

    /// Minimum water.
    pub const WATER_MIN: f64 = 0.4;
    /// Maximum water.
    pub const WATER_MAX: f64 = 2.5;

    pub(super) fn clamped_water(&self) -> f64 {
        self.water.clamp(Self::WATER_MIN, Self::WATER_MAX)
    }

    pub(super) fn clamped_grain(&self) -> f64 {
        self.grain.clamp(Self::GRAIN_MIN, Self::GRAIN_MAX)
    }

    /// Minimum distance between the dots of a halftone.
    pub const DOT_SPACING_MIN: f64 = 1.5;
    /// Maximum distance between the dots of a halftone.
    pub const DOT_SPACING_MAX: f64 = 20.0;

    pub(super) fn clamped_dot_spacing(&self) -> f64 {
        self.dot_spacing
            .clamp(Self::DOT_SPACING_MIN, Self::DOT_SPACING_MAX)
    }

    /// Mean radii of the texture dots.
    pub(super) fn dots_radii(&self) -> Vector2 {
        Self::DOTS_RADII_DEFAULT
            * (1.0 + self.stroke_width.sqrt() * Self::STROKE_WIDTH_RADII_WEIGHT)
            * self.clamped_grain()
    }

    /// How far the texture reaches from the path, dots on the outline stick out of it.
    pub fn bounds_margin(&self) -> f64 {
        self.stroke_width
            .max(self.stroke_width * 0.5 + self.dots_radii().x * Self::DOTS_RADII_VARIATION.end)
    }

    /// Keeps the texture in place on what is left of a stroke after erasing the given first part.
    pub fn skip(&mut self, start: Element, segments: &[Segment]) {
        self.start_distance += painted_length(start, segments, self.stroke_width);
        if self.medium == Medium::Dots {
            for _ in segments {
                self.advance_seed();
            }
        }
    }

    /// Advances the seed.
    pub fn advance_seed(&mut self) {
        self.seed = self.seed.map(crate::utils::seed_advance)
    }
}
