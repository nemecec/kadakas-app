//! The own checks of the methods: a second layer behind the schema of `params`. Input that is not
//! an object and loosely typed fields reach them through `handle`. Each case runs on both paths:
//! the method itself (`dispatch`) tells the words of the refusal, and `handle` refuses too.

use serde_json::{Value, json};

use crate::Session;
use crate::errors::{CODE_NOT_FOUND, CODE_VALIDATION};

const GHOST: &str = "00000000-0000-0000-0000-0000000000aa";

fn ok(s: &mut Session, method: &str, params: Value) -> Value {
    s.handle(method, params).expect(method)
}

fn add(s: &mut Session, shape: Value) -> Value {
    ok(
        s,
        "execute",
        json!({"command": {"op": "add_object", "shape": shape}}),
    )["created"][0]
        .clone()
}

/// The code of a parameter that the schema or the method refuses.
const INVALID_PARAMS: i64 = -32602;

/// Refuses each case with the invalid-parameters code on both paths. See `refused_codes`.
pub(crate) fn refused(s: &mut Session, cases: Vec<(&str, Value, &str)>) {
    refused_codes(s, INVALID_PARAMS, INVALID_PARAMS, cases);
}

/// Refuses each case with the same code on both paths. See `refused_codes`.
pub(crate) fn refused_as(s: &mut Session, code: i64, cases: Vec<(&str, Value, &str)>) {
    refused_codes(s, code, code, cases);
}

/// Runs each case twice. `dispatch` is the method with its own checks: it refuses with the words
/// in `want` and the code `own`. `handle` is the public path, where the schema often refuses
/// first: it refuses with the code `public`. A refusal leaves the drawing as it was.
pub(crate) fn refused_codes(
    s: &mut Session,
    own: i64,
    public: i64,
    cases: Vec<(&str, Value, &str)>,
) {
    for (method, params, want) in cases {
        let shown = format!("{method} {params}");
        let revision = s.editor.revision();
        let e = s.dispatch(method, params.clone()).expect_err(&shown);
        assert!(e.message.contains(want), "{shown}: {}", e.message);
        assert_eq!(e.code, own, "{shown}: code of the method: {}", e.message);
        assert_eq!(
            s.editor.revision(),
            revision,
            "{shown}: the method changed the drawing"
        );
        let e = s.handle(method, params).expect_err(&shown);
        assert_eq!(e.code, public, "{shown}: code of handle: {}", e.message);
        assert_eq!(
            s.editor.revision(),
            revision,
            "{shown}: handle changed the drawing"
        );
    }
}

