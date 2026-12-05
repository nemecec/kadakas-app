//! Tests of `shape_hit` for the kinds of shape that the first tests do not reach.

use glam::{DVec2, DVec3};
use kadakas_core::command::{Command, Editor};
use kadakas_core::curve;
use kadakas_core::massing::Massing;
use kadakas_core::mesh3d::Mesh3d;
use kadakas_core::model::{Attributes, ObjectId, Shape};
use kadakas_core::solid3d::{Extrude, Sweep};
use kadakas_core::surface::Edit;
use kadakas_core::underlay::{PngData, Underlay};

use crate::hit::*;

fn v(x: f64, y: f64) -> DVec2 {
    DVec2::new(x, y)
}

fn square(lo: f64, hi: f64) -> Vec<DVec2> {
    vec![v(lo, lo), v(hi, lo), v(hi, hi), v(lo, hi)]
}

#[test]
fn a_massing_is_picked_at_its_footprint_and_inside_it() {
    let m = Shape::Massing(Box::new(Massing {
        footprint: curve::corners(&square(0.0, 1000.0)),
        name: String::new(),
        height: 3000.0,
        floors: None,
        floor_height: 3000.0,
        roof: Default::default(),
        pitch_deg: 30.0,
        ridge_angle: None,
        base: None,
    }));
    assert!(shape_hit(&m, false, v(500.0, 500.0), 5.0));
    assert!(shape_hit(&m, false, v(1003.0, 500.0), 5.0));
    assert!(!shape_hit(&m, false, v(1100.0, 500.0), 5.0));
}

#[test]
fn an_extrusion_is_not_picked_inside_its_holes() {
    let e = Shape::Extrude(Box::new(Extrude {
        profile: curve::corners(&square(0.0, 1000.0)),
        holes: vec![curve::corners(&square(400.0, 600.0))],
        height: 500.0,
        base: 0.0,
        name: String::new(),
    }));
    // Inside the solid part, on the outline, on the edge of the hole.
    assert!(shape_hit(&e, false, v(100.0, 100.0), 5.0));
    assert!(shape_hit(&e, false, v(0.0, 500.0), 5.0));
    assert!(shape_hit(&e, false, v(400.0, 500.0), 5.0));
    // In the hole and outside.
    assert!(!shape_hit(&e, false, v(500.0, 500.0), 5.0));
    assert!(!shape_hit(&e, false, v(1200.0, 500.0), 5.0));
}

// Sweeps and meshes use the coarse rule: a point inside the bounding box picks them
// (hit.rs). These tests pin that rule. They do not claim that it is exact.
#[test]
fn a_sweep_is_picked_inside_the_box_of_its_turn() {
    // An elevation profile 100 to 200 mm from the axis, turned a full circle.
    let profile = curve::corners(&[
        v(100.0, 0.0),
        v(200.0, 0.0),
        v(200.0, 100.0),
        v(100.0, 100.0),
    ]);
    let s = Shape::Sweep(Box::new(Sweep::new(profile)));
    assert!(shape_hit(&s, false, v(150.0, 0.0), 5.0));
    assert!(shape_hit(&s, false, v(0.0, 0.0), 5.0));
    assert!(!shape_hit(&s, false, v(500.0, 500.0), 5.0));
}

#[test]
fn a_mesh_is_picked_inside_the_box_of_its_vertices() {
    let mesh = Shape::Mesh3d(Box::new(Mesh3d {
        vertices: vec![
            DVec3::new(0.0, 0.0, 0.0),
            DVec3::new(1000.0, 0.0, 100.0),
            DVec3::new(0.0, 1000.0, 200.0),
        ],
        triangles: vec![[0, 1, 2]],
        ..Default::default()
    }));
    assert!(shape_hit(&mesh, false, v(900.0, 900.0), 5.0));
    assert!(shape_hit(&mesh, false, v(-3.0, 500.0), 5.0));
    assert!(!shape_hit(&mesh, false, v(1100.0, 500.0), 5.0));
}

#[test]
fn an_underlay_is_picked_at_its_frame_only() {
    let u = Shape::Underlay(Box::new(Underlay {
        name: String::new(),
        min: v(0.0, 0.0),
        max: v(1000.0, 500.0),
        width: 10,
        height: 5,
        png: PngData::new(Vec::new()),
        opacity: 1.0,
        source: String::new(),
    }));
    assert!(shape_hit(&u, true, v(500.0, 2.0), 5.0));
    assert!(shape_hit(&u, true, v(1000.0, 250.0), 5.0));
    // The objects on the map stay pickable: the inside does not pick.
    assert!(!shape_hit(&u, true, v(500.0, 250.0), 5.0));
}

#[test]
fn a_site_model_is_picked_at_its_outline_only() {
    let site = Shape::SiteModel {
        points: vec![
            DVec3::new(0.0, 0.0, 1.0),
            DVec3::new(1000.0, 0.0, 2.0),
            DVec3::new(1000.0, 1000.0, 3.0),
            DVec3::new(0.0, 1000.0, 4.0),
            DVec3::new(500.0, 500.0, 5.0),
        ],
        lines: vec![],
        settings: Default::default(),
    };
    assert!(shape_hit(&site, false, v(500.0, 2.0), 5.0));
    assert!(!shape_hit(&site, false, v(500.0, 500.0), 5.0));
    assert!(!shape_hit(&site, false, v(2000.0, 500.0), 5.0));
}

