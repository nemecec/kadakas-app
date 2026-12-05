//! Tests of picking and selecting in groups, of annotations in boxes and lassos, of symbols and
//! of objects that have no usable bounds.

use glam::DVec2;
use kadakas_core::annot::{Annot, NorthArrow};
use kadakas_core::command::{Command, Editor};
use kadakas_core::graphics::{GraphicResource, SymbolDef, SymbolItem};
use kadakas_core::model::{Attributes, Document, ObjectId, Shape};
use kadakas_core::resource::{ResourceBody, ResourceId};
use kadakas_core::surface::Edit;

use crate::annot_pick::Prims;
use crate::hit::*;

fn v(x: f64, y: f64) -> DVec2 {
    DVec2::new(x, y)
}

fn add(ed: &mut Editor, shape: Shape) -> ObjectId {
    ObjectId(
        ed.execute(&Command::AddObject {
            shape,
            layer: None,
            class: None,
            attrs: Attributes::default(),
        })
        .unwrap()
        .created[0],
    )
}

fn circle(ed: &mut Editor, x: f64) -> ObjectId {
    add(
        ed,
        Shape::Circle {
            center: v(x, 0.0),
            radius: 10.0,
        },
    )
}

fn rect_around(x: f64) -> [DVec2; 4] {
    [
        v(x - 30.0, -30.0),
        v(x + 30.0, -30.0),
        v(x + 30.0, 30.0),
        v(x - 30.0, 30.0),
    ]
}

/// Two circles in a group and one circle outside it.
fn grouped() -> (Editor, ObjectId, [ObjectId; 3]) {
    let mut ed = Editor::default();
    let c = [
        circle(&mut ed, 0.0),
        circle(&mut ed, 100.0),
        circle(&mut ed, 500.0),
    ];
    let g = ObjectId(
        ed.execute(&Command::Group {
            ids: vec![c[0], c[1]],
            name: None,
        })
        .unwrap()
        .created[0],
    );
    (ed, g, c)
}

#[test]
fn a_click_selects_the_group_unless_you_are_inside_it() {
    let (ed, g, c) = grouped();
    let doc = ed.doc();
    let pk = Prims::default();
    let pick = |p: DVec2, context| hit_test_in(pk, doc, p, 2.0, context);
    assert_eq!(pick(v(10.0, 0.0), None), Some(g));
    assert_eq!(pick(v(510.0, 0.0), None), Some(c[2]));
    assert_eq!(pick(v(10.0, 0.0), Some(g)), Some(c[0]));
    assert_eq!(pick(v(110.0, 0.0), Some(g)), Some(c[1]));
    // An object outside the group is not picked from inside the group.
    assert_eq!(pick(v(510.0, 0.0), Some(g)), None);
    // The tools for annotations pick the object itself and never a group.
    assert_eq!(hit_object(pk, doc, v(10.0, 0.0), 2.0), Some(c[0]));
    assert_eq!(hit_object(pk, doc, v(300.0, 0.0), 2.0), None);
}

#[test]
fn a_box_selects_a_group_when_all_or_any_of_it_is_inside() {
    let (ed, g, c) = grouped();
    let doc = ed.doc();
    let pk = Prims::default();
    let sel =
        |a: DVec2, b: DVec2, crossing, context| box_select_in(pk, doc, a, b, crossing, context);
    // One member inside: the group counts when crossing, and not when inside.
    let (lo, hi) = (v(-30.0, -30.0), v(30.0, 30.0));
    assert!(sel(lo, hi, false, None).is_empty());
    assert_eq!(sel(lo, hi, true, None), vec![g]);
    // Both members inside, given with the corners the other way round.
    assert_eq!(sel(v(130.0, 30.0), v(-30.0, -30.0), false, None), vec![g]);
    // In the group, the members are selected one by one.
    assert_eq!(sel(lo, hi, false, Some(g)), vec![c[0]]);
    assert_eq!(sel(lo, hi, true, Some(g)), vec![c[0]]);
    // An object outside the group is not selected from inside the group.
    assert!(sel(v(470.0, -30.0), v(530.0, 30.0), true, Some(g)).is_empty());
    assert_eq!(
        sel(v(470.0, -30.0), v(530.0, 30.0), false, None),
        vec![c[2]]
    );
}