#[test]
fn annotation_methods_refuse_input_they_do_not_build() {
    let mut s = Session::with_sequential_ids();
    let ln = add(&mut s, json!({"kind": "line", "a": [0, 0], "b": [5000, 0]}));
    ok(
        &mut s,
        "tag_style.create",
        json!({"name": "T", "lines": ["{Name}"]}),
    );
    ok(&mut s, "text_style.create", json!({"name": "Big"}));
    ok(
        &mut s,
        "annotation.text",
        json!({"at": [0, 0], "text": "x"}),
    );
    refused(
        &mut s,
        vec![
            (
                "dimension.add",
                json!({"points": [[0, 0], [10, 0]]}),
                "params.mode is required",
            ),
            (
                "dimension.add",
                json!({"mode": "horizontal", "anchors": 5}),
                "anchors is a list",
            ),
            (
                "dimension.add",
                json!({"mode": "horizontal", "anchors": [null, null]}),
                "the anchor needs a point",
            ),
            (
                "dimension.add",
                json!({"mode": "horizontal", "points": [[0, 0], [10, 0]], "layer": "Nowhere"}),
                "no layer",
            ),
            (
                "dimension.add",
                json!({"mode": "horizontal", "points": [[0, 0], [10, 0]], "layer": 5}),
                "no layer 5",
            ),
            (
                "dimension.add",
                json!({"mode": "horizontal", "points": [[0, 0], [10, 0]], "class": "Nowhere"}),
                "no class",
            ),
            (
                "dimension.add",
                json!({"mode": "horizontal", "points": [[0, 0], [10, 0]], "class": 5}),
                "no class 5",
            ),
            (
                "callout.add",
                json!({"at": [0, 0], "leaders": 5}),
                "leaders is a list",
            ),
            (
                "callout.add",
                json!({"at": [0, 0], "leaders": [5]}),
                "a leader is {points",
            ),
            (
                "north_arrow.add",
                json!({"at": [0, 0], "style": 3}),
                "a north arrow has no resource style",
            ),
            (
                "data_tag.add",
                json!({"object": ln}),
                "params.style is required",
            ),
            (
                "data_tag.add",
                json!({"object": ln, "style": "T", "offset": "far"}),
                "offset is [dx, dy]",
            ),
            (
                "data_tag.add",
                json!({"style": "T"}),
                "params.object is required",
            ),
            (
                "data_tag.tag_all",
                json!({"style": "T", "offset": "far"}),
                "offset is [dx, dy]",
            ),
            (
                "tag_style.create",
                json!({"name": "U", "preset": "round"}),
                "unknown preset 'round'",
            ),
            (
                "tag_style.create",
                json!({"preset": "area"}),
                "params.name is required",
            ),
            ("annotation.update", json!({}), "params.id is required"),
            (
                "annotation.list",
                json!({"type": "banner"}),
                "unknown type 'banner'",
            ),
            ("annotation.list", json!({"layer": "Nowhere"}), "no layer"),
            (
                "annotation.apply_text_style",
                json!({"style": "Big", "ids": 5}),
                "params.ids is a list of object IDs",
            ),
            (
                "annotation.apply_text_style",
                json!({"style": "Big", "ids": [ln]}),
                "is not text",
            ),
        ],
    );
    refused_as(
        &mut s,
        CODE_NOT_FOUND,
        vec![(
            "annotation.apply_text_style",
            json!({"style": "Big", "ids": [GHOST]}),
            "does not exist",
        )],
    );
    // A layer and a class by name, with the case and the spaces of a person's typing.
    let layer = ok(
        &mut s,
        "execute",
        json!({"command": {"op": "add_layer", "name": "Model"}}),
    )["created"][0]
        .clone();
    let class = ok(
        &mut s,
        "execute",
        json!({"command": {"op": "add_class", "name": "Walls"}}),
    )["created"][0]
        .clone();
    let named = s
        .dispatch(
            "annotation.text",
            json!({"at": [0, 0], "text": "y", "layer": " model ", "class": "walls"}),
        )
        .unwrap();
    let got = ok(&mut s, "objects.get", json!({"id": named["id"]}));
    assert_eq!(got["layer"], layer, "{got}");
    assert_eq!(got["class"], class, "{got}");
    let listed = s
        .dispatch("annotation.list", json!({"layer": "Model"}))
        .unwrap();
    assert_eq!(listed["items"].as_array().unwrap().len(), 1, "{listed}");
}

