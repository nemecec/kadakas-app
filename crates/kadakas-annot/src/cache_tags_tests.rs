//! Tests of the build counts of the cache, of tagging next to other annotations and of the
//! colors in the SVG output.

use glam::{DVec2, DVec3};
use kadakas_core::annot::draw::{Fill, Prim};
use kadakas_core::annot::style::{AnnotResource, TagStyle};
use kadakas_core::annot::{Annot, DataTag, Legend, NorthArrow, NorthStyle, RevisionCloud};
use kadakas_core::command::{Command, Editor};
use kadakas_core::mesh3d::Mesh3d;
use kadakas_core::model::{Attributes, Color, ObjectId, Shape};
use kadakas_core::resource::{ResourceBody, ResourceId};

use super::*;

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

fn style(ed: &mut Editor, name: &str) -> ResourceId {
    ResourceId(
        ed.execute(&Command::AddResource {
            name: name.into(),
            body: ResourceBody::annot(AnnotResource::TagStyle(TagStyle {
                lines: vec!["{Kind}".into()],
                ..Default::default()
            })),
        })
        .unwrap()
        .created[0],
    )
}

fn legend(group_by: &str) -> Legend {
    Legend {
        at: DVec2::ZERO,
        title: String::new(),
        criteria: String::new(),
        group_by: group_by.into(),
        show_count: true,
        swatch_mm: 6.0,
        style: None,
    }
}

#[test]
fn the_cache_counts_the_primitives_and_rows_that_it_builds() {
    let mut ed = Editor::default();
    let plant = add(
        &mut ed,
        Shape::Plant {
            at: DVec2::ZERO,
            species: "Oak".into(),
            spread: 2000.0,
            height: 3000.0,
        },
    );
    let first = add(
        &mut ed,
        Shape::Annotation(Box::new(Annot::Legend(legend("Species")))),
    );
    let second = add(
        &mut ed,
        Shape::Annotation(Box::new(Annot::Legend(legend("Species")))),
    );
    let doc = ed.doc();
    let cache = AnnotCache::default();
    assert_eq!(cache.builds(), (0, 0));
    cache.prims(doc, doc.object(first).unwrap(), 5);
    assert_eq!(cache.builds(), (1, 1));
    // The same object again: nothing is built.
    cache.prims(doc, doc.object(first).unwrap(), 5);
    assert_eq!(cache.builds(), (1, 1));
    // A legend with the same criteria and grouping shares the rows of the first.
    cache.prims(doc, doc.object(second).unwrap(), 5);
    assert_eq!(cache.builds(), (2, 1));
    // An object that is no annotation has no primitives and costs nothing.
    assert!(cache.prims(doc, doc.object(plant).unwrap(), 5).is_empty());
    assert_eq!(cache.builds(), (2, 1));
    // Revision 0 keeps nothing and counts nothing.
    cache.prims(doc, doc.object(first).unwrap(), 0);
    assert_eq!(cache.builds(), (2, 1));
    // A new revision starts again.
    cache.prims(doc, doc.object(first).unwrap(), 6);
    assert_eq!(cache.builds(), (3, 2));
}

