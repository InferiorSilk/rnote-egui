use crate::Engine;
use crate::WidgetFlags;
use crate::document::Layout;
use crate::drawable::Drawable;
use crate::engine::LayerAction;
use crate::fileformats::xoppformat::XoppStrokeType;
use crate::pens::PenStyle;
use crate::pens::pensconfig::brushconfig::BrushStyle;
use crate::pens::pensconfig::eraserconfig::EraserStyle;
use crate::store::StrokeKey;
use crate::store::chrono_comp::StrokeLayer;
use crate::strokes::content::{Content, GeneratedContentImages};
use crate::strokes::{BrushStroke, FillStroke, ShapeStroke, Stroke};
use p2d::bounding_volume::Aabb;
use p2d::math::Vector2;
use rnote_compose::penevent::PenEvent;
use rnote_compose::penpath::Element;
use rnote_compose::shapes::{Rectangle, Shapeable};
use rnote_compose::style::smooth::SmoothOptions;
use rnote_compose::{Color, PenPath, Shape, Style};
use rnote_render::Pixels;
use std::collections::HashSet;
use std::time::Instant;

const RED: Color = Color {
    r: 0.9,
    g: 0.2,
    b: 0.1,
    a: 1.0,
};
const GREEN: Color = Color {
    r: 0.2,
    g: 0.7,
    b: 0.3,
    a: 1.0,
};
const BLUE: Color = Color {
    r: 0.1,
    g: 0.3,
    b: 0.8,
    a: 1.0,
};
const CENTER: Vector2 = Vector2::new(200.0, 200.0);

fn engine() -> Engine {
    let mut engine = Engine::default();
    let _ = engine.camera_set_size(Vector2::new(800.0, 600.0));
    engine.document.config.layout = Layout::Infinite;
    engine.config.write().pens_config.brush_config.fill = true;
    engine
}

fn ink(engine: &mut Engine, points: impl IntoIterator<Item = Vector2>) -> StrokeKey {
    let mut options = SmoothOptions::default();
    options.stroke_width = 3.0;
    options.stroke_color = Some(Color::BLACK);
    let points = points.into_iter().map(|p| Element::new(p, 0.5));
    let path = PenPath::try_from_elements(points).unwrap();
    let stroke = BrushStroke::from_penpath(path, Style::Smooth(options));
    engine
        .store
        .insert_stroke(Stroke::BrushStroke(stroke), None)
}

/// An arc drawn clockwise from the right, a full circle has 360 degrees.
fn arc(engine: &mut Engine, radius: f64, degrees: u32) -> StrokeKey {
    let points = (0..=degrees / 4).map(|i| {
        let (sin, cos) = f64::from(i * 4).to_radians().sin_cos();
        CENTER + Vector2::new(cos, sin) * radius
    });
    ink(engine, points)
}

fn down(x: f64, y: f64) -> PenEvent {
    PenEvent::Down {
        element: Element::new(Vector2::new(x, y), 0.5),
        modifier_keys: HashSet::new(),
    }
}

fn up(x: f64, y: f64) -> PenEvent {
    PenEvent::Up {
        element: Element::new(Vector2::new(x, y), 0.5),
        modifier_keys: HashSet::new(),
    }
}

fn tap(engine: &mut Engine, x: f64, y: f64, color: Color) -> WidgetFlags {
    {
        let brush = &mut engine.config.write().pens_config.brush_config;
        brush.style = BrushStyle::Solid;
        brush.solid_options.stroke_color = Some(color);
    }
    let (_, down_flags) = engine.handle_pen_event(down(x, y), None, Instant::now());
    let (_, up_flags) = engine.handle_pen_event(up(x, y), None, Instant::now());
    down_flags | up_flags
}

fn erase(engine: &mut Engine, style: EraserStyle, way: &[(f64, f64)]) {
    engine.config.write().pens_config.eraser_config.style = style;
    engine.config.write().pens_config.eraser_config.width = 20.0;
    let _ = engine.change_pen_style(PenStyle::Eraser);
    for &(x, y) in way {
        let _ = engine.handle_pen_event(down(x, y), None, Instant::now());
    }
    let (x, y) = way[way.len() - 1];
    let _ = engine.handle_pen_event(up(x, y), None, Instant::now());
}

fn drawn(engine: &Engine) -> Vec<Stroke> {
    let keys = engine.store.stroke_keys_as_rendered();
    keys.iter()
        .filter_map(|key| engine.store.get_stroke_ref(*key).cloned())
        .collect()
}