#[test]
fn solid_and_massing_methods_refuse_input_they_do_not_build() {
    let mut s = Session::with_sequential_ids();
    let sq = json!([[0, 0], [100, 0], [100, 100], [0, 100]]);
    let extrude = ok(&mut s, "extrude.add", json!({"profile": sq, "height": 10}))["id"].clone();
    let sweep = ok(
        &mut s,
        "sweep.add",
        json!({"profile": [[0, 0], [100, 0], [100, 200], [0, 200]]}),
    )["id"]
        .clone();
    let polygon = ok(
        &mut s,
        "polygon3d.add",
        json!({"points": [[0, 0, 0], [1, 0, 0], [1, 1, 0]]}),
    )["id"]
        .clone();
    let massing = ok(
        &mut s,
        "massing.add",
        json!({"footprint": [[0, 0], [8000, 0], [8000, 6000], [0, 6000]], "floors": 2}),
    )["id"]
        .clone();
    let many: Vec<Value> = (0..8001).map(|i| json!([i, 0, 0])).collect();
    refused(
        &mut s,
        vec![
            ("extrude.set", json!({"height": 5}), "give id or ids"),
            (
                "extrude.set",
                json!({"id": extrude, "bogus": 1}),
                "unknown field 'bogus'. Fields:",
            ),
            (
                "extrude.set",
                json!({"id": GHOST, "height": 5}),
                "does not exist",
            ),
            ("extrude.add", json!({"height": 5}), "missing 'profile'"),
            ("extrude.add", json!({"profile": sq}), "missing 'height'"),
            ("sweep.add", json!({}), "missing 'profile'"),
            ("sweep.set", json!({"id": GHOST}), "does not exist"),
            ("sweep.get", json!({"id": GHOST}), "does not exist"),
            ("polygon3d.add", json!({}), "missing 'points'"),
            (
                "polygon3d.add",
                json!({"points": [[0, 0, 0]], "bogus": 1}),
                "unknown field 'bogus'",
            ),
            ("polygon3d.add", json!({"points": many}), "too many points"),
            (
                "polygon3d.set",
                json!({"id": polygon, "bogus": 1}),
                "unknown field 'bogus'. Fields: points, closed, raise",
            ),
            (
                "polygon3d.set",
                json!({"id": polygon, "raise": "up"}),
                "raise must be a finite number",
            ),
            (
                "polygon3d.set",
                json!({"id": GHOST, "raise": 5}),
                "does not exist",
            ),
            ("polygon3d.get", json!({"id": GHOST}), "does not exist"),
            ("massing.set", json!({}), "give id or ids"),
            (
                "massing.set",
                json!({"id": massing, "bogus": 1}),
                "unknown field 'bogus'",
            ),
            (
                "massing.set",
                json!({"id": massing, "roof": "dome"}),
                "roof must be flat, gable or hip, not dome",
            ),
            ("massing.add", json!({"floors": 2}), "missing 'footprint'"),
            (
                "massing.from_shapes",
                json!({"ids": [extrude], "roof": "dome"}),
                "roof must be flat, gable or hip",
            ),
        ],
    );
    // A solid of another kind is told by its kind.
    refused(
        &mut s,
        vec![
            ("sweep.get", json!({"id": extrude}), "is not a sweep"),
            ("sweep.set", json!({"id": polygon}), "is not a sweep"),
            ("extrude.get", json!({"id": sweep}), "is not an extrude"),
            (
                "massing.set",
                json!({"id": extrude, "floors": 2}),
                "is not a massing model",
            ),
        ],
    );
}

#[test]
fn view_rule_methods_refuse_input_they_do_not_set() {
    let mut s = Session::with_sequential_ids();
    refused(
        &mut s,
        vec![
            ("grid.set", json!(5), "params must be an object"),
            ("grid.set", json!({}), "give spacing in meters"),
            (
                "grid.set",
                json!({"spacing": 5, "labels": "yes"}),
                "labels must be true or false",
            ),
            (
                "phase.set",
                json!({}),
                "give phase: existing, new or demolished",
            ),
            (
                "phase.set",
                json!({"phase": "future"}),
                "unknown phase 'future'",
            ),
            (
                "phase.set",
                json!({"phase": "new"}),
                "give ids: a list of object IDs",
            ),
            (
                "phase.display",
                json!({"enabled": "yes"}),
                "enabled must be true or false",
            ),
            (
                "phase.display",
                json!({"existing": 5}),
                "existing must be an object",
            ),
            (
                "phase.display",
                json!({"new": {"visible": "no"}}),
                "visible must be true or false",
            ),
            (
                "phase.display",
                json!({"new": {"pen": [1, 2, 3, 999]}}),
                "pen: each value is a whole number from 0 to 255",
            ),
            (
                "phase.display",
                json!({"new": {"fill": [1, 2, 300]}}),
                "fill: each value is a whole number from 0 to 255",
            ),
            (
                "phase.display",
                json!({"new": {"weight_factor": 500}}),
                "weight_factor must be a number from 0 to 100",
            ),
            ("visualization.auto", json!({}), "give field"),
            (
                "visualization.auto",
                json!({"field": "Kind", "kinds": 5}),
                "kinds must be a list of text",
            ),
            (
                "visualization.auto",
                json!({"field": "Kind", "bins": "many"}),
                "bins must be a whole number",
            ),
        ],
    );
    // A style with null values takes the pen, the fill and the weight away again.
    ok(
        &mut s,
        "phase.display",
        json!({"demolished": {"pen": [255, 0, 0, 255], "fill": [1, 2, 3], "weight_factor": 2}}),
    );
    let r = s
        .dispatch(
            "phase.display",
            json!({"demolished": {"pen": null, "fill": null, "weight_factor": null}}),
        )
        .unwrap();
    let style = &r["phases"]["demolished"];
    assert!(style["pen"].is_null() && style["fill"].is_null(), "{style}");
    assert!(style["weight_factor"].is_null(), "{style}");
}