#[test]
fn tagging_skips_annotations_other_tags_and_objects_without_a_point() {
    let mut ed = Editor::default();
    let a = style(&mut ed, "A");
    let b = style(&mut ed, "B");
    let plant = add(
        &mut ed,
        Shape::Plant {
            at: DVec2::new(1000.0, 1000.0),
            species: "Oak".into(),
            spread: 2000.0,
            height: 3000.0,
        },
    );
    let mesh = add(
        &mut ed,
        Shape::Mesh3d(Box::new(Mesh3d {
            vertices: vec![DVec3::ZERO, DVec3::X * 100.0, DVec3::Y * 100.0],
            triangles: vec![[0, 1, 2]],
            ..Default::default()
        })),
    );
    add(
        &mut ed,
        Shape::Annotation(Box::new(Annot::NorthArrow(NorthArrow {
            at: DVec2::ZERO,
            size_mm: 15.0,
            rotation_deg: 0.0,
            use_georef: false,
            style: NorthStyle::Arrow,
        }))),
    );
    // A tag of another style does not stop a tag of this style.
    add(
        &mut ed,
        Shape::Annotation(Box::new(Annot::DataTag(DataTag {
            style: b,
            object: plant,
            offset: DVec2::ZERO,
            at: DVec2::ZERO,
            anchor: DVec2::ZERO,
        }))),
    );
    let cmds = tag_all(ed.doc(), a, "", None, DVec2::ZERO).unwrap();
    let tagged: Vec<ObjectId> = cmds
        .iter()
        .filter_map(|c| match c {
            Command::AddObject {
                shape: Shape::Annotation(an),
                ..
            } => match &**an {
                Annot::DataTag(t) => Some(t.object),
                _ => None,
            },
            _ => None,
        })
        .collect();
    assert_eq!(tagged.len(), cmds.len(), "every command adds a data tag");
    // Only the plant: the north arrow and the tag are annotations, and a mesh has no point.
    assert_eq!(tagged, vec![plant]);
    assert!(!tagged.contains(&mesh), "a mesh has no point to tag");
    // The tag of style B stays: tagging with B again adds nothing for the plant.
    let again = tag_all(ed.doc(), b, "", None, DVec2::ZERO).unwrap();
    assert!(again.is_empty());
}

#[test]
fn revisions_leave_out_objects_that_are_no_clouds() {
    let mut ed = Editor::default();
    add(
        &mut ed,
        Shape::Line {
            a: DVec2::ZERO,
            b: DVec2::X,
        },
    );
    add(
        &mut ed,
        Shape::Annotation(Box::new(Annot::NorthArrow(NorthArrow {
            at: DVec2::ZERO,
            size_mm: 15.0,
            rotation_deg: 0.0,
            use_georef: false,
            style: NorthStyle::Arrow,
        }))),
    );
    assert!(revisions(ed.doc()).is_empty());
    let cloud = add(
        &mut ed,
        Shape::Annotation(Box::new(Annot::RevisionCloud(RevisionCloud {
            points: vec![DVec2::ZERO, DVec2::new(10.0, 0.0), DVec2::new(10.0, 10.0)],
            bump_mm: 6.0,
            revision: "C".into(),
            date: "2026-02-03".into(),
            description: "Moved the path".into(),
            author: "NP".into(),
            mark: true,
        }))),
    );
    let r = revisions(ed.doc());
    assert_eq!(r.len(), 1);
    assert_eq!(r[0].revision, "C");
    assert_eq!(r[0].author, "NP");
    assert_eq!(r[0].clouds, vec![cloud]);
}

#[test]
fn a_legend_leaves_out_objects_whose_group_text_is_blank() {
    let mut ed = Editor::default();
    add(
        &mut ed,
        Shape::Line {
            a: DVec2::ZERO,
            b: DVec2::X,
        },
    );
    // A text of one space is blank. A text of a name is a row.
    assert!(legend_rows(ed.doc(), &legend("\" \"")).is_empty());
    let rows = legend_rows(ed.doc(), &legend("\"Paths\""));
    assert_eq!(rows.len(), 1);
    assert_eq!((rows[0].label.as_str(), rows[0].count), ("Paths", 1));
}

#[test]
fn the_svg_of_a_closed_outline_has_its_own_fill_color() {
    let red = Color([255, 0, 0, 255]);
    let square = vec![
        DVec2::ZERO,
        DVec2::new(10.0, 0.0),
        DVec2::new(10.0, 10.0),
        DVec2::new(0.0, 10.0),
    ];
    let poly = |fill| Prim::Poly {
        pts: square.clone(),
        closed: true,
        fill,
        color: None,
    };
    let out = svg::prims_svg(&[poly(Fill::Color(red))], "black", 2.0, "");
    assert!(out.contains(&format!("fill=\"{}\"", red.to_css())), "{out}");
    assert!(out.contains("<polygon"), "{out}");
    // The pen of the object colors the ink fill, and no fill is none.
    let ink = svg::prims_svg(&[poly(Fill::Ink)], "blue", 2.0, "");
    assert!(ink.contains("fill=\"blue\""), "{ink}");
    let none = svg::prims_svg(&[poly(Fill::None)], "blue", 2.0, "");
    assert!(none.contains("fill=\"none\""), "{none}");
}
