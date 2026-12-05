//! Tests of the smaller parts of the editor API: the steps of a stepwise run, the origin, the
//! sizes of the history and the log, the ids of a loaded document, history that was adopted and
//! repairs without an undo step, and the sort keys.

use super::*;

fn line(x: f64) -> Command {
    serde_json::from_value(serde_json::json!({"op": "add_object", "shape":
        {"kind": "line", "a": [x, 0.0], "b": [x + 1.0, 1.0]}}))
    .unwrap()
}

#[test]
fn a_stepwise_run_shows_what_the_commands_before_it_made() {
    let mut ed = Editor::with_sequential_ids();
    let out = ed
        .execute_stepwise(|run| {
            assert!(run.created().is_empty() && run.notes().is_empty());
            run.run(&line(0.0))?;
            assert_eq!(run.created().len(), 1);
            assert_eq!(
                run.doc().objects.len(),
                1,
                "the next command sees the first"
            );
            run.run(&line(5.0))?;
            assert_eq!(run.created().len(), 2);
            assert!(run.notes().is_empty());
            Ok(())
        })
        .unwrap();
    assert_eq!(out.created.len(), 2);
    assert_eq!(ed.undo_depth(), 1, "one step for the run");
    // A command of the run that fails takes back the commands before it.
    let before = ed.doc().clone();
    let bad: Command = serde_json::from_value(serde_json::json!({
        "op": "delete_objects", "ids": ["00000000-0000-0000-0000-00000000dead"]
    }))
    .unwrap();
    let e = ed.execute_stepwise(|run| {
        run.run(&line(9.0))?;
        run.run(&bad)
    });
    match e {
        Err(CommandError::NoObject(id)) => {
            assert_eq!(id.to_string(), "00000000-0000-0000-0000-00000000dead");
        }
        other => panic!("expected a missing object, got {other:?}"),
    }
    assert_eq!(ed.doc(), &before);
}

#[test]
fn the_origin_and_the_sizes_of_the_history_and_the_log_follow_the_edits() {
    let mut ed = Editor::with_sequential_ids();
    assert_eq!(ed.origin(), Origin::User);
    assert_eq!((ed.undo_bytes(), ed.history_bytes()), (0, 0));
    let log_before = ed.log_bytes();
    ed.set_origin(Origin::Remote);
    assert_eq!(ed.origin(), Origin::Remote);
    ed.execute(&line(0.0)).unwrap();
    assert!(ed.undo_bytes() > 0);
    assert_eq!(ed.undo_bytes(), ed.history_bytes());
    assert!(ed.log_bytes() > log_before, "the change set is in the log");
    let last = ed.change_log().since(0).changes.last().unwrap().origin;
    assert_eq!(last, Origin::Remote, "the change set says who made it");
}

#[test]
fn a_loaded_document_gets_sequential_ids_after_the_ones_it_has() {
    let mut first = Editor::with_sequential_ids();
    for k in 0..3 {
        first.execute(&line(f64::from(k))).unwrap();
    }
    let highest = first
        .doc()
        .objects
        .keys()
        .map(|i| i.0.low_u64())
        .max()
        .unwrap();
    let mut reloaded = Editor::new(first.doc().clone());
    reloaded.use_sequential_ids();
    let out = reloaded.execute(&line(50.0)).unwrap();
    let made = Uid::low_u64(out.created[0]);
    assert!(made > highest, "{made} is after {highest}");
    assert!(
        made < 1 << 20,
        "a small number, as in a test editor: {made}"
    );
}

#[test]
fn adopted_history_is_no_edit_and_keeps_its_notes() {
    let mut ed = Editor::with_sequential_ids();
    ed.execute(&line(0.0)).unwrap();
    let (revision, depth) = (ed.revision(), ed.undo_depth());
    ed.adopt_history(None, vec!["a version was repaired".into()]);
    assert_eq!(ed.revision(), revision);
    assert_eq!(ed.undo_depth(), depth);
    assert!(ed.doc().history.is_none() && ed.doc().lazy_history.is_none());
    assert_eq!(
        ed.doc().load_notes(),
        ["a version was repaired".to_string()]
    );
}

#[test]
fn a_repair_without_undo_changes_the_document_and_nothing_else() {
    let mut ed = Editor::with_sequential_ids();
    let (revision, depth) = (ed.revision(), ed.undo_depth());
    ed.repair_without_undo(|doc| doc.layers[0].name = "Repaired".into());
    assert_eq!(ed.doc().layers[0].name, "Repaired");
    assert_eq!(ed.revision(), revision);
    assert_eq!(ed.undo_depth(), depth);
    assert!(!ed.can_undo());
}

#[test]
fn sort_keys_are_stamped_only_where_they_differ() {
    let mut ed = Editor::with_sequential_ids();
    let id = ObjectId(ed.execute(&line(0.0)).unwrap().created[0]);
    let layer = ed.doc().layers[0].id;
    let objects = std::collections::HashMap::from([(id, "a0".to_string())]);
    let layers = std::collections::HashMap::from([(layer, "b0".to_string())]);
    assert!(ed.stamp_order_keys(&objects, &layers));
    assert_eq!(ed.doc().object(id).unwrap().extra["order"], "a0");
    assert_eq!(ed.doc().layers[0].extra["order"], "b0");
    // The same keys again change nothing.
    assert!(!ed.stamp_order_keys(&objects, &layers));
    // A new key for one of them does, and an id that is not in the document is left out.
    let ghost = ObjectId(Uid::from_u128(0xdead));
    let objects =
        std::collections::HashMap::from([(id, "a1".to_string()), (ghost, "z".to_string())]);
    assert!(ed.stamp_order_keys(&objects, &layers));
    assert_eq!(ed.doc().object(id).unwrap().extra["order"], "a1");
    assert_eq!(ed.doc().layers[0].extra["order"], "b0");
    assert!(ed.doc().object(ghost).is_none());
    assert!(!ed.stamp_order_keys(&Default::default(), &Default::default()));
}
