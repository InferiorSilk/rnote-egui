// Imports
use super::resize::{ImageSizeOption, calculate_resize_ratio};
use super::{Content, Stroke};
use crate::Drawable;
use crate::Image;
use crate::document::Format;
use crate::engine::import::{PdfImportPageSpacing, PdfImportPrefs};
use anyhow::anyhow;
use hayro::{hayro_interpret, hayro_syntax, vello_cpu};
use kurbo::Shape;
use p2d::bounding_volume::Aabb;
use p2d::glamx::DAffine2;
use p2d::math::Vector2;
use rayon::iter::{IntoParallelIterator, ParallelIterator};
use rnote_compose::Transformable;
use rnote_compose::ext::{AabbExt, DAffine2Ext};
use rnote_compose::shapes::Rectangle;
use rnote_compose::shapes::Shapeable;
use serde::{Deserialize, Serialize};
use std::ops::Range;
use std::sync::Arc;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, rename = "bitmapimage")]
pub struct BitmapImage {
    /// The bitmap image.
    ///
    /// The bounds field of the image should not be used to determine the stroke bounds.
    /// Use rectangle.bounds() instead.
    #[serde(rename = "image")]
    pub image: Image,
    #[serde(rename = "rectangle")]
    pub rectangle: Rectangle,
}

impl Default for BitmapImage {
    fn default() -> Self {
        Self {
            image: Image::default(),
            rectangle: Rectangle::default(),
        }
    }
}

impl Content for BitmapImage {
    // Unlike `draw()`, this reads the pixels in place. Copying them costs more than drawing a crop.
    fn gen_image(&self, bounds: Aabb, image_scale: f64) -> anyhow::Result<Image> {
        Image::gen_with_raster(
            |width, height, transform| {
                rnote_render::rasterize_bitmap(
                    &self.image.data,
                    (self.image.pixel_width, self.image.pixel_height),
                    self.rectangle.cuboid.local_aabb().to_kurbo_rect(),
                    transform * self.rectangle.affine.to_kurbo(),
                    width,
                    height,
                )
            },
            bounds,
            image_scale,
        )
    }

    fn update_geometry(&mut self) {}
}

impl Drawable for BitmapImage {
    fn draw(&self, cx: &mut impl piet::RenderContext, _image_scale: f64) -> anyhow::Result<()> {
        let piet_image_format = piet::ImageFormat::from(self.image.memory_format);

        cx.save().map_err(|e| anyhow::anyhow!("{e:?}"))?;
        cx.transform(self.rectangle.affine.to_kurbo());

        let piet_image = cx
            .make_image(
                self.image.pixel_width as usize,
                self.image.pixel_height as usize,
                &self.image.data,
                piet_image_format,
            )
            .map_err(|e| {
                anyhow::anyhow!("Make piet image in BitmapImage draw impl failed, Err: {e:?}")
            })?;
        let dest_rect = self.rectangle.cuboid.local_aabb().to_kurbo_rect();
        cx.draw_image(&piet_image, dest_rect, piet::InterpolationMode::Bilinear);
        cx.restore().map_err(|e| anyhow::anyhow!("{e:?}"))?;

        Ok(())
    }
}

impl Shapeable for BitmapImage {
    fn bounds(&self) -> Aabb {
        self.rectangle.bounds()
    }

    fn hitboxes(&self) -> Vec<Aabb> {
        vec![self.bounds()]
    }

    fn outline_path(&self) -> kurbo::BezPath {
        self.bounds().to_kurbo_rect().to_path(0.25)
    }
}

impl Transformable for BitmapImage {
    fn translate(&mut self, offset: Vector2) {
        self.rectangle.translate(offset);
    }

    fn rotate(&mut self, angle: f64, center: Vector2) {
        self.rectangle.rotate(angle, center);
    }

    fn scale(&mut self, scale: Vector2) {
        self.rectangle.scale(scale);
    }
}

impl BitmapImage {
    /// Largest PDF page, in pixels, rasterized on import.
    pub(crate) const MAX_PDF_PAGE_PIXELS: f64 = (1u64 << 26) as f64;

    pub fn from_image_bytes(
        bytes: &[u8],
        pos: Vector2,
        size_option: ImageSizeOption,
    ) -> Result<Self, anyhow::Error> {
        Ok(Self::from_image(
            Image::try_from_encoded_bytes(bytes)?,
            pos,
            size_option,
        ))
    }

    fn from_image(image: Image, pos: Vector2, size_option: ImageSizeOption) -> Self {
        let initial_size = Vector2::new(image.pixel_width as f64, image.pixel_height as f64);
        let (size, resize_ratio) = match size_option {
            ImageSizeOption::RespectOriginalSize => (initial_size, 1.0f64),
            ImageSizeOption::ImposeSize(given_size) => (given_size, 1.0f64),
            ImageSizeOption::ResizeImage(resize_struct) => (
                initial_size,
                calculate_resize_ratio(resize_struct, initial_size, pos),
            ),
        };
        let mut transform = DAffine2::IDENTITY;
        transform.append_scale_mut(Vector2::splat(resize_ratio));
        transform.append_translation_mut(pos + size * resize_ratio * 0.5);
        let rectangle = Rectangle {
            cuboid: p2d::shape::Cuboid::new(size * 0.5),
            affine: transform,
        };

        Self { image, rectangle }
    }