#[test]
fn a_lasso_selects_a_group_when_all_or_any_of_it_is_inside() {
    let (ed, g, c) = grouped();
    let doc = ed.doc();
    let pk = Prims::default();
    let around_first = rect_around(0.0);
    let around_both = [
        v(-30.0, -30.0),
        v(130.0, -30.0),
        v(130.0, 30.0),
        v(-30.0, 30.0),
    ];
    assert!(lasso_select_in(pk, doc, &around_first, false, None).is_empty());
    assert_eq!(lasso_select_in(pk, doc, &around_first, true, None), vec![g]);
    assert_eq!(lasso_select_in(pk, doc, &around_both, false, None), vec![g]);
    assert_eq!(
        lasso_select_in(pk, doc, &around_first, false, Some(g)),
        vec![c[0]]
    );
    // An object outside the group is not selected from inside the group.
    let around_third = rect_around(500.0);
    assert!(lasso_select_in(pk, doc, &around_third, true, Some(g)).is_empty());
    assert_eq!(
        lasso_select_in(pk, doc, &around_third, true, None),
        vec![c[2]]
    );
}

#[test]
fn unpickable_objects_are_left_out_of_every_selection() {
    let (ed, _, c) = grouped();
    let mut doc = ed.doc().clone();
    // Nothing on a hidden layer is pickable.
    let layer = doc.object(c[2]).unwrap().layer;
    doc.layers
        .iter_mut()
        .find(|l| l.id == layer)
        .unwrap()
        .visible = false;
    let pk = Prims::default();
    assert_eq!(hit_test_in(pk, &doc, v(510.0, 0.0), 2.0, None), None);
    assert!(box_select_in(pk, &doc, v(-1e4, -1e4), v(1e4, 1e4), true, None).is_empty());
    let big = [v(-1e4, -1e4), v(1e4, -1e4), v(1e4, 1e4), v(-1e4, 1e4)];
    assert!(lasso_select_in(pk, &doc, &big, true, None).is_empty());
}

fn with_a_line_that_has_no_finite_bounds() -> (Document, ObjectId, ObjectId) {
    let mut ed = Editor::default();
    let ok = circle(&mut ed, 0.0);
    let bad = add(
        &mut ed,
        Shape::Line {
            a: DVec2::ZERO,
            b: v(100.0, 0.0),
        },
    );
    let mut doc = ed.doc().clone();
    doc.object_mut(bad).unwrap().shape = Shape::Line {
        a: v(f64::INFINITY, 0.0),
        b: v(100.0, 0.0),
    };
    (doc, ok, bad)
}

#[test]
fn an_object_without_finite_bounds_is_never_selected_by_a_box_or_a_lasso() {
    let (doc, ok, _bad) = with_a_line_that_has_no_finite_bounds();
    let pk = Prims::default();
    let (lo, hi) = (v(-1e4, -1e4), v(1e4, 1e4));
    for crossing in [false, true] {
        let by_box = box_select_in(pk, &doc, lo, hi, crossing, None);
        assert_eq!(by_box, vec![ok], "box, crossing {crossing}");
        let big = [lo, v(hi.x, lo.y), hi, v(lo.x, hi.y)];
        let by_lasso = lasso_select_in(pk, &doc, &big, crossing, None);
        assert_eq!(by_lasso, vec![ok], "lasso, crossing {crossing}");
    }
    assert_eq!(hit_test_in(pk, &doc, v(50.0, 0.0), 5.0, None), None);
}

