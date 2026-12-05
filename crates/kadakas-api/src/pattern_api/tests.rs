use super::*;
use kadakas_core::uid::AsUid;

fn ok(s: &mut Session, method: &str, params: Value) -> Value {
    s.handle(method, params)
        .unwrap_or_else(|e| panic!("{method}: {}", e.message))
}

fn fail(s: &mut Session, method: &str, params: Value) -> (i64, String) {
    let e = s.handle(method, params).unwrap_err();
    (e.code, e.message)
}

fn add(s: &mut Session, shape: Value) -> Value {
    ok(
        s,
        "execute",
        json!({"command": {"op": "add_object", "shape": shape}}),
    )["created"][0]
        .clone()
}

fn rect(w: i64, h: i64) -> Value {
    json!([[0, 0], [w, 0], [w, h], [0, h]])
}

fn style(s: &mut Session, bond: &str) -> Value {
    ok(
        s,
        "hardscape_style.create",
        json!({"name": "Pavers", "thickness": 80,
            "joints": {"kind": bond, "unit_length": 200, "unit_width": 100, "spacing": 5}}),
    )["id"]
        .clone()
}

#[test]
fn layout_of_a_region_with_a_hole_and_paging() {
    let mut s = Session::with_sequential_ids();
    let r = ok(
        &mut s,
        "unit_pattern.layout",
        json!({"region": {"outline": rect(2050, 1050),
            "holes": [[[405, 210], [815, 210], [815, 630], [405, 630]]]},
            "pattern": {"bond": "stack", "unit_length": 200, "unit_width": 100, "gap": 5},
            "origin": [0, 0], "limit": 10}),
    );
    let sum = &r["summary"];
    assert_eq!(
        sum["order_units"],
        sum["whole_units"].as_u64().unwrap() + sum["cut_units"].as_u64().unwrap()
    );
    // The hole covers 3 x 4 cells. The middle column of 4 units is gone, and the columns on each
    // side lose a few mm and become 8 cut units. 100 - 12 = 88 whole units remain.
    assert_eq!(sum["whole_units"], 88);
    assert_eq!(sum["cut_units"], 8);
    assert_eq!(r["units_total"], 96);
    assert_eq!(r["units"].as_array().unwrap().len(), 10);
    assert_eq!(r["next_offset"], 10);
    assert!(r["gaps_total"].as_u64().unwrap() > 10);
    // The next page continues.
    let r2 = ok(
        &mut s,
        "unit_pattern.layout",
        json!({"region": {"outline": rect(2050, 1050)},
            "pattern": {"bond": "stack", "unit_length": 200, "unit_width": 100, "gap": 5},
            "origin": [0, 0], "include": ["units"], "offset": 95, "limit": 10}),
    );
    assert_eq!(r2["units"].as_array().unwrap().len(), 5);
    assert!(r2["next_offset"].is_null());
    assert!(r2.get("gaps").is_none());
}

#[test]
fn layout_errors_are_clear() {
    let mut s = Session::with_sequential_ids();
    let (c, m) = fail(&mut s, "unit_pattern.layout", json!({}));
    assert_eq!(c, -32602);
    assert!(m.contains("id, region"));
    let (_, m) = fail(
        &mut s,
        "unit_pattern.layout",
        json!({"region": {"outline": rect(1000, 1000)}}),
    );
    assert!(m.contains("unit_length"));
    let (_, m) = fail(
        &mut s,
        "unit_pattern.layout",
        json!({"region": {"outline": rect(1000, 1000)}, "pattern": {"unit_length": 200, "unit_width": 100, "bond": "zigzag"}}),
    );
    assert!(m.contains("bond"));
    let (_, m) = fail(
        &mut s,
        "unit_pattern.layout",
        json!({"region": {"outline": rect(1000, 1000)}, "pattern": {"unit_length": 200, "unit_width": 100}, "align_to_edge": 9}),
    );
    assert!(m.contains("edge 9"));
    // More than a million units.
    let (c, m) = fail(
        &mut s,
        "unit_pattern.layout",
        json!({"region": {"outline": rect(200_000, 150_000)}, "pattern": {"unit_length": 200, "unit_width": 100, "gap": 5}}),
    );
    assert_eq!(c, kadakas_core_limit_code());
    assert!(m.contains("units") && m.contains("limit"), "{m}");
    let (_, m) = fail(
        &mut s,
        "unit_pattern.layout",
        json!({"region": {"outline": rect(1000, 1000)}, "pattern": {"unit_length": 200, "unit_width": 100}, "include": ["tiles"]}),
    );
    assert!(m.contains("include"));
    let (_, m) = fail(
        &mut s,
        "unit_pattern.layout",
        json!({"id": "00000000-0000-0000-0000-0000000000ff"}),
    );
    assert!(m.contains("does not exist"));
}

fn kadakas_core_limit_code() -> i64 {
    crate::errors::CODE_LIMIT
}

