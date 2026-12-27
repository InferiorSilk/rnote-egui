// Imports
use crate::store::chrono_comp::StrokeLayer;
use rand::{RngExt, SeedableRng};
use rnote_compose::builders::PenPathBuilderType;
use rnote_compose::style::PressureCurve;
use rnote_compose::style::smooth::{LineCap, Nib, SmoothOptions};
use rnote_compose::style::textured::{Medium, TexturedOptions};
use rnote_compose::{Color, Style};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(
    Debug,
    Copy,
    Clone,
    Eq,
    PartialEq,
    Ord,
    PartialOrd,
    Hash,
    Serialize,
    Deserialize,
    num_derive::FromPrimitive,
    num_derive::ToPrimitive,
)]
#[serde(rename = "brush_style")]
pub enum BrushStyle {
    #[serde(rename = "marker")]
    Marker = 0,
    #[serde(rename = "solid")]
    Solid,
    #[serde(rename = "textured")]
    Textured,
    #[serde(rename = "calligraphy")]
    Calligraphy,
    #[serde(rename = "fineliner")]
    Fineliner,
    #[serde(rename = "fountain_pen")]
    FountainPen,
    #[serde(rename = "brush_pen")]
    BrushPen,
    #[serde(rename = "pencil")]
    Pencil,
    #[serde(rename = "soft_pencil")]
    SoftPencil,
    #[serde(rename = "colored_pencil")]
    ColoredPencil,
    #[serde(rename = "charcoal")]
    Charcoal,
    #[serde(rename = "chalk")]
    Chalk,
    #[serde(rename = "crayon")]
    Crayon,
    #[serde(rename = "felt")]
    Felt,
    #[serde(rename = "dry_brush")]
    DryBrush,
    #[serde(rename = "watercolor")]
    Watercolor,
    #[serde(rename = "airbrush")]
    Airbrush,
    #[serde(rename = "spray")]
    Spray,
    #[serde(rename = "water")]
    Water,
    #[serde(rename = "sponge")]
    Sponge,
    #[serde(rename = "halftone")]
    Halftone,
    #[serde(rename = "gouache")]
    Gouache,
    #[serde(rename = "grain")]
    Grain,
    #[serde(rename = "dry_ink")]
    DryInk,
    #[serde(rename = "pastel")]
    Pastel,
}

impl BrushStyle {
    /// The brush whose paint is changed by this one, or the brush itself.
    pub fn paint(self) -> Self {
        match self {
            Self::Water | Self::Sponge => Self::Watercolor,
            brush => brush,
        }
    }

    /// Going back and forth over strokes is a normal way to use it.
    pub(crate) fn is_rubbed(self) -> bool {
        matches!(self, Self::Marker | Self::Water | Self::Sponge)
    }

