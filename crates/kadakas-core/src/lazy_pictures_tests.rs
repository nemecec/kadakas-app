//! Tests of pictures that stay in the file they were opened from: what the handle tells without
//! reading, what a document does when the file changes or a picture is missing, and the repair
//! that puts the real pictures back for the gray placeholders.

use std::any::Any;
use std::collections::HashSet;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use glam::DVec2;

use crate::blob::testutil::MapSource;
use crate::blob::{BlobError, BlobSource, BlobText, LazyBlob, LoadKind, with_load_source};
use crate::command::{Command, Editor};
use crate::model::{Attributes, Document, ObjectId, Shape};
use crate::picture::{ImageResource, PictureFormat, sha256_hex};
use crate::resource::ResourceBody;
use crate::underlay::{PngData, Underlay, base64_encode, placeholder_png};

/// A source like a file on disk: `changed` says that the file is not the one that was opened, and
/// `found` lists the pictures that another file (the backup) still has.
#[derive(Debug, Default)]
struct Moved {
    inner: MapSource,
    changed: AtomicBool,
    found: Mutex<HashSet<String>>,
}

impl BlobSource for Moved {
    fn blob_len(&self, hash: &str) -> Option<u64> {
        self.inner.blob_len(hash)
    }
    fn blob_head(&self, hash: &str) -> Result<String, BlobError> {
        self.inner.blob_head(hash)
    }
    fn blob_text(&self, hash: &str) -> Result<Arc<str>, BlobError> {
        self.inner.blob_text(hash)
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
    fn into_any(self: Arc<Self>) -> Arc<dyn Any + Send + Sync> {
        self
    }
    fn check(&self) -> Result<(), BlobError> {
        if self.changed.load(Ordering::SeqCst) {
            Err(BlobError("the file was changed".into()))
        } else {
            Ok(())
        }
    }
    fn check_blob(&self, hash: &str) -> Result<(), BlobError> {
        if self.found.lock().unwrap().contains(hash) {
            Ok(())
        } else {
            self.check()
        }
    }
}

fn png_text() -> String {
    base64_encode(&placeholder_png())
}

fn underlay(png: PngData, source: &str) -> Underlay {
    Underlay {
        name: "map".into(),
        min: DVec2::ZERO,
        max: DVec2::new(1000.0, 1000.0),
        width: 1,
        height: 1,
        png,
        opacity: 1.0,
        source: source.into(),
    }
}

fn image(data: BlobText, source: &str) -> ImageResource {
    ImageResource {
        sha256: sha256_hex(&placeholder_png()),
        format: PictureFormat::Png,
        width: 1,
        height: 1,
        data,
        thumb: png_text().into(),
        source: source.into(),
    }
}

/// A document with one underlay and one image resource, both stay in the file of `src`.
struct World {
    src: Arc<Moved>,
    hash: String,
    ed: Editor,
    underlay: ObjectId,
}

fn world() -> World {
    let src = Arc::new(Moved::default());
    let hash = src.inner.put(&png_text());
    let blob = Arc::new(LazyBlob::new(src.clone(), &hash).unwrap());
    let mut ed = Editor::with_sequential_ids();
    let out = ed
        .execute(&Command::AddObject {
            shape: Shape::Underlay(Box::new(underlay(
                PngData::from_lazy(blob.clone()),
                "site.png",
            ))),
            layer: None,
            class: None,
            attrs: Attributes::default(),
        })
        .unwrap();
    ed.execute(&Command::AddResource {
        name: "Photo".into(),
        body: ResourceBody::Image(Box::new(image(BlobText::from(blob), "photo.png"))),
    })
    .unwrap();
    World {
        src,
        hash,
        underlay: ObjectId(out.created[0]),
        ed,
    }
}

fn the_underlay(doc: &Document, id: ObjectId) -> &Underlay {
    match &doc.object(id).unwrap().shape {
        Shape::Underlay(u) => u,
        other => panic!("not an underlay: {other:?}"),
    }
}

fn the_image(doc: &Document) -> &ImageResource {
    doc.resources
        .iter()
        .find_map(|r| match &r.body {
            ResourceBody::Image(i) => Some(&**i),
            _ => None,
        })
        .unwrap()
}

#[test]
fn a_picture_that_stays_in_the_file_reads_like_one_in_memory() {
    let src = Arc::new(MapSource::default());
    let text = png_text();
    let hash = src.put(&text);
    let blob = Arc::new(LazyBlob::new(src.clone(), &hash).unwrap());
    let lazy = PngData::from_lazy(blob);
    let mem = PngData::new(placeholder_png());
    assert!(lazy.is_lazy() && !mem.is_lazy());
    assert_eq!(lazy.lazy().unwrap().hash(), hash);
    assert!(mem.lazy().is_none());
    assert_eq!(lazy.resident_len(), 0);
    assert_eq!(mem.resident_len(), placeholder_png().len());
    assert_eq!(lazy.text_len(), text.len());
    assert_eq!(lazy.blob_hash(), hash);
    assert_eq!(mem.blob_hash(), hash, "the hash is the one of the text");
    assert!(
        lazy.len().abs_diff(mem.len()) <= 2,
        "{} {}",
        lazy.len(),
        mem.len()
    );
    assert!(!lazy.is_empty() && !lazy.is_blob());
    assert!(lazy.looks_like_png());
    // The two forms are the same picture.
    assert_eq!(lazy, mem);
    assert_eq!(mem, lazy);
    assert_eq!(*lazy.bytes().unwrap(), placeholder_png());
    assert_eq!(&*lazy.base64().unwrap(), text.as_str());
    assert!(lazy.mem_bytes().is_none() && mem.mem_bytes().is_some());
    // Clones share the handle, and the cache key of a lazy picture is made from its hash.
    let copy = lazy.clone();
    assert!(lazy.shared_count() >= 2 && copy.shared_count() == lazy.shared_count());
    assert_eq!(copy.cache_key(), lazy.cache_key());
    assert!(
        lazy.cache_key() >> 63 == 1,
        "the top bit marks a lazy picture"
    );
    assert_ne!(mem.cache_key() >> 63, 1);
    assert!(
        format!("{lazy:?}").starts_with("PngData(LazyBlob("),
        "{lazy:?}"
    );
    assert!(format!("{mem:?}").starts_with("PngData(") && format!("{mem:?}").ends_with("bytes)"));
    // Two handles to the same blob are equal.
    let other = PngData::from_lazy(Arc::new(LazyBlob::new(src, &hash).unwrap()));
    assert_eq!(lazy, other);
    // Written without a container, a lazy picture is the text.
    assert_eq!(serde_json::to_string(&lazy).unwrap(), format!("\"{text}\""));
}

#[test]
fn a_reference_reads_as_a_lazy_picture_and_as_a_picture_in_memory_when_eager() {
    let src = Arc::new(MapSource::default());
    let hash = src.put(&png_text());
    let json = format!("{{\"$blob\": \"{hash}\"}}");
    let lazy: PngData =
        with_load_source(src.clone(), LoadKind::Lazy, || serde_json::from_str(&json)).unwrap();
    assert!(lazy.is_lazy());
    let eager: PngData =
        with_load_source(src.clone(), LoadKind::Eager, || serde_json::from_str(&json)).unwrap();
    assert!(!eager.is_lazy());
    assert_eq!(*eager.bytes().unwrap(), placeholder_png());
    // A text that is not base64 is refused in a scope, and the same text twice is one picture.
    let e = with_load_source(src.clone(), LoadKind::Eager, || {
        serde_json::from_str::<PngData>("\"!!not base64!!\"")
    })
    .unwrap_err();
    assert!(e.to_string().contains("not valid base64"), "{e}");
    // A reference to a blob that the file does not have names the hash.
    let gone = format!("{{\"$blob\": \"{}\"}}", "a".repeat(64));
    let e = with_load_source(src, LoadKind::Lazy, || {
        serde_json::from_str::<PngData>(&gone)
    })
    .unwrap_err();
    assert!(e.to_string().contains("not in the file"), "{e}");
}

#[test]
fn the_document_finds_the_pictures_that_stay_in_the_file() {
    let w = world();
    let mut seen = Vec::new();
    w.ed.doc().for_each_blob(&mut |b| {
        seen.push(match b {
            crate::model::DocBlob::Picture(_) => "picture",
            crate::model::DocBlob::Image(_) => "image",
            crate::model::DocBlob::ImportBase(_) => "base",
        })
    });
    assert_eq!(seen, ["picture", "image"]);
    assert!(w.ed.doc().check_blobs().is_ok());
    assert!(w.ed.doc().unreadable_pictures().is_empty());
}

#[test]
fn a_file_that_changed_makes_its_pictures_unreadable_unless_another_file_has_them() {
    let w = world();
    w.src.changed.store(true, Ordering::SeqCst);
    let e = w.ed.doc().check_blobs().unwrap_err();
    assert_eq!(e, BlobError("the file was changed".into()));
    // The underlay and the image are the same blob: it is listed once.
    assert_eq!(w.ed.doc().unreadable_pictures(), vec![w.hash.clone()]);
    // The backup has the picture: the blob is found by its hash.
    w.src.found.lock().unwrap().insert(w.hash.clone());
    assert!(w.ed.doc().check_blobs().is_ok());
    assert!(w.ed.doc().unreadable_pictures().is_empty());
}

#[test]
fn a_missing_picture_is_replaced_by_a_gray_one_that_remembers_where_it_came_from() {
    let mut w = world();
    let gone: HashSet<String> = HashSet::from([w.hash.clone()]);
    assert_eq!(w.ed.doc().placeholder_note(), None);
    let mut doc = w.ed.doc().clone();
    assert_eq!(doc.replace_missing_pictures(&HashSet::new()), 0);
    assert_eq!(doc.replace_missing_pictures(&gone), 2);
    let u = the_underlay(&doc, w.underlay);
    assert!(!u.png.is_lazy() && (u.width, u.height) == (1, 1));
    assert_eq!(u.source, format!("missing:{}:site.png", w.hash));
    let i = the_image(&doc);
    assert_eq!(i.source, format!("missing:{}:photo.png", w.hash));
    assert!(!i.data.is_lazy());
    i.validate().unwrap();
    assert_eq!(doc.placeholder_hashes(), vec![w.hash.clone()]);
    let note = doc.placeholder_note().unwrap();
    assert!(
        note.starts_with("1 picture(s) are gray placeholders") && note.contains(&w.hash[..8]),
        "{note}"
    );
    // The editor does the same with an undo step.
    let depth = w.ed.undo_depth();
    assert_eq!(w.ed.replace_missing_pictures_with_undo(&gone), 2);
    assert_eq!(w.ed.undo_depth(), depth + 1);
    assert_eq!(w.ed.doc().placeholder_hashes(), vec![w.hash.clone()]);
    assert!(w.ed.undo());
    assert!(w.ed.doc().placeholder_hashes().is_empty());
    assert!(the_underlay(w.ed.doc(), w.underlay).png.is_lazy());
    // Nothing to replace: no step.
    assert_eq!(w.ed.replace_missing_pictures_with_undo(&HashSet::new()), 0);
}

#[test]
fn the_real_pictures_come_back_when_a_file_that_has_them_is_opened() {
    let w = world();
    let mut doc = w.ed.doc().clone();
    doc.replace_missing_pictures(&HashSet::from([w.hash.clone()]));
    // A file without the picture changes nothing.
    let empty: Arc<dyn BlobSource> = Arc::new(MapSource::default());
    assert_eq!(doc.relink_placeholders(&empty), 0);
    assert_eq!(doc.placeholder_hashes().len(), 1);
    // The file with the picture brings both back, as pictures that stay in the file.
    let src: Arc<dyn BlobSource> = w.src.clone();
    let (count, notes) = doc.relink_placeholders_noted(&src);
    assert_eq!(count, 2);
    assert!(notes.is_empty(), "{notes:?}");
    assert!(doc.placeholder_hashes().is_empty() && doc.placeholder_note().is_none());
    let u = the_underlay(&doc, w.underlay);
    assert!(u.png.is_lazy() && u.source == "site.png");
    assert_eq!((u.width, u.height), (1, 1));
    let i = the_image(&doc);
    assert!(i.data.is_lazy() && i.source == "photo.png");
    assert_eq!(i.sha256, sha256_hex(&placeholder_png()));
    i.validate().unwrap();
    // The same repair, called a second time, finds nothing to do.
    assert_eq!(doc.relink_placeholders(&src), 0);
}

#[test]
fn a_picture_that_is_found_but_is_not_a_valid_picture_leaves_the_placeholder_and_says_so() {
    let src = Arc::new(Moved::default());
    // The header of a PNG that claims 5000 x 5000 pixels: more than an underlay allows.
    let mut bytes = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 13];
    bytes.extend_from_slice(b"IHDR");
    bytes.extend_from_slice(&5000u32.to_be_bytes());
    bytes.extend_from_slice(&5000u32.to_be_bytes());
    let hash = src.inner.put(&base64_encode(&bytes));
    let mut ed = Editor::with_sequential_ids();
    let out = ed
        .execute(&Command::AddObject {
            shape: Shape::Underlay(Box::new(underlay(
                PngData::new(placeholder_png()),
                &format!("missing:{hash}:site.png"),
            ))),
            layer: None,
            class: None,
            attrs: Attributes::default(),
        })
        .unwrap();
    let id = ObjectId(out.created[0]);
    let mut doc = ed.doc().clone();
    let source: Arc<dyn BlobSource> = src;
    let (count, notes) = doc.relink_placeholders_noted(&source);
    assert_eq!(count, 0);
    assert_eq!(notes.len(), 1);
    assert!(
        notes[0].starts_with("1 picture(s) were found for placeholders but are not valid pictures"),
        "{notes:?}"
    );
    assert_eq!(
        the_underlay(&doc, id).source,
        format!("missing:{hash}:site.png")
    );
    assert_eq!(doc.placeholder_hashes(), vec![hash]);
}