#[test]
fn hardscape_with_style_origin_edge_and_report() {
    let mut s = Session::with_sequential_ids();
    let st = style(&mut s, "stack");
    let h = ok(
        &mut s,
        "hardscape.add",
        json!({"boundary": rect(2050, 1050), "style": st, "origin": [0, 0],
            "holes": [[[405, 210], [815, 210], [815, 630], [405, 630]]]}),
    )["id"]
        .clone();
    let rep = ok(&mut s, "report.unit_pattern", json!({"waste_percent": 5}));
    let row = &rep["rows"][0];
    assert_eq!(row["id"], h);
    assert_eq!(row["whole_units"], 88);
    assert_eq!(row["cut_units"], 8);
    assert_eq!(row["order_units"], 96);
    assert_eq!(row["order_units_with_waste"], 101); // ceil(96 * 1.05)
    assert_eq!(rep["totals"]["order_units_with_waste"], 101);
    // Without waste_percent there is no waste.
    let rep = ok(&mut s, "report.unit_pattern", json!({}));
    assert!(rep["rows"][0]["order_units_with_waste"].is_null());
    // A shifted origin cuts units at the edges. Area laid + gaps = region minus holes.
    ok(&mut s, "hardscape.set", json!({"id": h, "origin": [50, 0]}));
    let row = ok(&mut s, "report.unit_pattern", json!({}))["rows"][0].clone();
    assert!(row["cut_units"].as_u64().unwrap() > 0);
    let laid = row["area_laid_m2"].as_f64().unwrap() + row["gap_area_m2"].as_f64().unwrap();
    assert!((laid - row["region_area_m2"].as_f64().unwrap()).abs() < 1e-9);
    // Slivers: a share of 1 makes every cut unit a sliver.
    let row = ok(&mut s, "report.unit_pattern", json!({"sliver_share": 1.0}))["rows"][0].clone();
    assert_eq!(row["slivers"], row["cut_units"]);
    // Clearing the origin and the hole; align_to_edge turns the pattern.
    ok(
        &mut s,
        "hardscape.set",
        json!({"id": h, "origin": null, "holes": null}),
    );
    ok(
        &mut s,
        "hardscape.set",
        json!({"id": h, "align_to_edge": 1}),
    );
    let o = ok(&mut s, "objects.get", json!({"id": h}));
    assert_eq!(o["data"]["hardscape"]["angle"], 90.0);
    assert_eq!(o["data"]["hardscape"]["origin"], json!([2050.0, 0.0]));
    assert!(
        o["data"]["hardscape"]["holes"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    // report.hardscape carries the block, and the holes show in the plan area.
    let rep = ok(&mut s, "report.hardscape", json!({}));
    assert!(rep["rows"][0]["pattern"]["whole_units"].as_u64().unwrap() > 90);
    assert_eq!(rep["rows"][0]["holes"], 0);
    let rep = ok(&mut s, "report.hardscape", json!({"pattern": false}));
    assert!(rep["rows"][0].get("pattern").is_none());
    // A hole outside the outline is refused.
    let (_, m) = fail(
        &mut s,
        "hardscape.set",
        json!({"id": h, "holes": [[[5000, 5000], [5100, 5000], [5100, 5100]]]}),
    );
    assert!(m.contains("not inside"), "{m}");
}

#[test]
fn hardscape_holes_change_the_area_and_survive_moving() {
    let mut s = Session::with_sequential_ids();
    let h = ok(
        &mut s,
        "hardscape.add",
        json!({"boundary": rect(4000, 4000),
            "holes": [[[1000, 1000], [2000, 1000], [2000, 2000], [1000, 2000]]]}),
    )["id"]
        .clone();
    let rep = ok(&mut s, "report.hardscape", json!({}));
    let q = &rep["rows"][0];
    assert!((q["plan_area_m2"].as_f64().unwrap() - 15.0).abs() < 1e-9);
    assert_eq!(q["holes"], 1);
    assert!((q["holes_area_m2"].as_f64().unwrap() - 1.0).abs() < 1e-9);
    // 16 m outline + 4 m round the hole.
    assert!((q["perimeter_m"].as_f64().unwrap() - 20.0).abs() < 1e-6);
    ok(
        &mut s,
        "execute",
        json!({"command": {"op": "move_objects", "ids": [h], "delta": [100, 200]}}),
    );
    let o = ok(&mut s, "objects.get", json!({"id": h}));
    assert_eq!(
        o["data"]["hardscape"]["holes"][0][0],
        json!([1100.0, 1200.0])
    );
}

#[test]
fn to_objects_makes_a_group_in_one_undo_step() {
    let mut s = Session::with_sequential_ids();
    let st = style(&mut s, "running_bond");
    let h = ok(
        &mut s,
        "hardscape.add",
        json!({"boundary": rect(1025, 420), "style": st, "origin": [0, 0]}),
    )["id"]
        .clone();
    let before = ok(&mut s, "document.summary", json!({}));
    let r = ok(
        &mut s,
        "unit_pattern.to_objects",
        json!({"id": h, "include": ["units", "gaps"], "name": "Paving"}),
    );
    let units = r["units"].as_u64().unwrap();
    assert!(units >= 20 && r["gaps"].as_u64().unwrap() > 0);
    assert_eq!(
        r["objects"].as_u64().unwrap(),
        units + r["gaps"].as_u64().unwrap()
    );
    assert!(r["group"].is_string());
    ok(&mut s, "undo", json!({}));
    let after = ok(&mut s, "document.summary", json!({}));
    assert_eq!(before["object_count"], after["object_count"]);
    assert_eq!(
        after["object_count"], 1,
        "one undo removes the group and all objects"
    );
    // Units only, no group.
    let r = ok(
        &mut s,
        "unit_pattern.to_objects",
        json!({"id": h, "group": false}),
    );
    assert!(r["group"].is_null() && r["gaps"] == 0);
    let (_, m) = fail(
        &mut s,
        "unit_pattern.to_objects",
        json!({"region": {"outline": rect(100_000, 100_000)}, "pattern": {"unit_length": 200, "unit_width": 100}}),
    );
    assert!(m.contains("units"), "{m}");
}

#[test]
fn from_shapes_turns_nested_outlines_into_a_hardscape_with_holes() {
    let mut s = Session::with_sequential_ids();
    let st = style(&mut s, "stack");
    let mut ids = Vec::new();
    for pts in [
        rect(20_000, 10_000),
        json!([[5000, 3000], [8000, 3000], [8000, 6000], [5000, 6000]]),
        // An island inside the island is a hardscape again.
        json!([[6000, 4000], [7000, 4000], [7000, 5000], [6000, 5000]]),
        // A second lot far away.
        json!([[30000, 0], [40000, 0], [40000, 5000], [30000, 5000]]),
    ] {
        ids.push(add(
            &mut s,
            json!({"kind": "polyline", "points": pts, "closed": true}),
        ));
    }
    let dry = ok(
        &mut s,
        "hardscape.from_shapes",
        json!({"ids": ids, "style": st, "dry_run": true}),
    );
    assert_eq!(dry["created"].as_array().unwrap().len(), 3);
    assert_eq!(dry["holes"].as_array().unwrap().len(), 1);
    let r = ok(
        &mut s,
        "hardscape.from_shapes",
        json!({"ids": ids, "style": st, "delete_source": true}),
    );
    assert_eq!(r["created"][0]["holes"], 1);
    assert_eq!(r["created"].as_array().unwrap().len(), 3);
    let rep = ok(&mut s, "report.hardscape", json!({}));
    assert_eq!(rep["rows"].as_array().unwrap().len(), 3);
    let areas: Vec<f64> = rep["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["plan_area_m2"].as_f64().unwrap())
        .collect();
    assert!(
        areas.iter().any(|a| (a - (200.0 - 9.0)).abs() < 1e-9),
        "{areas:?}"
    );
    // Sources are gone; one undo brings them back.
    let count = |s: &mut Session| {
        ok(s, "document.summary", json!({}))["object_count"]
            .as_u64()
            .unwrap()
    };
    assert_eq!(count(&mut s), 3);
    ok(&mut s, "undo", json!({}));
    assert_eq!(count(&mut s), 4);
    // Without holes, shapes inside others would make hardscapes that overlap: they are left out.
    let r = ok(
        &mut s,
        "hardscape.from_shapes",
        json!({"ids": ids, "holes_from_inner": false}),
    );
    assert_eq!(r["created"].as_array().unwrap().len(), 2);
    assert_eq!(r["skipped"].as_array().unwrap().len(), 2);
    assert!(
        r["skipped"][0]["reason"]
            .as_str()
            .unwrap()
            .contains("overlaps")
    );
    // Wrong kinds are skipped with a reason.
    let h = r["created"][0]["id"].as_uid().unwrap();
    let r = ok(&mut s, "hardscape.from_shapes", json!({"ids": [h]}));
    assert_eq!(r["created"].as_array().unwrap().len(), 0);
    assert!(r["skipped"][0]["reason"].as_str().unwrap().contains("area"));
    let (_, m) = fail(&mut s, "hardscape.from_shapes", json!({"ids": []}));
    assert!(m.contains("select"));
    let (_, m) = fail(
        &mut s,
        "hardscape.from_shapes",
        json!({"ids": ids, "bogus": 1}),
    );
    assert!(m.contains("bogus"));
}

#[test]
fn any_closed_shape_works_and_csv_has_rows() {
    let mut s = Session::with_sequential_ids();
    let c = add(
        &mut s,
        json!({"kind": "circle", "center": [0, 0], "radius": 1000}),
    );
    let r = ok(
        &mut s,
        "unit_pattern.layout",
        json!({"id": c, "pattern": {"unit_length": 200, "unit_width": 100, "gap": 4, "bond": "herringbone"},
            "include": ["units"], "limit": 1}),
    );
    let area = r["summary"]["region_area_m2"].as_f64().unwrap();
    assert!((area - std::f64::consts::PI).abs() < 0.01);
    assert!(r["summary"]["cut_units"].as_u64().unwrap() > 10);
    let line = add(&mut s, json!({"kind": "line", "a": [0, 0], "b": [100, 0]}));
    let (_, m) = fail(
        &mut s,
        "unit_pattern.layout",
        json!({"id": line, "pattern": {"unit_length": 200, "unit_width": 100}}),
    );
    assert!(m.contains("cannot be filled"), "{m}");
    let st = style(&mut s, "basket_weave");
    ok(
        &mut s,
        "hardscape.add",
        json!({"boundary": rect(1000, 1000), "style": st}),
    );
    let rep = ok(
        &mut s,
        "report.unit_pattern",
        json!({"format": "csv", "waste_percent": 10}),
    );
    let csv = rep["csv"].as_str().unwrap();
    assert!(csv.lines().next().unwrap().contains("Whole units"));
    assert_eq!(csv.lines().count(), 2);
    // An explicit id that is not a pattern object gives an error row.
    let rep = ok(&mut s, "report.unit_pattern", json!({"ids": [line]}));
    assert!(rep["rows"][0]["error"].is_string());
    let (_, m) = fail(&mut s, "report.unit_pattern", json!({"waste_percent": 500}));
    assert!(m.contains("waste_percent"));
    let (_, m) = fail(&mut s, "report.unit_pattern", json!({"sliver_share": 2}));
    assert!(m.contains("sliver_share"));
}

#[test]
fn presets_and_modules_work_as_patterns_and_in_styles() {
    let mut s = Session::with_sequential_ids();
    let hex = ok(
        &mut s,
        "unit_pattern.module_preset",
        json!({"preset": "hexagon", "across_flats": 200}),
    );
    let pattern = hex["pattern"].clone();
    assert_eq!(pattern["kind"], "module");
    let region = json!({"outline": rect(3000, 2000)});
    let r = ok(
        &mut s,
        "unit_pattern.layout",
        json!({"region": region, "pattern": {"kind": "module", "units": pattern["units"], "a": pattern["a"], "b": pattern["b"], "gap": 4}, "include": ["units"], "limit": 2}),
    );
    assert_eq!(r["summary"]["bond"], "module");
    assert!(
        r["summary"]["unit_length_mm"].is_null()
            && r["summary"]["unit_area_m2"].as_f64().unwrap() > 0.03
    );
    assert_eq!(r["summary"]["by_unit"][0]["name"], "hexagon");
    assert_eq!(r["units"][0]["kind"], "hexagon");
    // A preset inside the pattern, with its numbers.
    let r = ok(
        &mut s,
        "unit_pattern.layout",
        json!({"region": region, "pattern": {"preset": "i_shape", "length": 200, "width": 165, "notch": 25, "gap": 4}, "include": ["gaps"], "limit": 1}),
    );
    assert!(r["gaps_total"].as_u64().unwrap() > 50);
    // Presets: errors.
    for (params, word) in [
        (json!({}), "preset"),
        (json!({"preset": "pentagon"}), "one of hexagon"),
        (json!({"preset": "hexagon"}), "needs"),
        (
            json!({"preset": "hexagon", "side": 100, "across_flats": 100}),
            "not both",
        ),
        (
            json!({"preset": "hexagon", "side": 100, "bogus": 1}),
            "bogus",
        ),
        (json!({"preset": "i_shape", "notch": 500}), "notch"),
    ] {
        let (_, m) = fail(&mut s, "unit_pattern.module_preset", params);
        assert!(m.contains(word), "{m}");
    }
    ok(
        &mut s,
        "unit_pattern.module_preset",
        json!({"preset": "octagon_square", "side": 100}),
    );
    // Module errors in a pattern.
    for (pat, word) in [
        (json!({"kind": "module"}), "units"),
        (
            json!({"kind": "module", "units": [], "a": [1, 0], "b": [0, 1]}),
            "at least one",
        ),
        (
            json!({"kind": "module", "units": pattern["units"], "a": [100]}),
            "[x, y]",
        ),
        (
            json!({"kind": "module", "units": pattern["units"], "b": [0, 100]}),
            "'a'",
        ),
        (json!({"preset": "nope"}), "no preset"),
    ] {
        let (_, m) = fail(
            &mut s,
            "unit_pattern.layout",
            json!({"region": region, "pattern": pat}),
        );
        assert!(m.contains(word), "{pat}: {m}");
    }
    // A module as the joints of a style.
    ok(
        &mut s,
        "hardscape_style.create",
        json!({"name": "Hex", "joints": {"kind": "module", "units": pattern["units"], "a": pattern["a"], "b": pattern["b"], "spacing": 4}}),
    );
    let h = ok(
        &mut s,
        "hardscape.add",
        json!({"boundary": rect(3000, 2000), "style": "Hex"}),
    )["id"]
        .clone();
    let rep = ok(&mut s, "report.unit_pattern", json!({"ids": [h]}));
    assert_eq!(rep["rows"][0]["bond"], "module");
    assert!(rep["totals"]["by_unit"][0]["whole_units"].as_u64().unwrap() > 50);
    // A module that overlaps itself is refused when the style is made.
    let (_, m) = fail(
        &mut s,
        "hardscape_style.create",
        json!({"name": "Bad", "joints": {"kind": "module", "units": pattern["units"], "a": [10, 0], "b": [0, 10], "spacing": 0}}),
    );
    assert!(
        m.contains("larger than the lattice cell") || m.contains("overlap"),
        "{m}"
    );
}

#[test]
fn modules_from_shapes_and_from_a_block() {
    let mut s = Session::with_sequential_ids();
    let a = add(
        &mut s,
        json!({"kind": "polyline", "closed": true, "points": rect(100, 100)}),
    );
    let b = add(
        &mut s,
        json!({"kind": "rect", "min": [100, 0], "max": [200, 100]}),
    );
    let m = ok(
        &mut s,
        "unit_pattern.module_from_shapes",
        json!({"ids": [a, b], "names": ["x", "y"]}),
    );
    assert_eq!(m["pattern"]["units"][1]["name"], "y");
    assert!(m["note"].as_str().unwrap().contains("stack"));
    // The selection is the default.
    s.selection = vec![a.as_uid().map(ObjectId).unwrap()];
    let m = ok(
        &mut s,
        "unit_pattern.module_from_shapes",
        json!({"a": [150, 0], "b": [0, 150]}),
    );
    assert!(m["note"].is_null());
    for (params, word) in [
        (json!({"ids": []}), "select"),
        (json!({"ids": [a, b], "names": ["one"]}), "one name"),
        (json!({"ids": [a], "a": [1, 0]}), "both"),
        (
            json!({"ids": ["00000000-0000-0000-0000-0000000000ff"]}),
            "does not exist",
        ),
    ] {
        let (_, msg) = fail(&mut s, "unit_pattern.module_from_shapes", params);
        assert!(msg.contains(word), "{msg}");
    }
    // A block of a file.
    let dir = std::env::temp_dir().join(format!("kadakas-block-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("m.dxf");
    let dxf = "0\nSECTION\n2\nBLOCKS\n0\nBLOCK\n8\n0\n2\nM\n70\n0\n10\n0\n20\n0\n0\nLWPOLYLINE\n8\nONE\n90\n4\n70\n1\n10\n0\n20\n0\n10\n100\n20\n0\n10\n100\n20\n100\n10\n0\n20\n100\n0\nENDBLK\n0\nENDSEC\n0\nSECTION\n2\nENTITIES\n0\nENDSEC\n0\nEOF\n";
    std::fs::write(&path, dxf).unwrap();
    let m = ok(
        &mut s,
        "unit_pattern.module_from_block",
        json!({"path": path, "block": "M"}),
    );
    assert_eq!(m["pattern"]["units"][0]["name"], "ONE");
    for (params, word) in [
        (json!({"block": "M"}), "path"),
        (json!({"path": path}), "block"),
        (json!({"path": path, "block": "Z"}), "no block"),
        (json!({"path": path, "block": "M", "extra": 1}), "extra"),
        (
            json!({"path": dir.join("missing.dxf"), "block": "M"}),
            "missing",
        ),
    ] {
        let (_, msg) = fail(&mut s, "unit_pattern.module_from_block", params);
        assert!(msg.contains(word), "{msg}");
    }
    // A limit of the session on the size of the file.
    s.set_limits(crate::SessionLimits {
        import_text_bytes: 10,
        ..Default::default()
    });
    let (code, msg) = fail(
        &mut s,
        "unit_pattern.module_from_block",
        json!({"path": path, "block": "M"}),
    );
    assert_eq!(code, kadakas_core_limit_code());
    assert!(msg.contains("limit"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn session_limits_bound_the_pattern_work_and_errors_are_rows() {
    let mut s = Session::with_sequential_ids();
    ok(
        &mut s,
        "hardscape_style.create",
        json!({"name": "Big", "joints": {"kind": "stack", "unit_length": 200, "unit_width": 100, "spacing": 5}}),
    );
    let h = ok(
        &mut s,
        "hardscape.add",
        json!({"boundary": rect(20000, 10000), "style": "Big"}),
    )["id"]
        .clone();
    s.set_limits(crate::SessionLimits {
        pattern_units: 1000,
        ..Default::default()
    });
    let rep = ok(&mut s, "report.unit_pattern", json!({}));
    assert!(rep["rows"][0]["error"].as_str().unwrap().contains("limit"));
    assert_eq!(rep["totals"]["complete"], false);
    let hs = ok(&mut s, "report.hardscape", json!({}));
    assert!(hs["rows"][0]["pattern"]["error"].is_string());
    assert_eq!(hs["totals"]["pattern"]["errors"], 1);
    let (c, _) = fail(&mut s, "unit_pattern.layout", json!({"id": h}));
    assert_eq!(c, kadakas_core_limit_code());
    // The strict limits are lower than the default ones.
    assert!(
        crate::SessionLimits::strict().pattern_units
            < crate::SessionLimits::default().pattern_units
    );
    // report.hardscape: options are checked.
    let (_, m) = fail(&mut s, "report.hardscape", json!({"sliver_share": 5}));
    assert!(m.contains("sliver_share"));
    // visible_only, the options of the count, csv.
    s.set_limits(Default::default());
    let rep = ok(
        &mut s,
        "report.unit_pattern",
        json!({"visible_only": true, "trim": 0, "min_width": 50, "unfillable_share": 0.1, "exclude_unfillable": true, "format": "csv"}),
    );
    assert_eq!(rep["totals"]["complete"], true);
    for (params, word) in [
        (json!({"trim": 500}), "trim"),
        (json!({"min_width": -1}), "min_width"),
        (json!({"unfillable_share": 2}), "unfillable_share"),
        (json!({"gap_length": "yes"}), "gap_length"),
        (json!({"visible_only": 3}), "visible_only"),
    ] {
        let (_, m) = fail(&mut s, "report.unit_pattern", params);
        assert!(m.contains(word), "{m}");
    }
    let oct = ok(
        &mut s,
        "unit_pattern.module_preset",
        json!({"preset": "octagon_square", "side": 100}),
    )["pattern"]
        .clone();
    let h = ok(
        &mut s,
        "hardscape.add",
        json!({"boundary": rect(3000, 2000)}),
    )["id"]
        .clone();
    let rep = ok(
        &mut s,
        "report.unit_pattern",
        json!({"ids": [h], "pattern": {"kind": "module", "units": oct["units"], "a": oct["a"], "b": oct["b"], "gap": 3}, "format": "csv"}),
    );
    let csv = rep["csv"].as_str().unwrap();
    assert!(
        csv.contains("octagon") && csv.contains("square") && csv.contains("all"),
        "{csv}"
    );
}

#[test]
fn totals_never_add_different_products_together() {
    let mut s = Session::with_sequential_ids();
    for (name, l, w) in [("Small", 200, 100), ("Big", 300, 150)] {
        ok(
            &mut s,
            "hardscape_style.create",
            json!({"name": name, "joints": {"kind": "stack", "unit_length": l, "unit_width": w, "spacing": 5}}),
        );
    }
    for (style, n) in [("Small", 2), ("Big", 1)] {
        for k in 0..n {
            ok(
                &mut s,
                "hardscape.add",
                json!({"boundary": [[k * 10000, 0], [k * 10000 + 3050, 0], [k * 10000 + 3050, 2050], [k * 10000, 2050]], "style": style, "origin": [k * 10000, 0]}),
            );
        }
    }
    let rep = ok(&mut s, "report.unit_pattern", json!({}));
    let by: Vec<(String, String, u64)> = rep["totals"]["by_unit"]
        .as_array()
        .unwrap()
        .iter()
        .map(|u| {
            (
                u["pattern"].as_str().unwrap().to_string(),
                u["name"].as_str().unwrap().to_string(),
                u["whole_units"].as_u64().unwrap(),
            )
        })
        .collect();
    assert_eq!(by.len(), 2, "{by:?}");
    assert!(
        by.iter()
            .any(|(p, n, w)| p == "Small" && n == "200x100" && *w > 0)
    );
    assert!(by.iter().any(|(p, n, _)| p == "Big" && n == "300x150"));
    // The same style twice is one line: the units of two lots of the same stone are added.
    let small = by.iter().find(|(p, _, _)| p == "Small").unwrap().2;
    let one = rep["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["name"] == "Small")
        .unwrap()["whole_units"]
        .as_u64()
        .unwrap();
    assert_eq!(small, 2 * one);
    assert_eq!(rep["totals"]["mixed_products"], true);
    // The lower bound is kept per unit type and rounds up per type.
    for u in rep["totals"]["by_unit"].as_array().unwrap() {
        assert!(u["order_units_min"].as_u64().unwrap() >= u["whole_units"].as_u64().unwrap());
    }
    // A pattern given in the call is one product.
    let rep = ok(
        &mut s,
        "report.unit_pattern",
        json!({"pattern": {"unit_length": 200, "unit_width": 100, "gap": 5}}),
    );
    assert_eq!(rep["totals"]["by_unit"].as_array().unwrap().len(), 1);
    assert_eq!(rep["totals"]["by_unit"][0]["pattern"], "custom");
    assert_eq!(rep["totals"]["mixed_products"], false);
}

#[test]
fn waste_per_product_and_products_by_style_id() {
    let mut s = Session::with_sequential_ids();
    let a = ok(
        &mut s,
        "hardscape_style.create",
        json!({"name": "Grey", "joints": {"kind": "stack", "unit_length": 200, "unit_width": 100, "spacing": 5}}),
    )["id"]
        .clone();
    let b = ok(
        &mut s,
        "hardscape_style.create",
        json!({"name": "Red", "joints": {"kind": "stack", "unit_length": 200, "unit_width": 100, "spacing": 5}}),
    )["id"]
        .clone();
    for style in [&a, &b] {
        ok(
            &mut s,
            "hardscape.add",
            json!({"boundary": rect(2050, 1050), "style": style, "origin": [0, 0]}),
        );
    }
    let rep = ok(&mut s, "report.unit_pattern", json!({"waste_percent": 10}));
    let by = rep["totals"]["by_unit"].as_array().unwrap();
    // The same size, two styles: two products, each with its own waste.
    assert_eq!(by.len(), 2, "{by:?}");
    for u in by {
        assert_eq!(u["name"], "200x100");
        assert_eq!(u["order_units"], 100);
        assert_eq!(u["order_units_with_waste"], 110);
        assert!(u["pattern_id"].is_string());
    }
    assert_ne!(by[0]["pattern_id"], by[1]["pattern_id"]);
    // The rows have it too, and the same call without waste has none.
    assert_eq!(rep["rows"][0]["by_unit"][0]["order_units_with_waste"], 110);
    let rep = ok(&mut s, "report.unit_pattern", json!({}));
    assert!(rep["totals"]["by_unit"][0]["order_units_with_waste"].is_null());
    // The joint warning is in the summary, and the option is checked.
    let r = ok(
        &mut s,
        "unit_pattern.layout",
        json!({"region": {"outline": rect(3000, 2000)}, "pattern": {"bond": "basket_weave", "unit_length": 200, "unit_width": 100, "gap": 5}, "include": [], "limit": 0}),
    );
    assert!(
        r["summary"]["joint_warning"]
            .as_str()
            .unwrap()
            .contains("7.5")
    );
    let r = ok(
        &mut s,
        "unit_pattern.layout",
        json!({"region": {"outline": rect(3000, 2000)}, "pattern": {"bond": "basket_weave", "unit_length": 200, "unit_width": 100, "gap": 5}, "include": [], "max_extra_joint_mm": 5}),
    );
    assert!(r["summary"]["joint_warning"].is_null());
    let (_, m) = fail(
        &mut s,
        "unit_pattern.layout",
        json!({"region": {"outline": rect(3000, 2000)}, "pattern": {"unit_length": 200, "unit_width": 100}, "max_extra_joint_mm": -1}),
    );
    assert!(m.contains("max_extra_joint_mm"));
}

#[test]
fn every_call_sets_the_unit_limit_that_the_drawings_of_patterns_use() {
    // Sheets, PDF and SVG are drawn on the thread of the call, with the limit of the session.
    let mut s = Session::with_sequential_ids();
    s.set_limits(crate::SessionLimits {
        pattern_units: 1234,
        ..Default::default()
    });
    ok(&mut s, "document.summary", json!({}));
    assert_eq!(kadakas_core::hardscape::draw::pattern_units(), 1234);
    s.set_limits(Default::default());
    ok(&mut s, "document.summary", json!({}));
    assert_eq!(
        kadakas_core::hardscape::draw::pattern_units(),
        crate::SessionLimits::default().pattern_units
    );
}

#[test]
fn to_objects_takes_the_layer_the_class_and_the_name_that_the_call_gives() {
    let mut s = Session::with_sequential_ids();
    ok(
        &mut s,
        "execute",
        json!({"command": {"op": "add_layer", "name": "Paving"}}),
    );
    ok(
        &mut s,
        "execute",
        json!({"command": {"op": "add_class", "name": "Stone"}}),
    );
    // A module (a preset) tags every unit with the name of its type.
    let r = ok(
        &mut s,
        "unit_pattern.to_objects",
        json!({"region": {"outline": rect(1500, 1500)},
            "pattern": {"preset": "hexagon", "side": 200, "gap": 4},
            "include": ["units", "gaps"], "layer": "paving", "class": "STONE", "name": "Hexes"}),
    );
    assert!(r["group"].is_string());
    assert!(r["units"].as_u64().unwrap() > 5 && r["gaps"].as_u64().unwrap() > 5);
    let listed = ok(
        &mut s,
        "objects.list",
        json!({"layer": "Paving", "class": "Stone"}),
    );
    let listed = listed.as_array().unwrap();
    // The units, the gap lines and the group: all on the layer and the class.
    assert!(listed.len() as u64 > r["objects"].as_u64().unwrap());
    let ids: Vec<Value> = listed.iter().map(|o| o["id"].clone()).collect();
    let tagged = ids
        .iter()
        .filter(|id| ok(&mut s, "objects.get", json!({"id": id}))["data"]["unit_type"].is_string())
        .count();
    assert!(tagged > 0, "the units of a module carry their type");
}

#[test]
fn the_gaps_alone_are_paged_and_the_counts_alone_have_no_next_page() {
    let mut s = Session::with_sequential_ids();
    let pattern = json!({"bond": "stack", "unit_length": 200, "unit_width": 100, "gap": 5});
    let region = json!({"outline": rect(1000, 500)});
    let all = ok(
        &mut s,
        "unit_pattern.layout",
        json!({"region": region, "pattern": pattern, "origin": [0, 0], "include": ["gaps"]}),
    );
    assert!(all.get("units").is_none());
    let total = all["gaps_total"].as_u64().unwrap();
    assert!(total > 6 && all["next_offset"].is_null());
    let page = ok(
        &mut s,
        "unit_pattern.layout",
        json!({"region": region, "pattern": pattern, "origin": [0, 0], "include": ["gaps"],
            "offset": 2, "limit": 3}),
    );
    assert_eq!(page["gaps"].as_array().unwrap().len(), 3);
    assert_eq!(page["next_offset"], 5);
    assert_eq!(page["gaps"][0], all["gaps"][2]);
    // limit 0: the counts only.
    let counts = ok(
        &mut s,
        "unit_pattern.layout",
        json!({"region": region, "pattern": pattern, "origin": [0, 0], "limit": 0}),
    );
    assert_eq!(counts["gaps"].as_array().unwrap().len(), 0);
    assert_eq!(counts["gaps_total"].as_u64().unwrap(), total);
    assert!(counts["next_offset"].is_null());
}

#[test]
fn a_region_in_a_joint_has_no_units_and_the_call_options_are_used() {
    let mut s = Session::with_sequential_ids();
    let stack = json!({"bond": "stack", "unit_length": 200, "unit_width": 100, "gap": 5});
    // A strip that lies in the joint between two columns of units: nothing to make.
    let joint = json!({"outline": [[203, 10], [207, 10], [207, 80], [203, 80]]});
    let r = ok(
        &mut s,
        "unit_pattern.layout",
        json!({"region": joint, "pattern": stack, "origin": [0, 0], "angle": 0}),
    );
    assert_eq!(r["units_total"], 0, "{r}");
    let (_, m) = fail(
        &mut s,
        "unit_pattern.to_objects",
        json!({"region": joint, "pattern": stack, "origin": [0, 0], "angle": 0}),
    );
    assert!(m.contains("no units"), "{m}");
    // The angle turns the pattern: a turned stack bond cuts more units in a rectangle.
    let room = json!({"outline": rect(2050, 1050)});
    let cut = |s: &mut Session, angle: f64| {
        ok(
            s,
            "unit_pattern.layout",
            json!({"region": room, "pattern": stack, "origin": [0, 0], "angle": angle, "include": []}),
        )["summary"]["cut_units"]
            .as_u64()
            .unwrap()
    };
    assert!(cut(&mut s, 30.0) > cut(&mut s, 0.0));
    // The tolerance of the region: corners closer than it are one corner.
    let r = ok(
        &mut s,
        "unit_pattern.layout",
        json!({"region": {"outline": [[0, 0], [2050, 0], [2050, 1050], [2050.2, 1050], [0, 1050]]},
               "pattern": stack, "origin": [0, 0], "tolerance": 0.5, "include": []}),
    );
    assert_eq!(r["summary"]["whole_units"], 100, "{r}");
    let (_, m) = fail(
        &mut s,
        "unit_pattern.layout",
        json!({"region": room, "pattern": stack, "tolerance": 0}),
    );
    assert!(m.contains("tolerance"), "{m}");
    // One subject: an object or a region.
    let h = ok(
        &mut s,
        "hardscape.add",
        json!({"boundary": rect(1000, 1000)}),
    )["id"]
        .clone();
    let (_, m) = fail(
        &mut s,
        "unit_pattern.layout",
        json!({"id": h, "region": room, "pattern": stack}),
    );
    assert!(m.contains("not both"), "{m}");
    let (_, m) = fail(&mut s, "unit_pattern.layout", json!({"pattern": stack}));
    assert!(m.contains("id") && m.contains("region"), "{m}");
}

#[test]
fn a_report_of_an_object_that_is_gone_has_an_error_row() {
    let mut s = Session::with_sequential_ids();
    let st = style(&mut s, "running_bond");
    let h = ok(
        &mut s,
        "hardscape.add",
        json!({"boundary": rect(2000, 1000), "style": st}),
    )["id"]
        .clone();
    let gone = "00000000-0000-0000-0000-0000000003e7";
    let r = ok(&mut s, "report.unit_pattern", json!({"ids": [h, gone]}));
    assert_eq!(r["rows"][1]["error"], "no such object", "{r}");
    assert_eq!(r["totals"]["errors"], 1, "{r}");
    // The good row is still counted.
    assert!(r["totals"]["order_units"].as_u64().unwrap_or(0) > 50, "{r}");
}

#[test]
fn a_pattern_with_an_unknown_field_or_tiny_units_is_refused() {
    let mut s = Session::with_sequential_ids();
    let room = json!({"outline": rect(2000, 1000)});
    let (_, m) = fail(
        &mut s,
        "unit_pattern.layout",
        json!({"region": room, "pattern": {"bond": "stack", "unit_length": 200, "unit_width": 100, "colour": "red"}}),
    );
    assert!(m.contains("colour"), "{m}");
    let (_, m) = fail(
        &mut s,
        "unit_pattern.layout",
        json!({"region": room, "pattern": {"bond": "stack", "unit_length": 0.001, "unit_width": 100}}),
    );
    assert!(m.contains("at least"), "{m}");
}

#[test]
fn every_pattern_method_checks_its_own_input_when_the_schema_is_skipped() {
    let mut s = Session::with_sequential_ids();
    let shape = add(
        &mut s,
        json!({"kind": "polyline", "closed": true, "points": rect(100, 100)}),
    );
    let line = add(&mut s, json!({"kind": "line", "a": [0, 0], "b": [10, 10]}));
    let region = json!({"outline": rect(1000, 1000)});
    let stack = json!({"bond": "stack", "unit_length": 200, "unit_width": 100, "gap": 5});
    let revision = s.editor.revision();
    let cases: Vec<(&str, Value, &str)> = vec![
        ("unit_pattern.layout", json!(5), "params must be an object"),
        ("unit_pattern.layout", json!({}), "give 'id' or 'region'"),
        (
            "unit_pattern.layout",
            json!({"region": 5, "pattern": stack}),
            "'region' must be {outline, holes?}",
        ),
        (
            "unit_pattern.layout",
            json!({"region": {}, "pattern": stack}),
            "the region needs an 'outline'",
        ),
        (
            "unit_pattern.layout",
            json!({"region": region, "pattern": 5}),
            "'pattern' must be an object",
        ),
        (
            "unit_pattern.layout",
            json!({"region": region, "pattern": {"bond": "stack", "unit_length": 200, "unit_width": 100, "gap": "wide"}}),
            "'gap' must be a number",
        ),
        (
            "unit_pattern.layout",
            json!({"region": region, "pattern": {"bond": "module", "units": 5, "a": [1, 0], "b": [0, 1]}}),
            "'units' must be [{name, outline}]",
        ),
        (
            "unit_pattern.layout",
            json!({"region": region, "pattern": {"bond": "generator", "generator": 5}}),
            "'generator' must be {label?, params?, units}",
        ),
        (
            "unit_pattern.layout",
            json!({"region": region, "pattern": {"bond": "generator", "types": 5}}),
            "a generator pattern takes types",
        ),
        (
            "unit_pattern.layout",
            json!({"region": region, "pattern": stack, "align_to_edge": "first"}),
            "'align_to_edge' must be a vertex number",
        ),
        (
            "unit_pattern.layout",
            json!({"region": region, "pattern": stack, "include": 5}),
            "'include' must be a list",
        ),
        (
            "unit_pattern.layout",
            json!({"region": region, "pattern": stack, "include": ["pieces"]}),
            "'include' has units and gaps, not 'pieces'",
        ),
        (
            "unit_pattern.layout",
            json!({"region": region, "pattern": stack, "exclude_unfillable": "yes"}),
            "'exclude_unfillable' must be true or false",
        ),
        (
            "unit_pattern.to_objects",
            json!({"region": region, "pattern": stack, "layer": 5}),
            "'layer' must be an ID",
        ),
        (
            "unit_pattern.to_objects",
            json!({"region": region, "pattern": stack, "class": 5}),
            "'class' must be an ID",
        ),
        ("unit_pattern.module_preset", json!({}), "give 'preset'"),
        (
            "unit_pattern.module_preset",
            json!({"preset": "hexagon", "colour": 1}),
            "unknown field 'colour'",
        ),
        (
            "unit_pattern.module_from_shapes",
            json!({"ids": [shape], "names": 5}),
            "'names' must be a list of text",
        ),
        (
            "unit_pattern.module_from_shapes",
            json!({"ids": [line]}),
            "object 0000",
        ),
        (
            "unit_pattern.module_from_block",
            json!({"block": "M"}),
            "give 'path' of a DXF file",
        ),
        (
            "unit_pattern.module_from_block",
            json!({"path": "m.dxf"}),
            "give the name of the 'block'",
        ),
        (
            "unit_pattern.module_from_block",
            json!({"path": "m.dxf", "block": "M", "extra": 1}),
            "unknown field 'extra'",
        ),
        (
            "report.unit_pattern",
            json!({"visible_only": "yes"}),
            "'visible_only' must be true or false",
        ),
    ];
    for (method, params, want) in cases {
        let shown = format!("{method} {params}");
        let m = s.dispatch(method, params).expect_err(&shown).message;
        assert!(m.contains(want), "{shown}: {m}");
    }
    assert_eq!(
        s.editor.revision(),
        revision,
        "no refusal changed the drawing"
    );
    // The gap lines alone, with no page of units.
    let r = s
        .dispatch(
            "unit_pattern.layout",
            json!({"region": region, "pattern": stack, "include": ["gaps"], "limit": 0}),
        )
        .unwrap();
    assert!(r["gaps_total"].as_u64().unwrap() > 0, "{r}");
}