    /// The options the brush has until they are changed.
    pub fn default_style(self) -> Style {
        let ink = |stroke_width, pressure_curve, nib| {
            let mut options = SmoothOptions::default();
            options.stroke_width = stroke_width;
            options.pressure_curve = pressure_curve;
            options.nib = nib;
            options.update_line_cap(LineCap::Rounded);
            Style::Smooth(options)
        };
        let textured = |medium, stroke_width, pressure_curve| {
            Style::Textured(TexturedOptions {
                medium,
                stroke_width,
                pressure_curve,
                press_to_fill: medium.has_gaps(),
                ..Default::default()
            })
        };
        use PressureCurve::{Cbrt, Const, Linear, Pow2, Sqrt};
        match self {
            Self::Marker => Style::Smooth(MarkerOptions::default().0),
            Self::Solid => ink(2., Linear, None),
            Self::Textured => Style::Textured(TexturedOptions::default()),
            Self::Fineliner => ink(2., Const, None),
            Self::FountainPen => ink(
                4.,
                Sqrt,
                Some(Nib {
                    thickness: 0.4,
                    ..Default::default()
                }),
            ),
            Self::Calligraphy => ink(8., Const, Some(Nib::default())),
            Self::BrushPen => ink(16., Pow2, None),
            Self::Pencil => textured(Medium::Pencil, 3., Cbrt),
            Self::SoftPencil => textured(Medium::SoftPencil, 6., Cbrt),
            Self::ColoredPencil => textured(Medium::ColoredPencil, 5., Cbrt),
            Self::Charcoal => textured(Medium::Charcoal, 14., Cbrt),
            Self::Chalk => textured(Medium::Chalk, 12., Cbrt),
            Self::Crayon => textured(Medium::Crayon, 9., Cbrt),
            Self::Felt => textured(Medium::Felt, 6., Cbrt),
            Self::DryBrush => textured(Medium::DryBrush, 18., Sqrt),
            Self::Watercolor => textured(Medium::Watercolor, 22., Sqrt),
            Self::Water => Style::Textured(TexturedOptions {
                medium: Medium::Watercolor,
                stroke_width: 30.,
                water: 2.,
                pressure_curve: Sqrt,
                ..Default::default()
            }),
            Self::Sponge => Style::Textured(TexturedOptions {
                medium: Medium::Watercolor,
                stroke_width: 30.,
                sponge: true,
                pressure_curve: Sqrt,
                ..Default::default()
            }),
            Self::Airbrush => textured(Medium::Airbrush, 30., Cbrt),
            Self::Spray => textured(Medium::Spray, 34., Cbrt),
            Self::Halftone => textured(Medium::Halftone, 40., Cbrt),
            Self::Gouache => textured(Medium::Gouache, 16., Sqrt),
            Self::Grain => textured(Medium::Grain, 44., Cbrt),
            Self::DryInk => textured(Medium::DryInk, 8., Sqrt),
            Self::Pastel => textured(Medium::Pastel, 20., Cbrt),
        }
    }
}

impl Default for BrushStyle {
    fn default() -> Self {
        Self::Solid
    }
}

impl TryFrom<u32> for BrushStyle {
    type Error = anyhow::Error;