    pub fn from_pdf_bytes(
        to_be_read: &[u8],
        pdf_import_prefs: PdfImportPrefs,
        insert_pos: Vector2,
        page_range: Option<Range<usize>>,
        format: &Format,
        password: Option<String>,
    ) -> Result<Vec<Self>, anyhow::Error> {
        // TODO: how to avoid this allocation without lifetime issues?
        let data = Arc::new(to_be_read.to_vec());
        let pdf = if let Some(password) = password {
            hayro_syntax::Pdf::new_with_password(data, &password)
                .map_err(|err| anyhow!("Creating Pdf instance failed, Err: {err:?}"))?
        } else {
            hayro_syntax::Pdf::new(data)
                .map_err(|err| anyhow!("Creating Pdf instance failed, Err: {err:?}"))?
        };
        let interpreter_settings = hayro_interpret::InterpreterSettings::default();
        let pages = pdf.pages();
        let page_range = page_range.unwrap_or(0..pages.len());
        let page_width = if pdf_import_prefs.adjust_document {
            format.width()
        } else {
            format.width() * (pdf_import_prefs.page_width_perc / 100.0)
        };

        // Uniform zoom based on the widest page, keeps relative page sizes.
        let selected_pages: Vec<_> = page_range
            .clone()
            .filter_map(|page_i| pages.get(page_i))
            .collect();
        if selected_pages.is_empty() {
            return Ok(vec![]);
        }
        let max_intrinsic_width = selected_pages
            .iter()
            .map(|page| page.render_dimensions().0 as f64)
            .fold(0.0f64, f64::max);
        if max_intrinsic_width <= 0.0 {
            return Err(anyhow!("PDF pages have zero intrinsic width"));
        }
        let page_zoom_fit = page_width / max_intrinsic_width;

        // Stride for OnePerDocumentPage: start each page on a document page boundary.
        let max_rendered_height = selected_pages
            .iter()
            .map(|page| page.render_dimensions().1 as f64 * page_zoom_fit)
            .fold(0.0f64, f64::max);

        let x = insert_pos[0];
        let mut y = insert_pos[1];
        let scale = pdf_import_prefs.bitmap_scalefactor * page_zoom_fit;

        let page_jobs = page_range
            .map(|page_i| {
                let page = pages
                    .get(page_i)
                    .ok_or_else(|| anyhow::anyhow!("no page at index '{page_i}"))?;
                let (intrinsic_width, intrinsic_height) = {
                    let dimensions = page.render_dimensions();
                    (dimensions.0 as f64, dimensions.1 as f64)
                };
                let width = intrinsic_width * page_zoom_fit;
                let height = intrinsic_height * page_zoom_fit;
                let pixels = intrinsic_width * scale * intrinsic_height * scale;
                if !(pixels <= Self::MAX_PDF_PAGE_PIXELS) {
                    return Err(anyhow!(
                        "PDF page {page_i} would render to more than {} pixels",
                        Self::MAX_PDF_PAGE_PIXELS
                    ));
                }

                // Center narrower pages within the import width when adjusting the document.
                let page_x = if pdf_import_prefs.adjust_document {
                    x + (page_width - width) * 0.5
                } else {
                    x
                };
                let pos = Vector2::new(page_x, y);
                let size = Vector2::new(width, height);

                y += match pdf_import_prefs.page_spacing {
                    PdfImportPageSpacing::Continuous => {
                        if pdf_import_prefs.adjust_document {
                            height
                        } else {
                            height + Stroke::IMPORT_OFFSET_DEFAULT[1] * 0.5
                        }
                    }
                    PdfImportPageSpacing::OnePerDocumentPage => {
                        if pdf_import_prefs.adjust_document {
                            max_rendered_height
                        } else {
                            format.height()
                        }
                    }
                };

                Ok((page, pos, size))
            })
            .collect::<anyhow::Result<Vec<_>>>()?;

        // TODO: implement drawing page borders.
        // Possibly with vello-cpu, since it already is a dependency of hayro
        Ok(page_jobs
            .into_par_iter()
            .map_init(hayro::RenderCache::new, |cache, (page, pos, size)| {
                Self::from_pdf_page(page, cache, &interpreter_settings, scale, pos, size)
            })
            .collect())
    }

    /// Renders a page on white at `scale` and places it at `pos`, stretched to `size`.
    pub(super) fn from_pdf_page<'a>(
        page: &'a hayro_syntax::page::Page<'a>,
        cache: &hayro::RenderCache<'a>,
        interpreter_settings: &hayro_interpret::InterpreterSettings,
        scale: f64,
        pos: Vector2,
        size: Vector2,
    ) -> Self {
        let mut pixmap = hayro::render(
            page,
            cache,
            interpreter_settings,
            &hayro::RenderSettings::default(),
            &hayro::PixmapSettings {
                x_scale: scale as f32,
                y_scale: scale as f32,
                bg_color: vello_cpu::color::AlphaColor::WHITE,
            },
        );
        // Blending on white can round the alpha of opaque pixels down.
        for pixel in pixmap.data_mut() {
            pixel.a = 255;
        }
        let pixels = rnote_render::Pixels {
            width: pixmap.width().into(),
            height: pixmap.height().into(),
            data: pixmap.data_as_u8_slice().to_vec(),
        };
        let bounds = Aabb::new(
            Vector2::ZERO,
            Vector2::new(pixels.width as f64, pixels.height as f64),
        );
        Self::from_image(
            Image::from_pixels(pixels, bounds),
            pos,
            ImageSizeOption::ImposeSize(size),
        )
    }
}
