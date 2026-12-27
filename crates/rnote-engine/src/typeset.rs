//! Typesetting of LaTeX formulas with the XCharter Math font.

use anyhow::{Context, anyhow};
use formel::host::MathFont;
use formel::shaper::Shaper;
use formel::standalone::StyleOptions;
use formel::svg_renderer::{self, A11y, Flags};
use formel::{mathmlparser, standalone};
use math_core::{LatexToMathML, MathCoreConfig, MathDisplay};
use rnote_compose::Color;
use serde::{Deserialize, Serialize};

const FONT: &[u8] = include_bytes!("../data/fonts/XCharter-Math.otf");
/// How the SVG renderer writes its only paint, which it does not let callers choose.
const DEFAULT_PAINT: &str = "\"black\"";

/// Room around tables, as the delimiters may be a bit shorter than what is between them.
const TABLE_PADDING: &str =
    r#"<mpadded width="+0.3em" lspace="0.15em" height="+0.3em" depth="+0.3em">"#;

/// What a typeset formula was made from, which allows changing it later.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename = "formula")]
pub struct Formula {
    /// The LaTeX source.
    #[serde(rename = "latex")]
    pub latex: String,
    /// The color of all glyphs.
    #[serde(rename = "color")]
    pub color: Color,
}

/// Typesets a display formula into an SVG document, sized in px.
pub fn latex_to_svg(latex: &str, font_size: f64, color: Color) -> anyhow::Result<String> {
    let converter = LatexToMathML::new(MathCoreConfig::default(), Vec::new())
        .map_err(|e| anyhow!("setting up the LaTeX converter failed, Err: {e:?}"))?;
    let mathml = converter
        .convert_with_local_state(latex, MathDisplay::Block)
        .map_err(|e| anyhow!("invalid LaTeX, Err: {e:?}"))?
        .mathml
        .replace("<mtable", &format!("{TABLE_PADDING}<mtable"))
        .replace("</mtable>", "</mtable></mpadded>");
    let document = mathmlparser::parse(mathml.as_bytes())
        .map_err(|e| anyhow!("reading the formula failed, Err: {e:?}"))?;
    let font = Shaper::from_static(FONT, 0).context("the math font is unusable")?;
    let font_size = font_size as f32;
    let typeset = standalone::layout(
        &document,
        &font,
        StyleOptions {
            font_size,
            ..Default::default()
        },
    );
    let svg = svg_renderer::render_to_string_with(
        &document,
        &typeset.layouts,
        &font,
        font.units_per_em() as f32,
        Flags {
            margin: svg_renderer::DEFAULT_MARGIN_EM * font_size,
            text_layer: false,
            ..Default::default()
        },
        A11y::NONE,
    );
    Ok(svg.replace(DEFAULT_PAINT, &format!("\"{}\"", color.to_css_color_attr())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formulas_are_drawn_as_paths_in_the_given_color() {
        let svg =
            latex_to_svg(r"\frac{1}{\sqrt{x}}", 32.0, Color::new(1.0, 0.0, 0.0, 1.0)).unwrap();
        let tree = usvg::Tree::from_str(&svg, &usvg::Options::default()).unwrap();

        assert!(tree.size().height() > 32.0);
        assert!(svg.contains("<path") && !svg.contains(DEFAULT_PAINT));
        assert!(svg.contains("rgba(255,000,000,1.000)"));
    }

    #[test]
    fn brackets_are_as_tall_as_their_matrix() {
        fn bounds(group: &usvg::Group, all: &mut Vec<usvg::Rect>) {
            for node in group.children() {
                match node {
                    usvg::Node::Group(group) => bounds(group, all),
                    node => all.push(node.abs_bounding_box()),
                }
            }
        }
        let latex = r"\begin{bmatrix}3&3&9\\4&1&5\\1&0&2\end{bmatrix}";
        let svg = latex_to_svg(latex, 32.0, Color::BLACK).unwrap();
        let tree = usvg::Tree::from_str(&svg, &usvg::Options::default()).unwrap();
        let mut glyphs = vec![];
        bounds(tree.root(), &mut glyphs);
        glyphs.sort_by(|a, b| a.left().total_cmp(&b.left()));

        let [bracket, digits @ .., _] = &glyphs[..] else {
            panic!("nothing was drawn");
        };
        assert!(digits.len() >= 9);
        for digit in digits {
            assert!(bracket.top() < digit.top() && digit.bottom() < bracket.bottom());
        }
    }

    #[test]
    fn invalid_latex_is_reported() {
        assert!(latex_to_svg(r"\frac{1}{", 32.0, Color::BLACK).is_err());
    }
}