fn fills(engine: &Engine) -> Vec<FillStroke> {
    drawn(engine)
        .into_iter()
        .filter_map(|stroke| match stroke {
            Stroke::FillStroke(fill) => Some(fill),
            _ => None,
        })
        .collect()
}

#[test]
fn fills_stay_on_the_active_layer() {
    let act = |engine: &mut Engine, action| {
        assert!(engine.can_apply_layer_action(&action), "{action:?}");
        let _ = engine.apply_layer_action(action);
    };
    let mut engine = engine();
    let outline = arc(&mut engine, 80.0, 360);
    let bottom = engine.active_layer().id;
    let name = "top".to_owned();
    act(&mut engine, LayerAction::Add { name });
    let top = engine.active_layer().id;
    let fill_colors = |engine: &Engine| {
        let colors = fills(engine).into_iter().map(|f| f.style.stroke_color());
        colors.collect::<Vec<_>>()
    };

    // What is on the layer below neither closes nor divides an area.
    assert!(tap(&mut engine, 200.0, 200.0, RED).fill_open);
    arc(&mut engine, 80.0, 360);
    act(&mut engine, LayerAction::Select(bottom));
    let across = ink(
        &mut engine,
        (0..=20).map(|i| Vector2::new(100.0 + f64::from(i) * 10.0, 200.0)),
    );
    act(&mut engine, LayerAction::Select(top));
    let _ = tap(&mut engine, 200.0, 180.0, RED);
    assert_eq!(engine.store.layer_keys(top).len(), 2);
    assert_eq!(engine.store.layer_keys(bottom), [outline, across]);
    let size = fills(&engine)[0].bounds().extents();
    assert!((150.0..163.0).contains(&size.x), "{size}");
    assert!((150.0..163.0).contains(&size.y), "{size}");

    // The eraser leaves other layers alone, too.
    act(&mut engine, LayerAction::Select(bottom));
    let way = [(160.0, 200.0), (240.0, 200.0)];
    for style in [
        EraserStyle::SplitCollidingStrokes,
        EraserStyle::TrashCollidingStrokes,
    ] {
        let area = fills(&engine)[0].rings().to_vec();
        erase(&mut engine, style, &way);
        assert_eq!(fills(&engine)[0].rings(), area);
        let _ = engine.change_pen_style(PenStyle::Brush);
    }

    // Beside a hidden fill the area is free, and the outline is above the new fill.
    act(&mut engine, LayerAction::SetVisible(top, false));
    let _ = tap(&mut engine, 200.0, 200.0, BLUE);
    assert_eq!(fill_colors(&engine), [Some(BLUE)]);
    assert_eq!(engine.store.layer_keys(bottom)[1], outline);

    act(&mut engine, LayerAction::SetLocked(bottom, true));
    assert!(tap(&mut engine, 200.0, 200.0, RED).layer_closed);
    assert_eq!(fill_colors(&engine), [Some(BLUE)]);

    // A hidden outline does not close an area.
    act(&mut engine, LayerAction::SetVisible(top, true));
    act(&mut engine, LayerAction::Select(top));
    act(&mut engine, LayerAction::Remove(top));
    let name = "empty".to_owned();
    act(&mut engine, LayerAction::Add { name });
    act(&mut engine, LayerAction::SetVisible(bottom, false));
    assert!(tap(&mut engine, 200.0, 200.0, RED).fill_open);
}

#[test]
fn colors_are_picked_from_the_ink_on_top_unless_it_mixes() {
    let mut engine = engine();
    arc(&mut engine, 80.0, 360);
    let _ = tap(&mut engine, 200.0, 200.0, RED);
    let color_at = |engine: &Engine, x| engine.ink_color_at(Vector2::new(x, 200.0));
    assert_eq!(color_at(&engine, 200.0), Some(RED));
    assert_eq!(color_at(&engine, 280.0), Some(Color::BLACK));
    assert_eq!(color_at(&engine, 320.0), None);

    let name = "wash".to_owned();
    let _ = engine.apply_layer_action(LayerAction::Add { name });
    let mut wash = BrushStyle::Watercolor.default_style();
    wash.set_stroke_color(BLUE);
    let points = (0..20).map(|i| Element::new(Vector2::new(190.0 + f64::from(i), 200.0), 0.5));
    let stroke = BrushStroke::from_penpath(PenPath::try_from_elements(points).unwrap(), wash);
    engine
        .store
        .insert_stroke(Stroke::BrushStroke(stroke), None);
    assert_eq!(color_at(&engine, 200.0), None);
    assert_eq!(color_at(&engine, 280.0), Some(Color::BLACK));
    let _ = engine.apply_layer_action(LayerAction::SetVisible(engine.active_layer().id, false));
    assert_eq!(color_at(&engine, 200.0), Some(RED));
}