#[test]
fn sheet_methods_refuse_input_they_do_not_lay_out() {
    let mut s = Session::with_sequential_ids();
    ok(
        &mut s,
        "execute",
        json!({"command": {"op": "add_class", "name": "Walls"}}),
    );
    add(
        &mut s,
        json!({"kind": "rect", "min": [0, 0], "max": [20000, 10000]}),
    );
    let sheet = ok(&mut s, "sheet.create", json!({"name": "S", "paper": "a3"}))["layer"].clone();
    let vp = ok(
        &mut s,
        "viewport.create",
        json!({"sheet": sheet, "name": "Main"}),
    )["id"]
        .clone();
    refused(
        &mut s,
        vec![
            (
                "saved_view.delete",
                json!({}),
                "params.name is required (text)",
            ),
            (
                "saved_view.rename",
                json!({"name": "x"}),
                "params.new_name is required (text)",
            ),
            (
                "saved_view.move",
                json!({"name": "x", "to": "first"}),
                "'to' is a place in the list, 0 or more",
            ),
            (
                "sheet.create",
                json!({"name": "T", "paper": true}),
                "paper must be a size name or {width_mm, height_mm}",
            ),
            (
                "sheet.create",
                json!({"name": "T", "orientation": 5}),
                "orientation is landscape or portrait",
            ),
            (
                "sheet.create",
                json!({"name": "T", "orientation": "tilted"}),
                "orientation is landscape or portrait",
            ),
            (
                "sheet.create",
                json!({"name": "T", "width_mm": 200}),
                "give both width_mm and height_mm",
            ),
            (
                "viewport.create",
                json!({"sheet": sheet, "layers": 5}),
                "layers must be a list of layer IDs or names",
            ),
            (
                "viewport.create",
                json!({"sheet": sheet, "scale": [1]}),
                "scale is a number such as 100",
            ),
            (
                "viewport.update",
                json!({"id": vp, "view": 5}),
                "view must be text",
            ),
            (
                "viewport.set_override",
                json!({"id": vp, "layers": 5}),
                "layers is an object {layer: true | false | null}",
            ),
            (
                "viewport.set_override",
                json!({"id": vp, "layers": {"Layer 1": "maybe"}}),
                "a layer override is true, false or null",
            ),
            (
                "viewport.set_override",
                json!({"id": vp, "classes": 5}),
                "classes is an object {class: {...} | null}",
            ),
            (
                "viewport.set_override",
                json!({"id": vp, "classes": {"Walls": 5}}),
                "a class override is an object or null",
            ),
        ],
    );
}

#[test]
fn survey_methods_refuse_input_they_do_not_read() {
    let mut s = Session::with_sequential_ids();
    let rect = add(
        &mut s,
        json!({"kind": "rect", "min": [0, 0], "max": [10, 10]}),
    );
    let site = add(
        &mut s,
        json!({"kind": "site_model", "points": [[0, 0, 0], [1000, 0, 0], [0, 1000, 0]], "lines": []}),
    );
    let trees = "ID,E,N,Species,DBH (cm),Height (m),Spread (m),Condition,Action\nT1,10,20,Quercus robur,55,16,9,good,retain";
    refused(
        &mut s,
        vec![
            ("survey.import_points", json!(5), "params must be an object"),
            (
                "survey.import_points",
                json!({}),
                "give text (the file content) or path",
            ),
            (
                "survey.import_points",
                json!({"text": "1,2,3", "delimiter": "colon"}),
                "unknown delimiter 'colon'",
            ),
            (
                "survey.import_points",
                json!({"text": "1,2,3", "unit": "furlong"}),
                "unknown unit 'furlong'",
            ),
            (
                "survey.import_points",
                json!({"text": "1,2,3", "columns": 5}),
                "columns must be a list of names",
            ),
            (
                "survey.import_points",
                json!({"text": "1,2,3", "skip_lines": "x"}),
                "skip_lines must be a whole number",
            ),
            (
                "tree.import_survey",
                json!({"text": trees, "on_terrain": "yes"}),
                "on_terrain must be true or false",
            ),
            ("site.check", json!({}), "give id: the ID of a site model"),
            (
                "site.check",
                json!({"id": site, "xy_tolerance": "x"}),
                "xy_tolerance must be a number",
            ),
            (
                "site.simplify",
                json!({"id": site}),
                "give tolerance: a positive number in mm",
            ),
            (
                "georef.survey_point",
                json!({"model": [0, 0], "map": "far"}),
                "map must be [x, y] with finite numbers",
            ),
            (
                "georef.survey_point",
                json!({"object": rect, "map": [1, 2]}),
                "use a point-like object or give model",
            ),
            (
                "georef.survey_point",
                json!({"model": [0, 0], "map": [1, 2], "second": {"model": [0, 0], "map": [3, 4]}}),
                "the two known points must be at different places",
            ),
        ],
    );
    refused_as(
        &mut s,
        CODE_VALIDATION,
        vec![(
            "site.check",
            json!({"id": rect}),
            "is a rect, not a site model",
        )],
    );
}

