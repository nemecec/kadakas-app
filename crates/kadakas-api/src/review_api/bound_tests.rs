//! A history that waits in a file is bounded before it is read.

use std::sync::Arc;

use kadakas_core::history::{HistoryData, HistoryLoader};
use kadakas_core::model::Document;
use serde_json::json;

use super::*;

/// A loader that says that its history is huge and panics when it is read.
#[derive(Debug)]
struct Huge(usize);

impl HistoryLoader for Huge {
    fn load(&self) -> Result<HistoryData, String> {
        panic!("a history over the bound must not be read");
    }

    fn anchor(&self) -> Result<Document, String> {
        panic!("a history over the bound must not be read");
    }

    fn bytes(&self) -> usize {
        self.0
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

#[test]
fn a_history_over_the_bound_is_not_read_and_stays_read_only() {
    let mut doc = Document::with_sequential_ids();
    let limits = SessionLimits::default();
    let max = limits.read_caps().max_bytes.saturating_mul(JSON_FACTOR);
    doc.lazy_history = Some(Arc::new(Huge(max + 1)));
    let mut s = Session::with_document(doc);
    let list = s.handle("version.list", json!({"current": false})).unwrap();
    assert_eq!(list["read_only"], true, "{list}");
    assert!(
        list["notes"].to_string().contains("more than is read"),
        "{list}"
    );
    // Asking again does not read it either.
    assert!(s.handle("version.list", json!({"current": false})).is_ok());
}

#[test]
fn a_history_in_the_document_over_the_bound_is_kept_and_read_only() {
    let mut a = Session::with_sequential_ids();
    a.handle(
        "execute",
        json!({"command": {"op": "add_object", "shape": {"kind": "rect", "min": [0, 0], "max": [10, 10]}}}),
    )
    .unwrap();
    a.handle("version.create", json!({"name": "first"}))
        .unwrap();
    let doc = a.editor.doc().clone();
    assert!(doc.history.is_some());
    // A host that reads next to nothing gets the same document.
    let mut b = Session::with_sequential_ids();
    b.set_limits(SessionLimits {
        history_read_bytes: 1,
        ..SessionLimits::default()
    });
    b.replace_document(doc.clone());
    let list = b.handle("version.list", json!({"current": false})).unwrap();
    assert_eq!(list["read_only"], true, "{list}");
    assert!(
        list["notes"].to_string().contains("more than is read"),
        "{list}"
    );
    assert!(
        b.load_notes()
            .iter()
            .any(|n| n.contains("more than is read")),
        "{:?}",
        b.load_notes()
    );
    // The versions are not lost: the history stays in the document as it was.
    assert_eq!(b.editor.doc().history, doc.history);
}

/// A loader whose entries are readable or not.
#[derive(Debug)]
struct Waiting {
    data: Option<HistoryData>,
    anchor: Document,
}

impl HistoryLoader for Waiting {
    fn load(&self) -> Result<HistoryData, String> {
        self.data
            .clone()
            .ok_or_else(|| "the entries are not readable".to_string())
    }

    fn anchor(&self) -> Result<Document, String> {
        Ok(self.anchor.clone())
    }

    fn bytes(&self) -> usize {
        100
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

fn waiting_session(readable: bool) -> (Session, HistoryData) {
    let mut donor = Session::with_sequential_ids();
    donor
        .handle(
            "execute",
            json!({"command": {"op": "add_object", "shape": {"kind": "rect", "min": [0, 0], "max": [10, 10]}}}),
        )
        .unwrap();
    donor
        .handle("version.create", json!({"name": "first"}))
        .unwrap();
    let mut doc = donor.editor.doc().clone();
    let data = doc.history.take().unwrap();
    let anchor = doc.clone();
    doc.lazy_history = Some(Arc::new(Waiting {
        data: readable.then(|| data.clone()),
        anchor,
    }));
    (Session::with_document(doc), data)
}

#[test]
fn a_repair_of_a_history_that_waits_in_the_file_reads_it_first() {
    let (mut s, data) = waiting_session(true);
    // The entries are readable: they come into the session, and there is nothing to repair.
    let e = s
        .handle("version.repair", json!({"confirm": true}))
        .unwrap_err();
    assert_eq!(e.kind, "conflict");
    assert!(e.message.contains("nothing to repair"), "{}", e.message);
    let list = s.handle("version.list", json!({"current": false})).unwrap();
    assert_eq!(list["count"], 1, "{list}");
    assert_eq!(s.editor.doc().history.as_ref(), Some(&data));
}

#[test]
fn a_repair_of_a_history_with_unreadable_entries_keeps_nothing_and_is_no_undo_step() {
    let (mut s, _) = waiting_session(false);
    let depth = s.editor.undo_depth();
    // The first look at the versions fails and says why. The repair repeats that note.
    let first = s.handle("version.list", json!({"current": false})).unwrap();
    assert!(
        first["notes"]
            .to_string()
            .contains("the entries are not readable"),
        "{first}"
    );
    let r = s
        .handle("version.repair", json!({"confirm": true}))
        .unwrap();
    assert_eq!(r["kept"], 0, "{r}");
    assert_eq!(r["undoable"], false);
    let notes = r["notes"].as_array().expect("a list of notes");
    assert!(
        notes.iter().any(|n| n
            .as_str()
            .is_some_and(|n| n.contains("the entries are not readable"))),
        "{r}"
    );
    assert_eq!(s.editor.undo_depth(), depth, "nothing to bring back");
    let list = s.handle("version.list", json!({"current": false})).unwrap();
    assert_eq!(list["count"], 0, "{list}");
}