#[test]
fn a_fill_from_another_person_is_put_below_the_outline_on_its_layer() {
    let mut sender = engine();
    arc(&mut sender, 80.0, 360);
    let _ = tap(&mut sender, 200.0, 200.0, RED);
    let fill = drawn(&sender).remove(0);

    let mut peer = engine();
    let name = "top".to_owned();
    let _ = peer.apply_layer_action(LayerAction::Add { name });
    let top = peer.active_layer().id;
    let outline = arc(&mut peer, 80.0, 360);
    let key = peer.collab_insert_stroke(fill, None);
    peer.collab_place_stroke(key, StrokeLayer::UserLayer(0), top);
    assert_eq!(peer.store.layer_keys(top), [key, outline]);
}

/// What the strokes look like on the canvas.
fn picture(engine: &Engine, bounds: Aabb, scale: f64) -> Pixels {
    let size = bounds.extents() * scale;
    let transform =
        kurbo::Affine::scale(scale) * kurbo::Affine::translate((-bounds.mins.x, -bounds.mins.y));
    rnote_render::render_raster(size.x as u32, size.y as u32, transform, |cx| {
        for stroke in drawn(engine) {
            let images = match stroke.gen_images(bounds, scale)? {
                GeneratedContentImages::Partial { images, .. }
                | GeneratedContentImages::Full(images) => images,
            };
            for image in images {
                image.draw(cx, scale)?;
            }
        }
        Ok(())
    })
    .unwrap()
}

fn around(radius: f64) -> Aabb {
    Aabb::new(CENTER - radius, CENTER + radius)
}

/// The color at a position in a picture of [around] the radius.
fn at(picture: &Pixels, radius: f64, offset: Vector2) -> [u8; 4] {
    let pixel = (offset + radius) * f64::from(picture.width) / (2.0 * radius);
    let i = 4 * (pixel.y as usize * picture.width as usize + pixel.x as usize);
    picture.data[i..i + 4].try_into().unwrap()
}

#[test]
fn a_filled_outline_has_no_seam_at_any_zoom() {
    for zoom in [0.5, 1.0, 4.0] {
        let mut engine = engine();
        arc(&mut engine, 80.0, 360);
        let _ = tap(&mut engine, 200.0, 200.0, Color::BLACK);
        let picture = picture(&engine, around(100.0), zoom);
        let pixels = picture.data.as_chunks::<4>().0;
        for (i, pixel) in pixels.iter().enumerate() {
            let pos = Vector2::new(
                (i % picture.width as usize) as f64 + 0.5,
                (i / picture.width as usize) as f64 + 0.5,
            ) / zoom;
            let distance = pos.distance(Vector2::splat(100.0));
            if distance < 80.5 - 1.0 / zoom {
                assert!(pixel[3] >= 245, "{pos} at zoom {zoom}: {pixel:?}");
            } else if distance > 83.0 + 1.0 / zoom {
                assert_eq!(pixel[3], 0, "{pos} at zoom {zoom}");
            }
        }
    }
}

#[test]
fn fills_go_below_their_outline_and_keep_holes() {
    let mut engine = engine();
    arc(&mut engine, 80.0, 360);
    arc(&mut engine, 30.0, 360);
    let _ = tap(&mut engine, 200.0, 255.0, RED);
    assert!(matches!(
        drawn(&engine).as_slice(),
        [Stroke::FillStroke(fill), _, _] if fill.rings().len() == 2
    ));
    let picture = picture(&engine, around(100.0), 1.0);
    let at = |x: f64, y: f64| at(&picture, 100.0, Vector2::new(x, y));
    assert_eq!(at(0.0, 0.0)[3], 0);
    let outline = at(56.5, 56.5);
    assert!(outline[0] < 60 && outline[3] > 200, "{outline:?}");
    assert!(at(55.0, 0.0)[0] > 100);
}