#[test]
fn plant_methods_refuse_input_they_do_not_place() {
    let mut s = Session::with_sequential_ids();
    let style = ok(
        &mut s,
        "plant_style.create",
        json!({"name": "Oak", "spread": 3000}),
    )["id"]
        .clone();
    let rect = add(
        &mut s,
        json!({"kind": "rect", "min": [0, 0], "max": [10, 10]}),
    );
    ok(
        &mut s,
        "plants.place",
        json!({"mode": "single", "at": [0, 0], "style": style}),
    );
    let plant = ok(&mut s, "objects.list", json!({"kind": "plant"}))[0]["id"].clone();
    let one = json!({"mode": "single", "at": [0, 0], "style": style});
    let with = |k: &str, v: Value| {
        let mut p = one.clone();
        p[k] = v;
        p
    };
    refused(
        &mut s,
        vec![
            ("plant_style.get", json!({}), "missing 'id'"),
            ("plant_style.create", json!({}), "missing 'name'"),
            (
                "plant_style.create",
                json!({"name": 5}),
                "'name' must be text",
            ),
            (
                "plant_style.create",
                json!({"name": "X", "bogus": 1}),
                "unknown plant style field 'bogus'",
            ),
            (
                "plant_style.update",
                json!({"id": style, "name": 5}),
                "'name' must be text",
            ),
            ("plant_tag.set", json!({"ids": [rect]}), "not a plant tag"),
            (
                "plants.place",
                json!({"at": [0, 0]}),
                "missing 'mode'. Modes: single, path, grid",
            ),
            (
                "plants.place",
                with("overrides", json!(5)),
                "'overrides' must be an object",
            ),
            (
                "plants.place",
                with("variation", json!(5)),
                "'variation' must be {seed?, size?, rotation?}",
            ),
            (
                "plants.place",
                with("tag", json!("yes")),
                "'tag' must be true or false",
            ),
            (
                "plants.place",
                with("on_terrain", json!("yes")),
                "'on_terrain' must be true or false",
            ),
            (
                "plants.place",
                with("layer", json!(5)),
                "'layer' must be an ID",
            ),
            (
                "plants.place",
                with("class", json!(5)),
                "'class' must be an ID",
            ),
            (
                "plants.set_style",
                json!({"ids": [plant], "style": style, "overrides": 5}),
                "'overrides' must be an object",
            ),
            ("plants.set_style", json!({"style": style}), "missing 'ids'"),
            ("plant_style.import_csv", json!({}), "missing 'csv'"),
            (
                "plant_style.import_csv",
                json!({"csv": 5}),
                "'csv' must be text",
            ),
            (
                "plant_style.import_csv",
                json!({"csv": "Name", "unit": "yard"}),
                "'unit' must be mm, cm or m",
            ),
            (
                "plant_style.import_csv",
                json!({"csv": "Name", "mapping": 5}),
                "'mapping' must be {field: header}",
            ),
            (
                "plant_style.import_csv",
                json!({"csv": "Name", "on_duplicate": "twice"}),
                "'on_duplicate' must be skip or update",
            ),
            (
                "plant_style.import_csv",
                json!({"csv": "Name", "pictures_dir": 5}),
                "'pictures_dir' must be text",
            ),
        ],
    );
}

