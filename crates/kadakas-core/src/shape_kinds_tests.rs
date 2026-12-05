//! Tests that every kind of shape moves and reports its box the same way, and that the snap
//! points of the point-like shapes are the points that a person expects.

use glam::DVec2;
use serde_json::json;

use crate::model::Shape;
use crate::snapping::{Geometry, Kind};

fn shape(v: serde_json::Value) -> Shape {
    serde_json::from_value(v).unwrap()
}

const ID: &str = "00000000-0000-4000-8000-000000000042";

/// One of each kind that has a place in the drawing.
fn placed() -> Vec<(&'static str, Shape)> {
    vec![
        (
            "viewport",
            shape(
                json!({"kind": "viewport", "min": [10, 10], "max": [110, 90],
                "center": [0, 0], "scale": 100}),
            ),
        ),
        ("title_block", shape(json!({"kind": "title_block"}))),
        (
            "irrigation_outlet",
            shape(json!({"kind": "irrigation", "type": "outlet", "at": [5, 6], "model": "x"})),
        ),
        (
            "symbol",
            shape(json!({"kind": "symbol", "symbol": ID, "at": [7, 8]})),
        ),
        ("locus3d", shape(json!({"kind": "locus3d", "p": [1, 2, 3]}))),
        (
            "polyline3d",
            shape(json!({"kind": "polyline3d", "points": [[0, 0, 0], [4, 5, 6]], "closed": false})),
        ),
        (
            "text",
            shape(json!({"kind": "text", "at": [3, 4], "text": "t", "height": 10})),
        ),
        (
            "plant",
            shape(
                json!({"kind": "plant", "at": [9, 9], "species": "Oak", "spread": 100, "height": 100}),
            ),
        ),
        (
            "underlay",
            shape(
                json!({"kind": "underlay", "min": [0, 0], "max": [50, 40], "width": 1,
                "height": 1, "png": "iVBORw0KGgo="}),
            ),
        ),
        (
            "component",
            shape(json!({"kind": "component", "symbol": ID,
                "transform": [1, 0, 0, 0, 1, 0, 0, 0, 1, 11, 12, 0]})),
        ),
    ]
}

#[test]
fn every_placed_shape_moves_by_the_vector_and_its_box_moves_with_it() {
    let d = DVec2::new(100.0, -50.0);
    for (name, mut s) in placed() {
        let (lo, hi) = s.bounds();
        assert!(lo.is_finite() && hi.is_finite(), "{name}");
        s.translate(d);
        let (lo2, hi2) = s.bounds();
        assert!(
            (lo2 - (lo + d)).abs().max_element() < 1e-9
                && (hi2 - (hi + d)).abs().max_element() < 1e-9,
            "{name}: {lo:?} {hi:?} -> {lo2:?} {hi2:?}"
        );
        assert_eq!(s.kind(), name);
    }
}

#[test]
fn the_snap_points_of_point_shapes_are_their_places() {
    let at = |v: serde_json::Value| {
        let mut g = Geometry::default();
        g.add_shape(&shape(v));
        g.points.iter().map(|p| (p.p, p.kind)).collect::<Vec<_>>()
    };
    let p = |x: f64, y: f64, k: Kind| (DVec2::new(x, y), k);
    assert_eq!(
        at(json!({"kind": "locus3d", "p": [1, 2, 3]})),
        [p(1.0, 2.0, Kind::Endpoint)]
    );
    assert_eq!(
        at(json!({"kind": "polyline3d", "points": [[0, 0, 0], [4, 5, 6]], "closed": false})),
        [p(0.0, 0.0, Kind::Endpoint), p(4.0, 5.0, Kind::Endpoint)]
    );
    assert_eq!(
        at(json!({"kind": "text", "at": [3, 4], "text": "t", "height": 10})),
        [p(3.0, 4.0, Kind::Endpoint)]
    );
    assert_eq!(
        at(json!({"kind": "symbol", "symbol": ID, "at": [7, 8]})),
        [p(7.0, 8.0, Kind::Center)]
    );
    assert_eq!(
        at(json!({"kind": "plant_tag", "at": [1, 1], "anchor": [5, 6], "style": ID})),
        [p(1.0, 1.0, Kind::Endpoint), p(5.0, 6.0, Kind::Endpoint)]
    );
    assert_eq!(
        at(json!({"kind": "component", "symbol": ID,
            "transform": [1, 0, 0, 0, 1, 0, 0, 0, 1, 11, 12, 0]})),
        [p(11.0, 12.0, Kind::Endpoint)]
    );
    assert_eq!(
        at(json!({"kind": "site_model", "points": [[1, 2, 3]],
            "lines": [{"points": [[4, 5, 6], [7, 8, 9]]}]})),
        [
            p(1.0, 2.0, Kind::Endpoint),
            p(4.0, 5.0, Kind::Endpoint),
            p(7.0, 8.0, Kind::Endpoint)
        ]
    );
    // A shape with a box gives its 4 corners as points and its 4 sides as edges (the middle of
    // a side is found from the edge), and a shape without a place gives nothing.
    let mut g = Geometry::default();
    g.add_shape(&shape(
        json!({"kind": "viewport", "min": [0, 0], "max": [10, 10],
        "center": [0, 0], "scale": 100}),
    ));
    let points: Vec<_> = g.points.iter().map(|q| (q.p, q.kind)).collect();
    assert_eq!(
        points,
        [
            p(0.0, 0.0, Kind::Endpoint),
            p(10.0, 0.0, Kind::Endpoint),
            p(10.0, 10.0, Kind::Endpoint),
            p(0.0, 10.0, Kind::Endpoint)
        ]
    );
    let middles: Vec<DVec2> = g.edges.iter().map(|e| e.point(0.5)).collect();
    assert_eq!(
        middles,
        [
            DVec2::new(5.0, 0.0),
            DVec2::new(10.0, 5.0),
            DVec2::new(5.0, 10.0),
            DVec2::new(0.0, 5.0)
        ]
    );
    assert!(at(json!({"kind": "group", "name": "g"})).is_empty());
}