#[test]
fn small_gaps_are_closed_and_large_ones_refused() {
    let mut engine = engine();
    // A gap of 7 pixels between the ends of the line
    arc(&mut engine, 80.0, 352);
    let _ = tap(&mut engine, 200.0, 200.0, RED);
    let area: f64 = fills(&engine)[0].bounds().extents().element_product();
    assert!((area.sqrt() - 160.0).abs() < 4.0, "{area}");

    let mut engine = self::engine();
    arc(&mut engine, 80.0, 330);
    let widget_flags = tap(&mut engine, 200.0, 200.0, RED);
    assert!(widget_flags.fill_open && !widget_flags.store_modified);
    assert_eq!(drawn(&engine).len(), 1);
}

#[test]
fn gaps_are_also_closed_within_a_larger_area() {
    let mut engine = engine();
    arc(&mut engine, 150.0, 360);
    arc(&mut engine, 80.0, 352);
    let _ = tap(&mut engine, 200.0, 200.0, RED);
    let _ = tap(&mut engine, 200.0, 320.0, GREEN);
    let widths: Vec<_> = fills(&engine)
        .iter()
        .map(|f| f.bounds().extents().x)
        .collect();
    assert!((widths[0] - 300.0).abs() < 4.0, "{widths:?}");
    assert!((widths[1] - 160.0).abs() < 4.0, "{widths:?}");

    let mut engine = self::engine();
    arc(&mut engine, 150.0, 360);
    let _ = tap(&mut engine, 200.0, 200.0, RED);
    arc(&mut engine, 80.0, 352);
    let _ = tap(&mut engine, 200.0, 200.0, GREEN);
    let colors: Vec<_> = fills(&engine)
        .iter()
        .filter_map(|f| f.style.stroke_color())
        .collect();
    assert_eq!(colors, [RED, GREEN]);
}

#[test]
fn tapping_the_outline_fills_what_it_encloses() {
    let mut engine = engine();
    arc(&mut engine, 80.0, 360);
    let _ = tap(&mut engine, 280.5, 200.0, RED);
    assert_eq!(fills(&engine).len(), 1);
}

#[test]
fn an_area_that_is_partly_off_screen_is_filled() {
    let mut engine = engine();
    arc(&mut engine, 80.0, 360);
    let _ = engine.camera_set_offset(Vector2::new(200.0, 200.0));
    let _ = tap(&mut engine, 210.0, 210.0, RED);
    let extents = fills(&engine)[0].bounds().extents();
    assert!((extents - 160.0).abs().max_element() < 5.0, "{extents}");
}

#[test]
fn a_fill_is_recolored_unless_a_new_outline_divides_it() {
    let mut engine = engine();
    arc(&mut engine, 80.0, 360);
    let _ = tap(&mut engine, 200.0, 200.0, RED);
    let _ = tap(&mut engine, 200.0, 200.0, BLUE);
    assert_eq!(fills(&engine).len(), 1);
    assert_eq!(fills(&engine)[0].style.stroke_color(), Some(BLUE));
    let again = tap(&mut engine, 200.0, 200.0, BLUE);
    assert!(!again.store_modified);
    let _ = engine.undo(Instant::now());
    assert_eq!(fills(&engine)[0].style.stroke_color(), Some(RED));

    arc(&mut engine, 30.0, 360);
    let _ = tap(&mut engine, 200.0, 200.0, GREEN);
    assert!(matches!(
        drawn(&engine).as_slice(),
        [
            Stroke::FillStroke(_),
            Stroke::BrushStroke(_),
            Stroke::FillStroke(_),
            Stroke::BrushStroke(_)
        ]
    ));
}

#[test]
fn shapes_with_a_fill_color_change_it_and_others_get_a_fill() {
    let mut engine = engine();
    let bounds = Aabb::new(CENTER - 50.0, CENTER + 50.0);
    let mut options = SmoothOptions::default();
    options.stroke_color = Some(Color::BLACK);
    for fill_color in [Some(RED), None] {
        options.fill_color = fill_color;
        let shape = Shape::Rectangle(Rectangle::from_p2d_aabb(bounds));
        let stroke = ShapeStroke::new(shape, Style::Smooth(options.clone()));
        let key = engine
            .store
            .insert_stroke(Stroke::ShapeStroke(stroke), None);
        let _ = tap(&mut engine, 200.0, 200.0, BLUE);
        let has_fill = fill_color.is_some();
        assert_eq!(fills(&engine).len(), usize::from(!has_fill));
        let stroke = engine.store.get_stroke_ref(key).unwrap();
        let Stroke::ShapeStroke(shape) = stroke else {
            panic!("{stroke:?}");
        };
        assert_eq!(shape.style.fill_color(), has_fill.then_some(BLUE));
        engine.store.set_trashed(key, true);
    }
}