#[test]
fn irrigation_methods_refuse_input_they_do_not_design() {
    let mut s = Session::with_sequential_ids();
    let rect = add(
        &mut s,
        json!({"kind": "rect", "min": [0, 0], "max": [10, 10]}),
    );
    refused(
        &mut s,
        vec![
            (
                "irrigation.catalog.import_csv",
                json!({"text": "a"}),
                "missing 'kind'",
            ),
            (
                "irrigation.catalog.import_csv",
                json!({"kind": "heads"}),
                "missing 'text'",
            ),
            (
                "irrigation.catalog.import_csv",
                json!({"kind": "gaskets", "text": "a"}),
                "unknown kind 'gaskets'",
            ),
            (
                "irrigation.catalog.export_csv",
                json!({"kind": "gaskets"}),
                "'kind' is heads, pipes or materials",
            ),
            (
                "irrigation.line.add",
                json!({"points": [[0, 0], [10, 0]], "material": "pe"}),
                "missing 'size'",
            ),
            (
                "irrigation.line.add",
                json!({"points": [[0, 0], [10, 0]], "size": 25}),
                "missing 'material'",
            ),
            (
                "irrigation.line.add",
                json!({"points": [[0, 0], [10, 0]], "size": 25, "material": "pe", "line_type": "sprinkle"}),
                "'line_type' is mainline, lateral or drip",
            ),
            (
                "irrigation.line.add",
                json!({"points": 5, "size": 25, "material": "pe"}),
                "'points' must be a list of [x, y]",
            ),
            (
                "irrigation.line.add",
                json!({"points": [5], "size": 25, "material": "pe"}),
                "'points' must be [x, y]",
            ),
            (
                "irrigation.poc.add",
                json!({"at": [0, 0]}),
                "missing 'static_pressure'",
            ),
            (
                "irrigation.poc.add",
                json!({"at": [0, 0], "static_pressure": 4}),
                "missing 'available_flow'",
            ),
            (
                "irrigation.poc.add",
                json!({"at": [0, 0], "static_pressure": "high", "available_flow": 2}),
                "'static_pressure' must be a number",
            ),
            (
                "irrigation.controller.add",
                json!({"at": [0, 0]}),
                "missing 'name'",
            ),
            ("irrigation.set", json!({}), "give 'id' or 'ids'"),
            (
                "irrigation.set",
                json!({"id": rect}),
                "is not an irrigation object",
            ),
        ],
    );
}