#[test]
fn a_member_without_finite_bounds_does_not_keep_its_group_out_of_an_inside_selection() {
    let mut ed = Editor::default();
    let ok = circle(&mut ed, 0.0);
    let bad = add(
        &mut ed,
        Shape::Line {
            a: DVec2::ZERO,
            b: v(10.0, 0.0),
        },
    );
    let g = ObjectId(
        ed.execute(&Command::Group {
            ids: vec![ok, bad],
            name: None,
        })
        .unwrap()
        .created[0],
    );
    let mut doc = ed.doc().clone();
    doc.object_mut(bad).unwrap().shape = Shape::Line {
        a: v(f64::INFINITY, 0.0),
        b: v(10.0, 0.0),
    };
    let pk = Prims::default();
    let (lo, hi) = (v(-30.0, -30.0), v(30.0, 30.0));
    assert_eq!(box_select_in(pk, &doc, lo, hi, false, None), vec![g]);
    assert_eq!(
        lasso_select_in(pk, &doc, &rect_around(0.0), false, None),
        vec![g]
    );
}

#[test]
fn an_annotation_is_selected_by_the_box_around_what_it_draws() {
    let mut ed = Editor::default();
    let arrow = add(
        &mut ed,
        Shape::Annotation(Box::new(Annot::NorthArrow(NorthArrow {
            at: v(1000.0, 1000.0),
            size_mm: 15.0,
            rotation_deg: 0.0,
            use_georef: false,
            style: Default::default(),
        }))),
    );
    let doc = ed.doc();
    let pk = Prims::default();
    let (lo, hi) = pk.bounds(doc, doc.object(arrow).unwrap());
    assert!(lo.x < hi.x && lo.y < hi.y);
    // The box of the annotation is the box of its primitives.
    let (a, b) = (lo - v(1.0, 1.0), hi + v(1.0, 1.0));
    assert_eq!(box_select_in(pk, doc, a, b, false, None), vec![arrow]);
    assert_eq!(
        box_select_in(pk, doc, lo, lo + v(0.5, 0.5), true, None),
        vec![arrow]
    );
    assert!(box_select_in(pk, doc, a, (lo + hi) / 2.0, false, None).is_empty());
    let far = hi + v(1.0e5, 1.0e5);
    assert!(box_select_in(pk, doc, far, far + v(10.0, 10.0), true, None).is_empty());
    let around = [a, v(b.x, a.y), b, v(a.x, b.y)];
    assert_eq!(lasso_select_in(pk, doc, &around, false, None), vec![arrow]);
    assert_eq!(lasso_select_in(pk, doc, &around, true, None), vec![arrow]);
}

#[test]
fn a_group_counts_as_inside_only_when_the_drawing_of_its_annotation_is_inside() {
    let mut ed = Editor::default();
    let c = circle(&mut ed, 0.0);
    let at = v(1000.0, 1000.0);
    let arrow = add(
        &mut ed,
        Shape::Annotation(Box::new(Annot::NorthArrow(NorthArrow {
            at,
            size_mm: 15.0,
            rotation_deg: 0.0,
            use_georef: false,
            style: Default::default(),
        }))),
    );
    let g = ObjectId(
        ed.execute(&Command::Group {
            ids: vec![c, arrow],
            name: None,
        })
        .unwrap()
        .created[0],
    );
    let doc = ed.doc();
    let pk = Prims::default();
    let (alo, ahi) = pk.bounds(doc, doc.object(arrow).unwrap());
    assert!(at.cmplt(ahi).all());
    // The box holds the circle and the anchor of the arrow. Its edge cuts through the drawing.
    let (lo, hi) = (v(-30.0, -30.0), (at + ahi) / 2.0);
    // The object box of the arrow is inside. Only the drawing crosses the edge.
    let (o0, o1) = doc.object_bounds(doc.object(arrow).unwrap());
    assert!(o0.cmpge(lo).all() && o1.cmple(hi).all());
    assert!(box_select_in(pk, doc, lo, hi, false, None).is_empty());
    assert_eq!(box_select_in(pk, doc, lo, hi, true, None), vec![g]);
    let cut = [lo, v(hi.x, lo.y), hi, v(lo.x, hi.y)];
    assert!(lasso_select_in(pk, doc, &cut, false, None).is_empty());
    assert_eq!(lasso_select_in(pk, doc, &cut, true, None), vec![g]);
    // A box around all of the drawing selects the group.
    let all = ahi + v(1.0, 1.0);
    assert!(alo.cmpgt(lo).all());
    assert_eq!(box_select_in(pk, doc, lo, all, false, None), vec![g]);
    let around = [lo, v(all.x, lo.y), all, v(lo.x, all.y)];
    assert_eq!(lasso_select_in(pk, doc, &around, false, None), vec![g]);
}