#[test]
fn selection_respects_an_erased_hole_after_moving_saving_and_exporting() {
    use crate::document::paper::Paper;
    use crate::engine::EngineSnapshot;
    use futures::executor::block_on;

    let mut engine = engine();
    engine.document.config.background.paper = Paper::Recycled;
    arc(&mut engine, 160.0, 360);
    let _ = tap(&mut engine, 200.0, 200.0, RED);
    erase(
        &mut engine,
        EraserStyle::SplitCollidingStrokes,
        &[(200.0, 200.0)],
    );
    let viewport = around(200.0);
    let key = engine
        .store
        .stroke_hitboxes_contain_coord(viewport, CENTER + Vector2::X * 50.0)[0];
    let offset = Vector2::new(8.0, 7.0);
    engine.store.translate_strokes(&[key], offset);
    let bytes = block_on(engine.save_as_rnote_bytes("hole.rnote".into()))
        .unwrap()
        .unwrap();
    let mut loaded = Engine::default();
    let _ = loaded.load_snapshot(block_on(EngineSnapshot::load_from_rnote_bytes(bytes)).unwrap());
    assert_eq!(loaded.document.config.background.paper, Paper::Recycled);

    let center = CENTER + offset;
    for doc in [&mut engine, &mut loaded] {
        let store = &mut doc.store;
        // A 10-unit radius hole spans just two rows of cached hitboxes.
        let inside = center + Vector2::X * 9.0;
        assert!(
            store
                .stroke_hitboxes_contain_coord(viewport, inside)
                .is_empty()
        );
        let keys = store.stroke_hitboxes_contain_coord(viewport, center + Vector2::Y * 11.0);
        assert_eq!(keys.len(), 1);
        let path = |p| [Element::new(center, 0.5), Element::new(p, 0.5)];
        assert!(
            store
                .strokes_hitboxes_intersect_path(&path(inside), viewport)
                .is_empty()
        );
        assert_eq!(
            store.strokes_hitboxes_intersect_path(&path(center + Vector2::X * 12.0), viewport),
            keys
        );
        // A close-fitting lasso excludes the corners of the bounding box.
        let lasso = |radius: f64| {
            (0..64)
                .map(|i| {
                    let angle = std::f64::consts::TAU * f64::from(i) / 64.0;
                    Element::new(center + Vector2::from_angle(angle) * radius, 0.5)
                })
                .collect::<Vec<_>>()
        };
        assert!(
            store
                .strokes_hitboxes_contained_in_path_polygon(&lasso(164.0), viewport)
                .contains(&keys[0])
        );
        assert!(
            !store
                .strokes_hitboxes_contained_in_path_polygon(&lasso(155.0), viewport)
                .contains(&keys[0])
        );

        use crate::engine::export::{SelectionExportFormat, SelectionExportPrefs};
        store.set_selected_keys(&keys, true);
        let prefs = SelectionExportPrefs {
            with_background: false,
            export_format: SelectionExportFormat::Png,
            bitmap_scalefactor: 2.0,
            margin: 0.0,
            ..Default::default()
        };
        let png = block_on(doc.export_selection(Some(prefs)))
            .unwrap()
            .unwrap()
            .unwrap();
        let image = image::load_from_memory(&png).unwrap().to_rgba8();
        let (x, y) = (image.width() / 2, image.height() / 2);
        assert_eq!(image.get_pixel(x, y)[3], 0);
        assert_eq!(image.get_pixel(x + 30, y)[3], 255);
    }
}

#[test]
fn fills_are_exported() {
    for brush in [BrushStyle::Solid, BrushStyle::Crayon] {
        let mut engine = engine();
        arc(&mut engine, 80.0, 360);
        let _ = tap(&mut engine, 200.0, 200.0, RED);
        let style = engine
            .config
            .read()
            .pens_config
            .brush_config
            .style_for(brush);
        let fill = FillStroke::new(fills(&engine)[0].rings().to_vec(), style);
        assert!(fill.gen_svg().unwrap().svg_data.contains('<'));
        let xopp = Stroke::FillStroke(fill).into_xopp(96.0);
        assert!(matches!(xopp, Some(XoppStrokeType::XoppImage(_))));
    }
}

