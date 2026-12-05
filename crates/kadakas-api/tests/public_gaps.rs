//! Refusals and answers that a caller reaches through `Session::handle`: an unknown projection
//! of a hidden-line view, the values of the columns of an object query and a survey placed
//! outside the range of the drawing.

use kadakas_api::Session;
use kadakas_core::picture::encode_base64;
use kadakas_render::picture::test_png;
use serde_json::{Value, json};

fn ok(s: &mut Session, method: &str, params: Value) -> Value {
    s.handle(method, params)
        .unwrap_or_else(|e| panic!("{method}: {} {}", e.code, e.message))
}

#[test]
fn a_hidden_line_view_with_an_unknown_projection_is_refused() {
    let mut s = Session::with_sequential_ids();
    let e = s
        .handle("render.hidden_line", json!({"projection": "fisheye"}))
        .expect_err("an unknown projection");
    assert_eq!(e.code, -32602, "{}", e.message);
    assert!(
        e.message.contains("unknown projection 'fisheye'"),
        "{}",
        e.message
    );
    assert!(e.message.contains("ortho or perspective"), "{}", e.message);
    // A known projection draws.
    let r = ok(
        &mut s,
        "render.hidden_line",
        json!({"projection": "perspective"}),
    );
    assert!(r.is_object(), "{r}");
}

#[test]
fn query_columns_answer_with_null_a_flag_an_error_and_a_picture() {
    let mut s = Session::with_sequential_ids();
    let rect = ok(
        &mut s,
        "execute",
        json!({"command": {"op": "add_object", "shape": {"kind": "rect", "min": [0, 0], "max": [10, 10]}}}),
    )["created"][0]
        .clone();
    let style = ok(
        &mut s,
        "plant_style.create",
        json!({"name": "Field maple", "category": "tree"}),
    )["id"]
        .clone();
    ok(
        &mut s,
        "plant_style.set_picture",
        json!({"id": style, "base64": encode_base64(&test_png(8, 8))}),
    );
    let image = ok(&mut s, "plant_style.get", json!({"id": style}))["image"].clone();
    assert!(!image.is_null(), "the style has a picture");
    let plant = ok(
        &mut s,
        "plants.place",
        json!({"mode": "single", "at": [100, 100], "style": style}),
    )["created"][0]
        .clone();
    let r = ok(
        &mut s,
        "objects.query",
        json!({"columns": ["Picture", "1 = 1", "1 / 0"]}),
    );
    let rows = r["rows"].as_array().expect("rows");
    assert_eq!(rows.len(), 2, "{r}");
    let values = |id: &Value| {
        rows.iter()
            .find(|row| &row["id"] == id)
            .unwrap_or_else(|| panic!("a row for {id} in {r}"))["values"]
            .clone()
    };
    let error = json!({"error": "#DIV/0!"});
    // An object that is no plant has no picture: an empty value.
    assert_eq!(values(&rect), json!([null, true, error]), "{r}");
    // The picture of the style of a plant is the resource of the image.
    assert_eq!(
        values(&plant),
        json!([{"image": image}, true, error]),
        "{r}"
    );
}

#[test]
fn a_survey_outside_the_range_is_refused_without_the_shift_to_a_new_origin() {
    let mut s = Session::with_sequential_ids();
    // The columns are P, N, E, Z and Code. A northing of 6 700 km is 6.7e9 mm, beyond 1e9 mm.
    let text = "1,6700000,385000,2.5,TREE\n";
    let e = s
        .handle(
            "survey.import_points",
            json!({"text": text, "shift": false}),
        )
        .expect_err("a point out of range");
    assert!(
        e.message.contains("all points are out of range"),
        "{}",
        e.message
    );
    assert_eq!(e.code, 3, "a validation error");
    assert_eq!(ok(&mut s, "objects.list", json!({})), json!([]));
    // With the shift, the same point gets a georeference and a place near the origin.
    let r = ok(&mut s, "survey.import_points", json!({"text": text}));
    assert_eq!(r["imported"], 1, "{r}");
    assert!(!r["georeference"].is_null(), "{r}");
}