    fn try_from(value: u32) -> Result<Self, Self::Error> {
        num_traits::FromPrimitive::from_u32(value).ok_or_else(|| {
            anyhow::anyhow!("BrushStyle try_from::<u32>() for value {} failed", value)
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename = "marker_options")]
pub struct MarkerOptions(SmoothOptions);

impl Default for MarkerOptions {
    fn default() -> Self {
        let mut options = SmoothOptions::default();
        options.pressure_curve = PressureCurve::Const;
        options.stroke_width = 12.0;

        Self(options)
    }
}

impl std::ops::Deref for MarkerOptions {
    type Target = SmoothOptions;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl std::ops::DerefMut for MarkerOptions {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename = "solid_options")]
pub struct SolidOptions(SmoothOptions);

impl Default for SolidOptions {
    fn default() -> Self {
        Self(SmoothOptions::default())
    }
}

impl std::ops::Deref for SolidOptions {
    type Target = SmoothOptions;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl std::ops::DerefMut for SolidOptions {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, rename = "brush_config")]
pub struct BrushConfig {
    #[serde(rename = "builder_type")]
    pub builder_type: PenPathBuilderType,
    #[serde(rename = "style")]
    pub style: BrushStyle,
    #[serde(rename = "marker_options")]
    pub marker_options: MarkerOptions,
    pub marker_opacity: f64,
    #[serde(rename = "solid_options")]
    pub solid_options: SolidOptions,
    #[serde(rename = "textured_options")]
    pub textured_options: TexturedOptions,
    /// The changed options of all other brushes.
    #[serde(rename = "library")]
    library: BTreeMap<BrushStyle, Style>,
    /// Holding the pen still at the end of a stroke turns it into a shape.
    #[serde(rename = "shape_recognition")]
    pub shape_recognition: bool,
    /// Zigzagging over strokes erases them. For all brushes, unless they have separate options.
    #[serde(rename = "scribble_to_erase")]
    pub scribble_to_erase: bool,
    /// The brushes that erase by zigzagging. [None] until one is changed.
    scribbling_brushes: Option<BTreeSet<BrushStyle>>,
    /// Whether every brush has its own quick sizes, size circle and scribble to erase.
    pub separate_options: bool,
    /// Recognized shapes attach to the points of the page background.
    #[serde(rename = "snap_to_grid")]
    pub snap_to_grid: bool,
    /// Whether tapping an area fills it with the brush, instead of drawing.
    #[serde(skip)]
    pub fill: bool,
    /// Suspend evaporation between strokes until the artist releases the wash.
    #[serde(default)]
    pub keep_wet: bool,
    /// Whether the paper also dries while the pen is on it, not only between strokes.
    pub dries_while_painting: bool,
    /// Seconds until a stroke with the default amount of water is dry.
    pub drying_time: f64,
    /// Whether there is a circle of the size of the brush around the pen, if options are shared.
    shows_any_size: bool,
    /// The brushes with a circle of their size around the pen.
    shows_size: BTreeSet<BrushStyle>,
    /// Mark the paper where it is still wet.
    #[serde(default)]
    pub show_water: bool,
}

impl Default for BrushConfig {
    fn default() -> Self {
        Self {
            builder_type: PenPathBuilderType::default(),
            style: BrushStyle::default(),
            marker_options: MarkerOptions::default(),
            marker_opacity: 0.4,
            solid_options: SolidOptions::default(),
            textured_options: TexturedOptions::default(),
            library: BTreeMap::new(),
            shape_recognition: true,
            scribble_to_erase: true,
            scribbling_brushes: None,
            separate_options: true,
            snap_to_grid: true,
            fill: false,
            keep_wet: false,
            show_water: false,
            dries_while_painting: true,
            drying_time: 6.,
            shows_any_size: false,
            shows_size: BTreeSet::from([BrushStyle::Water, BrushStyle::Sponge]),
        }
    }
}

impl BrushConfig {
    pub const STROKE_WIDTH_MIN: f64 = 0.1;
    pub const STROKE_WIDTH_MAX: f64 = 500.0;
    pub const DRYING_TIME_MIN: f64 = 2.;
    pub const DRYING_TIME_MAX: f64 = 600.;

    /// Whether zigzagging with the current brush erases.
    pub fn scribbles_to_erase(&self) -> bool {
        match &self.scribbling_brushes {
            Some(brushes) if self.separate_options => brushes.contains(&self.style),
            _ => self.scribble_to_erase && !self.style.is_rubbed(),
        }
    }

    pub fn set_scribbles_to_erase(&mut self, on: bool) {
        if !self.separate_options {
            self.scribble_to_erase = on;
            return;
        }
        let default = self.scribble_to_erase;
        let brushes = self.scribbling_brushes.get_or_insert_with(|| {
            (0..)
                .map_while(num_traits::FromPrimitive::from_u32)
                .filter(|brush: &BrushStyle| default && !brush.is_rubbed())
                .collect()
        });
        set_member(brushes, self.style, on);
    }

    /// Whether to show the size of the current brush around the pen.
    pub fn shows_size(&self) -> bool {
        if self.separate_options {
            self.shows_size.contains(&self.style)
        } else {
            self.shows_any_size
        }
    }

    pub fn set_shows_size(&mut self, on: bool) {
        if self.separate_options {
            set_member(&mut self.shows_size, self.style, on);
        } else {
            self.shows_any_size = on;
        }
    }

    /// Whether no water evaporates while the pen is on the paper.
    pub(crate) fn stays_wet_while_painting(&self) -> bool {
        self.keep_wet || !self.dries_while_painting
    }

    pub(crate) fn layer_for_current_options(&self) -> StrokeLayer {
        StrokeLayer::UserLayer(0)
    }

    /// A new seed for new shapes
    pub(crate) fn new_style_seeds(&mut self) {
        let seed = Some(rand_pcg::Pcg64::from_rng(&mut rand::rng()).random());
        self.textured_options.seed = seed;
        if let Some(Style::Textured(options)) = self.library.get_mut(&self.style) {
            options.seed = seed;
        }
    }

    /// Switch to the given brush. One that was never used takes over the color of the current brush.
    pub fn select(&mut self, brush: BrushStyle) {
        let color = self.style_for(self.style.paint()).stroke_color();
        let takes_color = self.style != BrushStyle::Marker && !self.library.contains_key(&brush);
        self.style = brush;
        if let Some(color) = color
            && takes_color
            && let Some(style) = self.library_style_mut()
        {
            style.set_stroke_color(color);
        }
    }

    /// The options of the current brush, if it is not one of those with their own field.
    pub fn library_style_mut(&mut self) -> Option<&mut Style> {
        self.library_style_of_mut(self.style)
    }

    pub(super) fn library_style_of_mut(&mut self, brush: BrushStyle) -> Option<&mut Style> {
        match brush {
            BrushStyle::Marker | BrushStyle::Solid | BrushStyle::Textured => None,
            brush => Some(
                self.library
                    .entry(brush)
                    .or_insert_with(|| brush.default_style()),
            ),
        }
    }

    pub fn style_for_current_options(&self) -> Style {
        self.style_for(self.style)
    }

    /// The style strokes of the given brush are drawn with.
    pub fn style_for(&self, brush: BrushStyle) -> Style {
        match brush {
            BrushStyle::Marker => {
                let MarkerOptions(mut options) = self.marker_options.clone();
                if let Some(color) = &mut options.stroke_color {
                    color.a *= self.marker_opacity.clamp(0.01, 1.);
                }

                Style::Smooth(options)
            }
            BrushStyle::Solid => {
                let SolidOptions(mut options) = self.solid_options.clone();
                options.update_line_cap(rnote_compose::style::smooth::LineCap::Rounded);

                Style::Smooth(options)
            }
            BrushStyle::Textured => {
                let options = self.textured_options.clone();

                Style::Textured(options)
            }
            brush => {
                let mut style = self
                    .library
                    .get(&brush)
                    .cloned()
                    .unwrap_or_else(|| brush.default_style());
                if brush == BrushStyle::Water {
                    // Rewet the wash without depositing white on dark paper or transparent exports.
                    style.set_stroke_color(Color::TRANSPARENT);
                }
                style
            }
        }
    }
}

fn set_member(brushes: &mut BTreeSet<BrushStyle>, brush: BrushStyle, on: bool) {
    if on {
        brushes.insert(brush);
    } else {
        brushes.remove(&brush);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn options_belong_to_one_brush_or_to_all() {
        let mut config: BrushConfig =
            serde_json::from_str(r#"{"scribble_to_erase": false}"#).unwrap();
        config.select(BrushStyle::Pencil);
        assert!(!config.scribbles_to_erase() && !config.shows_size());
        config.set_scribbles_to_erase(true);
        config.set_shows_size(true);
        let saved = serde_json::to_string(&config).unwrap();
        let mut config: BrushConfig = serde_json::from_str(&saved).unwrap();
        assert!(config.scribbles_to_erase() && config.shows_size());
        config.select(BrushStyle::Chalk);
        assert!(!config.scribbles_to_erase() && !config.shows_size());

        config.separate_options = false;
        config.set_scribbles_to_erase(true);
        config.set_shows_size(true);
        config.select(BrushStyle::Crayon);
        assert!(config.scribbles_to_erase() && config.shows_size());
        config.separate_options = true;
        assert!(!config.scribbles_to_erase() && !config.shows_size());
    }

    #[test]
    fn textured_brushes_survive_a_restart_and_older_settings_still_load() {
        let mut config = BrushConfig::default();
        config.select(BrushStyle::Halftone);
        let Some(Style::Textured(options)) = config.library_style_mut() else {
            panic!("halftone is textured");
        };
        options.dot_spacing = 7.5;
        let mut saved = serde_json::to_value(&config).unwrap();
        let restored: BrushConfig = serde_json::from_value(saved.clone()).unwrap();
        assert_eq!(serde_json::to_value(&restored).unwrap(), saved);

        let options = saved["textured_options"].as_object_mut().unwrap();
        assert!(options.remove("dot_spacing").is_some());
        assert!(options.remove("start_distance").is_some());
        let older: BrushConfig = serde_json::from_value(saved).unwrap();
        assert_eq!(older.textured_options, config.textured_options);
    }
}