#[test]
fn erasing_cuts_a_clean_hole_and_can_be_undone() {
    let mut engine = engine();
    arc(&mut engine, 80.0, 360);
    let _ = tap(&mut engine, 200.0, 200.0, RED);
    let before = picture(&engine, around(100.0), 1.0);
    let way: Vec<_> = (0..20)
        .map(|i| (160.0 + 4.0 * f64::from(i), 200.0 + f64::from(i % 3)))
        .collect();
    erase(&mut engine, EraserStyle::SplitCollidingStrokes, &way);

    let after = picture(&engine, around(100.0), 1.0);
    let changed: Vec<Vector2> = (0..200 * 200)
        .filter(|i| before.data[4 * i..4 * i + 4] != after.data[4 * i..4 * i + 4])
        .map(|i| Vector2::new((i % 200) as f64 + 0.5, (i / 200) as f64 + 0.5))
        .collect();
    let line =
        |p: &Vector2| p.distance(p.clamp(Vector2::new(60.0, 100.0), Vector2::new(136.0, 102.0)));
    assert!(changed.iter().all(|p| line(p) <= 11.0));
    for x in 60..136 {
        let offset = Vector2::new(f64::from(x) - 100.0, 1.0);
        assert_eq!(at(&after, 100.0, offset), [0; 4], "{x}");
    }

    let _ = engine.undo(Instant::now());
    assert!(picture(&engine, around(100.0), 1.0) == before);
    let _ = engine.redo(Instant::now());
    assert!(picture(&engine, around(100.0), 1.0) == after);

    // The hole is an area of its own.
    let _ = engine.change_pen_style(PenStyle::Brush);
    let _ = tap(&mut engine, 200.0, 201.0, BLUE);
    assert_eq!(fills(&engine).len(), 2);
}

#[test]
fn erasing_all_of_a_fill_leaves_nothing() {
    let mut engine = engine();
    arc(&mut engine, 40.0, 360);
    let _ = tap(&mut engine, 200.0, 200.0, RED);
    let way: Vec<_> = (0..12)
        .flat_map(|row| {
            let y = 145.0 + 10.0 * f64::from(row);
            [(140.0, y), (260.0, y)]
        })
        .collect();
    erase(&mut engine, EraserStyle::SplitCollidingStrokes, &way);
    assert!(fills(&engine).is_empty());
}

#[test]
fn whole_erasing_removes_a_fill_only_where_it_is_filled() {
    let mut engine = engine();
    arc(&mut engine, 80.0, 360);
    arc(&mut engine, 40.0, 360);
    let _ = tap(&mut engine, 200.0, 260.0, RED);
    let style = EraserStyle::TrashCollidingStrokes;
    erase(&mut engine, style, &[(200.0, 200.0)]);
    assert_eq!(fills(&engine).len(), 1);
    erase(&mut engine, style, &[(200.0, 260.0)]);
    assert!(fills(&engine).is_empty());
    let _ = engine.undo(Instant::now());
    assert_eq!(fills(&engine).len(), 1);
}

#[test]
fn fills_survive_saving_and_are_checked_when_they_come_from_peers() {
    let mut engine = engine();
    arc(&mut engine, 80.0, 360);
    let _ = tap(&mut engine, 200.0, 200.0, RED);
    let json = serde_json::to_vec(&engine.take_snapshot()).unwrap();
    let mut loaded = Engine::default();
    let _ = loaded.load_snapshot(serde_json::from_slice(&json).unwrap());
    let fills = [&engine, &loaded].map(|engine| fills(engine).remove(0));
    let points = fills.each_ref().map(|fill| fill.rings().concat());
    let mut pairs = points[0].iter().zip(&points[1]);
    // Positions are rounded in files.
    assert!(pairs.all(|(a, b)| a.distance(*b) < 0.001));
    assert_eq!(points[0].len(), points[1].len());
    assert_eq!(fills[0].style.stroke_color(), fills[1].style.stroke_color());
    assert_eq!(fills[0].hitboxes().len(), fills[1].hitboxes().len());

    let mut value = serde_json::to_value(&drawn(&engine)[0]).unwrap();
    let parse = |value: &serde_json::Value| {
        Stroke::from_remote_payload(&serde_json::to_vec(value).unwrap())
    };
    let stroke = parse(&value).unwrap();
    // Peers only learn the order in which strokes arrive.
    let mut peer = self::engine();
    arc(&mut peer, 80.0, 360);
    peer.collab_insert_stroke(stroke, None);
    assert!(matches!(drawn(&peer)[0], Stroke::FillStroke(_)));

    value["fillstroke"]["rings"] = serde_json::json!([[[0.0, 0.0], [1.0, 0.0]]]);
    assert!(parse(&value).is_err());
    let ring = vec![[1.0, 2.0]; FillStroke::POINTS_MAX + 1];
    value["fillstroke"]["rings"] = serde_json::json!([ring]);
    assert!(parse(&value).is_err());
}