#[test]
fn a_symbol_instance_is_picked_through_the_shapes_of_its_definition() {
    let mut ed = Editor::default();
    let def = SymbolDef {
        insertion: v(5.0, 10.0),
        items: vec![SymbolItem {
            shape: Shape::Rect {
                min: v(0.0, 0.0),
                max: v(10.0, 20.0),
            },
            attrs: Attributes::default(),
            class: None,
        }],
        ..Default::default()
    };
    let symbol = ResourceId(
        ed.execute(&Command::AddResource {
            name: "Bench".into(),
            body: ResourceBody::Graphic(Box::new(GraphicResource::Symbol(def))),
        })
        .unwrap()
        .created[0],
    );
    let inst = add(
        &mut ed,
        Shape::Symbol {
            symbol,
            at: v(1000.0, 1000.0),
            rotation: 0.0,
            scale: 1.0,
            scale_y: None,
        },
    );
    let doc = ed.doc();
    let pk = Prims::default();
    // The rect spans 995 to 1005 in x and 990 to 1010 in y. Its edge picks. A point away from
    // it does not.
    assert_eq!(
        hit_test_in(pk, doc, v(995.0, 1000.0), 1.0, None),
        Some(inst)
    );
    assert_eq!(hit_test_in(pk, doc, v(1100.0, 1000.0), 1.0, None), None);
    assert!(object_hit(
        pk,
        doc,
        doc.object(inst).unwrap(),
        v(1005.0, 1000.5),
        1.0
    ));
}

#[test]
fn a_component_instance_that_cannot_be_drawn_is_picked_at_its_mark() {
    let mut ed = Editor::with_sequential_ids();
    let m = add(&mut ed, Shape::SurfaceModel(Box::default()));
    let p = [
        [0.0, 0.0, 0.0],
        [1000.0, 0.0, 0.0],
        [1000.0, 1000.0, 0.0],
        [0.0, 1000.0, 0.0],
    ];
    ed.execute(&Command::EditSurface {
        id: m,
        edit: Edit::AddEdges {
            edges: (0..4).map(|i| [p[i], p[(i + 1) % 4]]).collect(),
        },
    })
    .unwrap();
    let out = ed
        .execute(&Command::MakeComponent {
            name: "Tile".into(),
            model: None,
            faces: vec![],
            edges: vec![],
            objects: vec![m],
            replace: true,
        })
        .unwrap();
    let inst = ObjectId(out.created[1]);
    // The definition is gone, as in a file that lost a resource.
    let mut doc = ed.doc().clone();
    let Shape::Component { transform, .. } = doc.object(inst).unwrap().shape.clone() else {
        panic!("not a component");
    };
    doc.object_mut(inst).unwrap().shape = Shape::Component {
        symbol: ResourceId::from_num(9999),
        transform,
    };
    let pk = Prims::default();
    let o = doc.object(inst).unwrap();
    let (lo, hi) = doc.object_bounds(o);
    assert!(lo.is_finite() && hi.is_finite());
    assert!(object_hit(pk, &doc, o, (lo + hi) / 2.0, 5.0));
    assert!(!object_hit(pk, &doc, o, hi + v(1000.0, 1000.0), 5.0));
}