#[test]
fn hardscape_and_landscape_methods_refuse_input_they_do_not_build() {
    let mut s = Session::with_sequential_ids();
    let square = json!([[0, 0], [4000, 0], [4000, 4000], [0, 4000]]);
    ok(
        &mut s,
        "hardscape_style.create",
        json!({"name": "Setts", "thickness": 60}),
    );
    ok(
        &mut s,
        "landscape_area_style.create",
        json!({"name": "Meadow"}),
    );
    ok(
        &mut s,
        "hardscape.add",
        json!({"boundary": square, "style": "Setts"}),
    );
    let bed = ok(
        &mut s,
        "landscape_area.add",
        json!({"boundary": square, "name": "Bed"}),
    )["id"]
        .clone();
    let add_with = |k: &str, v: Value| {
        let mut p = json!({"boundary": square});
        p[k] = v;
        p
    };
    refused(
        &mut s,
        vec![
            (
                "hardscape_style.create",
                json!({"name": 5}),
                "'name' must be text",
            ),
            (
                "hardscape_style.update",
                json!({"id": "Setts", "name": 5}),
                "'name' must be text",
            ),
            (
                "hardscape_style.duplicate",
                json!({"id": "Setts", "name": 5}),
                "'name' must be text",
            ),
            (
                "landscape_area_style.duplicate",
                json!({"id": "Meadow", "name": 5}),
                "'name' must be text",
            ),
            (
                "hardscape_style.create",
                json!({"name": "A", "bogus": 1}),
                "unknown hardscape style field 'bogus'",
            ),
            (
                "hardscape.add",
                add_with("mode", json!("heap")),
                "'mode' must be slab or path",
            ),
            (
                "hardscape.add",
                add_with("width", json!("wide")),
                "'width' must be a number",
            ),
            (
                "hardscape.add",
                add_with("closed", json!("yes")),
                "'closed' must be true or false",
            ),
            (
                "hardscape.add",
                add_with("align", json!("middle")),
                "'align' must be center, left or right",
            ),
            (
                "hardscape.add",
                add_with("offset", json!("far")),
                "'offset' must be a number",
            ),
            (
                "hardscape.add",
                add_with("join", json!("rounded")),
                "'join' must be miter, round or bevel",
            ),
            (
                "hardscape.add",
                add_with("drape", json!("yes")),
                "'drape' must be true or false",
            ),
            (
                "hardscape.add",
                add_with("site_modifier", json!("yes")),
                "'site_modifier' must be true or false",
            ),
            (
                "hardscape.add",
                add_with("origin", json!([1])),
                "'origin' must be [x, y] or null",
            ),
            (
                "hardscape.add",
                add_with("angle", json!("steep")),
                "'angle' must be a number (degrees) or null",
            ),
            (
                "hardscape.add",
                add_with("align_to_edge", json!("first")),
                "'align_to_edge' must be a vertex number",
            ),
            (
                "hardscape.add",
                add_with("material", json!(5)),
                "'material' must be text",
            ),
            (
                "hardscape.add",
                add_with("thickness", json!("thick")),
                "'thickness' must be a number",
            ),
            (
                "hardscape.add",
                add_with("elevation", json!("high")),
                "'elevation' must be a number",
            ),
            (
                "hardscape.add",
                add_with("bogus", json!(1)),
                "unknown field 'bogus'",
            ),
            ("hardscape.set", json!({}), "give 'id' or 'ids'"),
            (
                "landscape_area.add",
                add_with("name", json!(5)),
                "'name' must be text",
            ),
            (
                "landscape_area.add",
                add_with("show_plants", json!("yes")),
                "'show_plants' must be true or false",
            ),
            (
                "landscape_area.add",
                add_with("drape", json!("yes")),
                "'drape' must be true or false",
            ),
            (
                "landscape_area.add",
                add_with("bogus", json!(1)),
                "unknown field 'bogus'",
            ),
            (
                "landscape_area.set",
                json!({"id": bed, "bogus": 1}),
                "unknown field 'bogus'",
            ),
        ],
    );
}

#[test]
fn grading_methods_refuse_input_they_do_not_build() {
    let mut s = Session::with_sequential_ids();
    let rect = add(
        &mut s,
        json!({"kind": "rect", "min": [0, 0], "max": [10, 10]}),
    );
    let wall = ok(&mut s, "wall.add", json!({"path": [[0, 0], [6000, 0]]}))["id"].clone();
    let grade = ok(
        &mut s,
        "grade.add",
        json!({"a": [0, 0], "b": [6000, 0], "elevation_a": 1000, "elevation_b": 2000}),
    )["id"]
        .clone();
    ok(&mut s, "wall_style.create", json!({"name": "Block"}));
    refused(
        &mut s,
        vec![
            ("wall_style.create", json!({"name": " "}), "give a name"),
            (
                "wall_style.update",
                json!({"name": "Block"}),
                "missing 'id'",
            ),
            (
                "wall_style.update",
                json!({"id": "Block", "name": 5}),
                "'name' must be text",
            ),
            ("wall_style.delete", json!({}), "missing 'id'"),
            ("wall.add", json!({}), "missing 'path': [vertices]"),
            ("wall.add", json!({"path": 5}), "bad path:"),
            (
                "wall.add",
                json!({"path": [[0, 0], [100, 0]], "closed": "yes"}),
                "'closed' must be true or false",
            ),
            (
                "wall.add",
                json!({"path": [[0, 0], [100, 0]], "layer": 5}),
                "'layer' must be a layer ID",
            ),
            (
                "wall.add",
                json!({"path": [[0, 0], [100, 0]], "class": 5}),
                "'class' must be a class ID",
            ),
            ("wall.set", json!({"id": wall, "path": 5}), "bad path:"),
            (
                "wall.report",
                json!({"ids": 5}),
                "'ids' must be a list of object IDs",
            ),
            ("grade.add", json!({"a": [0, 0]}), "missing 'b': [x, y]"),
            (
                "grade.add",
                json!({"a": 5, "b": [1, 1]}),
                "'a' must be [x, y]",
            ),
            (
                "grade.add",
                json!({"a": [0, 0], "b": [1e300, 1]}),
                "'b' must be finite numbers",
            ),
            ("grade.add", json!({"path": 5}), "bad path:"),
            (
                "grade.add",
                json!({"path": [[0, 0]]}),
                "a grade path needs 2 or more points",
            ),
            ("grade.set", json!({}), "missing 'id'"),
            ("grade.set", json!({"id": 5}), "'id' must be an object ID"),
            (
                "section.place",
                json!({"id": rect, "at": [0, 0], "layer": 5}),
                "'layer' must be a layer ID",
            ),
            ("section.place", json!({"id": rect}), "missing 'at': [x, y]"),
        ],
    );
    // An object of another kind is told so. The schema of `wall.set` refuses these two first.
    refused_codes(
        &mut s,
        CODE_VALIDATION,
        INVALID_PARAMS,
        vec![
            (
                "wall.set",
                json!({"id": rect, "height": 5}),
                "is not a wall",
            ),
            (
                "wall.set",
                json!({"id": grade, "height": 5}),
                "is not a wall",
            ),
        ],
    );
    refused_as(
        &mut s,
        CODE_VALIDATION,
        vec![
            (
                "grade.set",
                json!({"id": rect, "a": [1, 1]}),
                "is not a grade object",
            ),
            ("grade.get", json!({"id": rect}), "is not a grade object"),
            ("section.set", json!({"id": rect}), "is not a section line"),
        ],
    );
}