#[test]
fn survey_points_and_3d_polylines_are_picked_in_the_plan() {
    let locus = Shape::Locus3d {
        p: DVec3::new(10.0, 20.0, 5.0),
    };
    assert!(shape_hit(&locus, false, v(12.0, 20.0), 5.0));
    assert!(!shape_hit(&locus, false, v(30.0, 20.0), 5.0));
    let pts = vec![
        DVec3::new(0.0, 0.0, 1.0),
        DVec3::new(1000.0, 0.0, 2.0),
        DVec3::new(1000.0, 1000.0, 3.0),
    ];
    let open = Shape::Polyline3d {
        points: pts.clone(),
        closed: false,
    };
    assert!(shape_hit(&open, true, v(500.0, 2.0), 5.0));
    // The side that closes the shape is not part of an open line.
    assert!(!shape_hit(&open, true, v(500.0, 500.0), 5.0));
    let closed = Shape::Polyline3d {
        points: pts,
        closed: true,
    };
    // The closing side picks, and the inside only when the object has a fill.
    assert!(shape_hit(&closed, false, v(500.0, 498.0), 5.0));
    assert!(shape_hit(&closed, true, v(900.0, 300.0), 5.0));
    assert!(!shape_hit(&closed, false, v(900.0, 300.0), 5.0));
}

#[test]
fn a_plant_is_picked_inside_its_canopy() {
    let plant = Shape::Plant {
        at: v(100.0, 100.0),
        species: "Acer".into(),
        spread: 2000.0,
        height: 3000.0,
    };
    assert!(shape_hit(&plant, false, v(1090.0, 100.0), 5.0));
    assert!(!shape_hit(&plant, false, v(1200.0, 100.0), 5.0));
}

#[test]
fn text_is_picked_in_the_box_around_it() {
    let text = Shape::Text {
        at: v(0.0, 0.0),
        text: "Hello".into(),
        height: 100.0,
    };
    let (lo, hi) = text.bounds();
    assert!(hi.x > lo.x && hi.y > lo.y);
    assert!(shape_hit(&text, false, (lo + hi) / 2.0, 1.0));
    assert!(shape_hit(&text, false, lo - v(0.5, 0.5), 1.0));
    assert!(!shape_hit(&text, false, hi + v(50.0, 50.0), 1.0));
}

#[test]
fn a_viewport_is_picked_inside_and_a_title_block_at_its_border() {
    let vp: kadakas_core::sheets::Viewport = serde_json::from_value(serde_json::json!({
        "min": [10.0, 10.0],
        "max": [110.0, 90.0],
        "center": [0.0, 0.0],
        "scale": 100.0,
    }))
    .unwrap();
    let vp = Shape::Viewport(Box::new(vp));
    assert!(shape_hit(&vp, false, v(60.0, 50.0), 1.0));
    assert!(shape_hit(&vp, false, v(9.5, 50.0), 1.0));
    assert!(!shape_hit(&vp, false, v(200.0, 50.0), 1.0));
    let tb = Shape::TitleBlock(Default::default());
    let (lo, hi) = tb.bounds();
    let middle = (lo + hi) / 2.0;
    assert!(shape_hit(&tb, false, v(lo.x + 0.5, middle.y), 1.0));
    // The inside of a title block does not pick, so the viewports on the sheet stay pickable.
    assert!(!shape_hit(&tb, false, middle, 1.0));
}

#[test]
fn shapes_that_the_plan_does_not_draw_or_that_need_the_document_are_not_picked() {
    let at = DVec2::ZERO;
    let none = [
        Shape::Group { name: "g".into() },
        Shape::Unknown {
            kind: "future".into(),
            raw: serde_json::Value::Null,
        },
        Shape::Guide(Box::new(kadakas_core::guide::Guide::point(DVec3::ZERO))),
        Shape::Symbol {
            symbol: kadakas_core::resource::ResourceId::from_num(1),
            at,
            rotation: 0.0,
            scale: 1.0,
            scale_y: None,
        },
        Shape::Annotation(Box::new(kadakas_core::annot::Annot::NorthArrow(
            kadakas_core::annot::NorthArrow {
                at,
                size_mm: 15.0,
                rotation_deg: 0.0,
                use_georef: false,
                style: Default::default(),
            },
        ))),
    ];
    for shape in none {
        assert!(!shape_hit(&shape, true, at, 1.0e6), "{shape:?}");
    }
}

#[test]
fn a_surface_model_is_picked_at_its_edges_and_not_far_away() {
    let mut ed = Editor::default();
    let id = ObjectId(
        ed.execute(&Command::AddObject {
            shape: Shape::SurfaceModel(Box::default()),
            layer: None,
            class: None,
            attrs: Attributes::default(),
        })
        .unwrap()
        .created[0],
    );
    let p = [
        [0.0, 0.0, 0.0],
        [1000.0, 0.0, 0.0],
        [1000.0, 1000.0, 0.0],
        [0.0, 1000.0, 0.0],
    ];
    ed.execute(&Command::EditSurface {
        id,
        edit: Edit::AddEdges {
            edges: (0..4).map(|i| [p[i], p[(i + 1) % 4]]).collect(),
        },
    })
    .unwrap();
    let shape = ed.doc().object(id).unwrap().shape.clone();
    assert!(shape_hit(&shape, false, v(500.0, 2.0), 5.0));
    assert!(!shape_hit(&shape, false, v(3000.0, 500.0), 5.0));
}

#[test]
fn an_irrigation_object_is_picked_by_its_own_rule() {
    use kadakas_core::irrigation::{IrrigationShape, LineType};
    let line = Shape::Irrigation(Box::new(IrrigationShape::Line {
        points: vec![DVec2::ZERO, v(1000.0, 0.0)],
        line_type: LineType::Lateral,
        size: "32".into(),
        material: "PE".into(),
        emitter_spacing: None,
        emitter_flow: None,
    }));
    assert!(shape_hit(&line, false, v(500.0, 4.0), 5.0));
    assert!(!shape_hit(&line, false, v(500.0, 40.0), 5.0));
}