#[test]
fn fast_erase_cuts_the_fill_and_thick_ink_flush_even_after_reload() {
    let mut engine = engine();
    let points = (0..=120).map(|i| {
        let (sin, cos) = (f64::from(i) * 3.).to_radians().sin_cos();
        Element::new(CENTER + Vector2::new(cos, sin) * 70., 1.)
    });
    let path = PenPath::try_from_elements(points).unwrap();
    let style = SmoothOptions {
        stroke_width: 16.,
        pressure_curve: rnote_compose::style::PressureCurve::Const,
        ..Default::default()
    };
    let pen = BrushStroke::from_penpath(path, Style::Smooth(style));
    engine.store.insert_stroke(Stroke::BrushStroke(pen), None);
    let _ = tap(&mut engine, 200., 200., Color::BLACK);
    let before = picture(&engine, around(100.), 2.);
    capture("solid-before", &before);
    // The device sends no events on either edge of the circle.
    erase(
        &mut engine,
        EraserStyle::SplitCollidingStrokes,
        &[(105., 200.), (295., 200.)],
    );
    let saved = serde_json::to_vec(&engine.take_snapshot()).unwrap();
    let mut loaded = self::engine();
    let _ = loaded.load_snapshot(serde_json::from_slice(&saved).unwrap());
    for doc in [&engine, &loaded] {
        let result = picture(doc, around(100.), 2.);
        capture("solid-after", &result);
        assert!(fills(doc).iter().any(|f| f.is_ink));
        for x in -74..=74 {
            for y in [-9., 0., 8.] {
                let p = Vector2::new(f64::from(x), y);
                assert_eq!(at(&result, 100., p), [0; 4], "{p:?}");
            }
            for y in [-12., 11.] {
                let p = Vector2::new(f64::from(x), y);
                assert!(at(&result, 100., p)[3] > 245, "{p:?}");
            }
        }
    }
    let _ = engine.undo(Instant::now());
    assert!(picture(&engine, around(100.), 2.) == before);
}

#[test]
fn native_shape_cut_preserves_the_two_colors_and_the_hole() {
    let mut engine = engine();
    let style = SmoothOptions {
        fill_color: Some(RED),
        stroke_color: Some(BLUE),
        stroke_width: 10.,
        ..Default::default()
    };
    let shape = Shape::Rectangle(Rectangle::from_p2d_aabb(around(50.)));
    let stroke = ShapeStroke::new(shape, Style::Smooth(style));
    engine
        .store
        .insert_stroke(Stroke::ShapeStroke(stroke), None);
    let before = picture(&engine, around(80.), 2.);
    erase(
        &mut engine,
        EraserStyle::SplitCollidingStrokes,
        &[(200., 200.), (270., 200.)],
    );
    let result = picture(&engine, around(80.), 2.);
    for x in [0., 45., 50., 54.] {
        assert_eq!(at(&result, 80., Vector2::new(x, 0.)), [0; 4]);
        let p = Vector2::new(x, 15.);
        assert_eq!(at(&result, 80., p), at(&before, 80., p));
    }
}

fn capture(name: &str, pixels: &Pixels) {
    if let Some(dir) = std::env::var_os("RNOTE_ERASER_SNAPSHOTS") {
        let path = std::path::PathBuf::from(dir).join(format!("{name}.png"));
        let rgb: Vec<u8> = pixels
            .data
            .chunks_exact(4)
            .flat_map(|p| {
                let paper = 255 - p[3];
                [p[0], p[1], p[2]].map(|c| c.saturating_add(paper))
            })
            .collect();
        image::save_buffer(
            path,
            &rgb,
            pixels.width,
            pixels.height,
            image::ColorType::Rgb8,
        )
        .unwrap();
    }
}