#[test]
fn texture_bed_methods_refuse_input_they_do_not_make() {
    let mut s = Session::with_sequential_ids();
    let rect = add(
        &mut s,
        json!({"kind": "rect", "min": [0, 0], "max": [10, 10]}),
    );
    let square = json!([[0, 0], [4000, 0], [4000, 4000], [0, 4000]]);
    let bed = ok(&mut s, "bed.add", json!({"boundary": square}))["id"].clone();
    let add_with = |k: &str, v: Value| {
        let mut p = json!({"boundary": square});
        p[k] = v;
        p
    };
    refused(
        &mut s,
        vec![
            (
                "bed.add",
                add_with("layer", json!(5)),
                "'layer' must be a layer ID",
            ),
            (
                "bed.add",
                add_with("class", json!(5)),
                "'class' must be a class ID",
            ),
            (
                "bed.add",
                add_with("keep_source", json!("yes")),
                "'keep_source' must be true or false",
            ),
            (
                "bed.add",
                add_with("own_mapping", json!("yes")),
                "'own_mapping' must be true or false",
            ),
            (
                "bed.add",
                add_with("tile_size", json!("big")),
                "'tile_size' must be a number",
            ),
            (
                "bed.add",
                add_with("rotation", json!("turn")),
                "'rotation' must be a number",
            ),
            (
                "bed.add",
                add_with("offset", json!([1])),
                "'offset' must be [x, y]",
            ),
            ("bed.add", json!({"boundary": 5}), "bad boundary:"),
            (
                "bed.add",
                json!({"from": 5}),
                "'from' must be an object ID or a list of IDs",
            ),
            ("bed.add", json!({"from": []}), "'from' has no IDs"),
            ("bed.add", json!({}), "give either 'boundary' or 'from'"),
            (
                "bed.add",
                add_with("bogus", json!(1)),
                "unknown parameter 'bogus'",
            ),
            (
                "bed.set",
                json!({"id": bed, "bogus": 1}),
                "unknown parameter 'bogus'",
            ),
            (
                "bed.set",
                json!({"id": bed, "boundary": 5}),
                "bad boundary:",
            ),
            ("bed.get", json!({}), "missing 'id': a texture bed"),
            (
                "bed.list",
                json!({"site": 5}),
                "'site' must be a site model ID",
            ),
        ],
    );
    refused_as(
        &mut s,
        CODE_VALIDATION,
        vec![
            (
                "bed.add",
                json!({"boundary": square, "own_mapping": false, "tile_size": 500}),
                "own_mapping false uses the mapping",
            ),
            ("bed.set", json!({"id": rect}), "is not a texture bed"),
        ],
    );
    refused_as(
        &mut s,
        CODE_NOT_FOUND,
        vec![("bed.list", json!({"site": rect}), "is not a site model")],
    );
}