#[test]
fn fast_erase_keeps_the_texture_of_the_contour_after_reload() {
    use rnote_compose::style::textured::{Medium, TexturedOptions};
    for medium in [Medium::Crayon, Medium::Halftone, Medium::Gouache] {
        let mut engine = engine();
        let points = (0..=120).map(|i| {
            let (sin, cos) = (f64::from(i) * 3.).to_radians().sin_cos();
            let pos = CENTER + Vector2::new(cos, sin) * 70.;
            Element::new((pos * 1000.).round() / 1000., 1.)
        });
        let path = PenPath::try_from_elements(points).unwrap();
        let style = Style::Textured(TexturedOptions {
            medium,
            stroke_width: 16.,
            pressure_curve: rnote_compose::style::PressureCurve::Const,
            stroke_color: Some(BLUE),
            ..Default::default()
        });
        let pen = BrushStroke::from_penpath(path, style.clone());
        engine.store.insert_stroke(Stroke::BrushStroke(pen), None);
        let _ = tap(&mut engine, 200., 200., BLUE);
        let fill = engine.store.stroke_keys_as_rendered()[0];
        let Stroke::FillStroke(area) = engine.store.get_stroke_mut(fill).unwrap() else {
            panic!()
        };
        area.style = style;
        let before = picture(&engine, around(100.), 3.);
        capture(&format!("{medium:?}-before"), &before);
        // At the identity transform used by SVG
        let export = |engine: &Engine| {
            let transform = kurbo::Affine::translate((-100., -100.));
            rnote_render::render_raster(200, 200, transform, |cx| {
                for stroke in drawn(engine) {
                    stroke.draw(cx, 1.)?;
                }
                Ok(())
            })
            .unwrap()
        };
        let export_before = export(&engine);
        erase(
            &mut engine,
            EraserStyle::SplitCollidingStrokes,
            &[(105., 219.), (295., 181.)],
        );
        use crate::engine::EngineSnapshot;
        use futures::executor::block_on;
        let saved = block_on(engine.save_as_rnote_bytes("cut.rnote".into()))
            .unwrap()
            .unwrap();
        let mut loaded = self::engine();
        let _ =
            loaded.load_snapshot(block_on(EngineSnapshot::load_from_rnote_bytes(saved)).unwrap());
        let result = picture(&loaded, around(100.), 3.);
        capture(&format!("{medium:?}-after"), &result);
        assert!(fills(&loaded).iter().any(|f| f.texture_path.is_some()));
        // Clipped ink must keep the texture of the whole stroke in exports, too.
        let export_after = export(&loaded);
        for x in -12..=12 {
            let p = Vector2::new(f64::from(x), -70.);
            assert_eq!(
                at(&export_after, 100., p),
                at(&export_before, 100., p),
                "{medium:?} {p:?}"
            );
        }
        let keys = loaded.store.stroke_keys_as_rendered();
        let exported = loaded
            .store
            .fetch_stroke_content(&keys)
            .with_bounds(around(100.))
            .gen_image_on_paper(false, false, false, 0., 2.)
            .unwrap()
            .unwrap();
        assert_eq!(exported.pixel_width, 400);
        capture(
            &format!("{medium:?}-export"),
            &Pixels {
                width: exported.pixel_width,
                height: exported.pixel_height,
                data: exported.data.to_vec(),
            },
        );
        for x in 50..350 {
            let y = 200 - ((x as i32 - 200) / 5);
            assert_eq!(exported.data[(y as usize * 400 + x) * 4 + 3], 0);
        }
        let ink = drawn(&loaded)
            .into_iter()
            .find(|s| matches!(s, Stroke::FillStroke(f) if f.is_ink))
            .unwrap();
        let mut value = serde_json::to_value(&ink).unwrap();
        assert!(Stroke::from_remote_payload(&serde_json::to_vec(&value).unwrap()).is_ok());
        value["fillstroke"]["is_ink"] = serde_json::json!(false);
        assert!(Stroke::from_remote_payload(&serde_json::to_vec(&value).unwrap()).is_err());
        for x in -79..=79 {
            let x = f64::from(x);
            for y in [-7., 0., 7.] {
                let p = Vector2::new(x, y - x * 0.2);
                assert_eq!(at(&result, 100., p), [0; 4], "{medium:?} {p:?}");
            }
        }
        for y in [-72., -70., -68., 68., 70., 72.] {
            for x in -10..=10 {
                let p = Vector2::new(f64::from(x), y);
                assert_eq!(
                    at(&result, 100., p),
                    at(&before, 100., p),
                    "{medium:?} {p:?}"
                );
            }
        }
    }
}
