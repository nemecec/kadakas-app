//! Commands: the only way to change a document. The GUI, scripts and AI
//! agents all send the same commands, so every change is undoable and
//! scriptable.

use std::collections::{BTreeMap, HashMap, HashSet};

use glam::DVec2;
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::change::{self, ChangeLog, ChangeSet, DocumentChanged, IdsByKind, Origin};
use crate::history::HistoryData;
use crate::markup::{Mark, Markup};
use crate::model::*;
use crate::resource::{Resource, ResourceBody, ResourceId, Resources};
use crate::uid::Uid;

mod annot_ops;
mod area_ops;
mod component_ops;
mod drawing_ops;
mod graphic_ops;
mod group_ops;
mod issue_ops;
mod markup_ops;
mod plant_ops;
mod present_ops;
mod record_ops;
mod retaining_ops;
mod steps;
mod surface_ops;
mod table_ops;
mod transform_ops;

#[cfg(test)]
mod editor_api_tests;

pub use transform_ops::{height_note_kind, transform_object3};

pub use steps::{
    Conflict, ConflictKind, Counted, Counts, ObjChange, Refusal, RevertReport, StepData, StepPlace,
};

/// How `Command::Arrange` moves objects in the stacking order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Arrange {
    /// Above all other objects.
    Front,
    /// Below all other objects.
    Back,
    /// One step up, past the nearest object of the same layer that is not moved.
    Forward,
    /// One step down.
    Backward,
}

/// The order of all objects after an arrange: the moved objects keep their order among
/// themselves.
fn arranged(
    order: &[ObjectId],
    layers: &dyn Fn(ObjectId) -> LayerId,
    moved: &HashSet<ObjectId>,
    how: Arrange,
) -> Vec<ObjectId> {
    let mut rest: Vec<ObjectId> = order
        .iter()
        .copied()
        .filter(|i| !moved.contains(i))
        .collect();
    let mine: Vec<ObjectId> = order
        .iter()
        .copied()
        .filter(|i| moved.contains(i))
        .collect();
    match how {
        Arrange::Front => {
            rest.extend(mine);
            rest
        }
        Arrange::Back => {
            let mut out = mine;
            out.extend(rest);
            out
        }
        Arrange::Forward | Arrange::Backward => {
            // Walk the objects in the direction of the move. A moved object swaps with the
            // nearest object of its layer that is not moved.
            let mut out: Vec<ObjectId> = order.to_vec();
            let n = out.len();
            let idx: Vec<usize> = if how == Arrange::Forward {
                (0..n).rev().collect()
            } else {
                (0..n).collect()
            };
            for i in idx {
                if !moved.contains(&out[i]) {
                    continue;
                }
                let layer = layers(out[i]);
                let step = |j: usize| {
                    if how == Arrange::Forward {
                        j.checked_add(1).filter(|j| *j < n)
                    } else {
                        j.checked_sub(1)
                    }
                };
                let mut j = step(i);
                while let Some(k) = j {
                    if layers(out[k]) == layer && !moved.contains(&out[k]) {
                        out.swap(i, k);
                        break;
                    }
                    if layers(out[k]) == layer {
                        break;
                    }
                    j = step(k);
                }
            }
            out
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Command {
    // Groups, copies and symbols are at the end of the list.
    /// Add an object. Missing layer or class means the active one.
    AddObject {
        shape: Shape,
        #[serde(default)]
        layer: Option<LayerId>,
        #[serde(default)]
        class: Option<ClassId>,
        #[serde(default)]
        attrs: Attributes,
    },
    DeleteObjects {
        ids: Vec<ObjectId>,
    },
    /// Move objects. An ID that appears twice is moved once.
    MoveObjects {
        ids: Vec<ObjectId>,
        #[schemars(with = "[f64; 2]")]
        delta: DVec2,
    },
    /// Change properties of one object. Missing fields stay unchanged.
    ModifyObject {
        id: ObjectId,
        #[serde(default)]
        shape: Option<Shape>,
        #[serde(default)]
        layer: Option<LayerId>,
        #[serde(default)]
        class: Option<ClassId>,
        #[serde(default)]
        attrs: Option<Attributes>,
    },
    /// Change one vertex of a polyline, landscape area or hardscape.
    /// Missing fields stay unchanged. `kind` is a vertex kind such as
    /// `{"kind": "arc", "radius": 50}`.
    SetVertex {
        id: ObjectId,
        index: usize,
        #[serde(default)]
        kind: Option<VertexKind>,
        #[serde(default)]
        #[schemars(with = "Option<[f64; 2]>")]
        p: Option<DVec2>,
    },
    /// Change the record data of one object: `set` merges keys, `remove`
    /// deletes keys. Keys in `set` are applied first.
    SetData {
        id: ObjectId,
        #[serde(default)]
        set: BTreeMap<String, Value>,
        #[serde(default)]
        remove: Vec<String>,
    },
    AddLayer {
        name: String,
        #[serde(default)]
        elevation: f64,
        #[serde(default)]
        scale: Option<f64>,
        #[serde(default)]
        kind: Option<LayerKind>,
    },
    ModifyLayer {
        id: LayerId,
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        visible: Option<bool>,
        #[serde(default)]
        locked: Option<bool>,
        #[serde(default)]
        elevation: Option<f64>,
        #[serde(default)]
        scale: Option<f64>,
    },
    /// Set or clear the import source of a layer (`provenance::LayerSource`). Importers use it for
    /// the layers that they make.
    SetLayerSource {
        id: LayerId,
        #[serde(default)]
        source: Option<crate::provenance::LayerSource>,
    },
    /// Name the site model that the objects of a layer stand on (`site::SITE_KEY` in the data of the
    /// layer), or clear it. Without a name an object uses the site model that covers its place.
    SetLayerSite {
        id: LayerId,
        #[serde(default)]
        site: Option<ObjectId>,
    },
    /// Delete an empty layer.
    DeleteLayer {
        id: LayerId,
    },
    /// Move objects in the stacking order (z-order): to the front or the back of all objects, or
    /// one step forward or backward past the nearest object on the same layer that is not moved.
    Arrange {
        ids: Vec<ObjectId>,
        how: Arrange,
    },
    /// Move a layer to a place in the list of layers (0 is the first). A number past the end
    /// puts it last.
    MoveLayer {
        id: LayerId,
        index: usize,
    },
    AddClass {
        name: String,
        #[serde(default)]
        attrs: Attributes,
    },
    ModifyClass {
        id: ClassId,
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        visible: Option<bool>,
        #[serde(default)]
        attrs: Option<Attributes>,
    },
    /// Delete a class (a tag in the 3D modeler). The objects of the class go to `move_to` (the
    /// default class "None", shown as Untagged, when missing). The default class cannot be deleted.
    /// The active class becomes `move_to` when it was the deleted one.
    DeleteClass {
        id: ClassId,
        #[serde(default)]
        move_to: Option<ClassId>,
    },
    SetActive {
        #[serde(default)]
        layer: Option<LayerId>,
        #[serde(default)]
        class: Option<ClassId>,
    },
    /// Set or clear the georeference of the document.
    SetGeoreference {
        georef: Option<crate::georef::Georeference>,
    },
    /// Replace the display rules: the N/E grid, the phase display and the data visualization.
    SetViewRules {
        rules: Box<crate::viewrules::ViewRules>,
    },
    /// Set or clear the sun (heliodon) of the document.
    SetSun {
        sun: Option<crate::present::SunSettings>,
    },
    /// Put a material on a slot (an object or one of its parts, a style part or a class), or clear the slot.
    SetMaterialSlot {
        target: crate::present::SlotTarget,
        #[serde(default)]
        material: Option<ResourceId>,
    },
    /// Choose the render style of the 3D view, or `null` for the built-in style.
    SetRenderStyle {
        #[serde(default)]
        style: Option<ResourceId>,
    },
    /// Add a resource, for example a plant style. Returns its ID in `created`.
    AddResource {
        name: String,
        body: ResourceBody,
    },
    /// Change the name or content of a resource. Plants that use a plant style follow the change.
    ModifyResource {
        id: ResourceId,
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        body: Option<ResourceBody>,
    },
    /// Delete a resource. If objects use it, the command fails unless `reassign` names
    /// another resource of the same type that takes over.
    DeleteResource {
        id: ResourceId,
        #[serde(default)]
        reassign: Option<ResourceId>,
    },
    /// Add one plant per position, as one step. A plant refers to `style` (if given) and
    /// `overrides` replace style fields. Without a style the plants are by instance, with
    /// the default style fields and the overrides.
    AddPlants {
        #[serde(default)]
        style: Option<ResourceId>,
        #[serde(default)]
        overrides: serde_json::Map<String, Value>,
        #[schemars(with = "Vec<[f64; 2]>")]
        positions: Vec<DVec2>,
        #[serde(default)]
        layer: Option<LayerId>,
        #[serde(default)]
        class: Option<ClassId>,
        /// Random size and rotation, from a seed. Plant `i` gets the same values every time.
        #[serde(default)]
        variation: Option<crate::plants::variation::Variation>,
    },
    /// Link plants to a style, replace their overrides, or unlink them.
    SetPlantStyle {
        ids: Vec<ObjectId>,
        #[serde(default)]
        style: Option<ResourceId>,
        #[serde(default)]
        overrides: Option<serde_json::Map<String, Value>>,
        #[serde(default)]
        unlink: bool,
    },
    /// Set or clear the picture of a plant style, as one step. The picture is stored once as an
    /// `image` resource (a picture with the same hash is reused), and a picture that no style uses
    /// any more is removed. A new picture resource is returned in `created`.
    SetPlantPicture {
        style: ResourceId,
        #[serde(default)]
        picture: Option<Box<crate::picture::ImageResource>>,
    },
    /// Attach a record to objects. `values` are checked against the record format. Fields
    /// without a value get the default. Each object can have a record once.
    AttachRecord {
        ids: Vec<ObjectId>,
        record: ResourceId,
        #[serde(default)]
        values: serde_json::Map<String, Value>,
    },
    /// Remove a record and its values from objects.
    DetachRecord {
        ids: Vec<ObjectId>,
        record: ResourceId,
    },
    /// Change field values of a record that is attached. Other fields stay unchanged.
    SetRecordFields {
        ids: Vec<ObjectId>,
        record: ResourceId,
        values: serde_json::Map<String, Value>,
    },
    /// Add a hardscape: a slab with a `boundary`, or a path when `patch.center` gives the center line.
    /// The patch sets the style, width, slope and so on (see `hardscape::HardscapePatch`).
    AddHardscape {
        #[serde(default)]
        boundary: Option<Vec<Vertex>>,
        #[serde(default)]
        patch: Box<crate::hardscape::HardscapePatch>,
        #[serde(default)]
        layer: Option<LayerId>,
        #[serde(default)]
        class: Option<ClassId>,
        #[serde(default)]
        attrs: Attributes,
    },
    /// Add a landscape area with a boundary, a name and settings (style, holes, drape).
    AddLandscapeArea {
        boundary: Vec<Vertex>,
        #[serde(default)]
        name: String,
        #[serde(default)]
        patch: Box<crate::landscape::LandscapePatch>,
        #[serde(default)]
        layer: Option<LayerId>,
        #[serde(default)]
        class: Option<ClassId>,
        #[serde(default)]
        attrs: Attributes,
    },
    /// Change hardscape settings of one or more hardscapes. Missing fields stay unchanged.
    SetHardscape {
        ids: Vec<ObjectId>,
        patch: crate::hardscape::HardscapePatch,
    },
    /// Change the style, holes or options of landscape areas.
    SetLandscapeArea {
        ids: Vec<ObjectId>,
        patch: crate::landscape::LandscapePatch,
    },
    /// Add a sheet layer with its page settings, as one step. Returns the layer ID in `created`.
    AddSheet {
        name: String,
        #[serde(default)]
        paper: Option<crate::sheets::PaperSize>,
        #[serde(default)]
        orientation: Option<crate::sheets::Orientation>,
        #[serde(default)]
        number: Option<String>,
        #[serde(default)]
        title: Option<String>,
    },
    /// Change the page of a sheet layer. Missing fields stay unchanged.
    /// `paper` is a size id (`a3`, `letter`, ...) or `{custom: {width_mm, height_mm}}`.
    SetSheet {
        layer: LayerId,
        #[serde(default)]
        paper: Option<crate::sheets::PaperSize>,
        #[serde(default)]
        orientation: Option<crate::sheets::Orientation>,
        #[serde(default)]
        number: Option<String>,
        #[serde(default)]
        title: Option<String>,
    },
    /// Change the project data that title blocks show. Missing fields stay unchanged.
    SetProject {
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        client: Option<String>,
        #[serde(default)]
        address: Option<String>,
        #[serde(default)]
        drawn_by: Option<String>,
        #[serde(default)]
        date: Option<String>,
        #[serde(default)]
        revision: Option<String>,
    },
    /// Set the stable project GUID (22 characters of the IFC base64 alphabet). IFC export sets it once.
    SetProjectGuid {
        guid: String,
    },
    /// Store a saved view. A view with the same name is replaced.
    SaveView {
        view: Box<crate::sheets::SavedView>,
    },
    DeleteView {
        name: String,
    },
    /// Make the render style with this name the active one (3D-08). A style of the document wins.
    /// A built-in style (Wireframe, Shaded, Realistic, Hidden Line, Dashed Hidden Line) that the
    /// document does not hold yet is added to it, and its ID is in `created`. One undo step.
    UseRenderStyle {
        name: String,
    },
    /// Give a saved view another name (a scene, MOD-10). The name must be free, and the place in
    /// the list stays.
    RenameView {
        name: String,
        new_name: String,
    },
    /// Move a saved view to place `to` of the list (0 is first). A place past the end means last.
    /// The order of the list is the order of the scenes.
    MoveView {
        name: String,
        to: usize,
    },
    /// Apply a saved view: layer and class visibility, the active layer and class and the render
    /// style (a style of the document, or a built-in style that the document gets). The camera
    /// part (zoom, pan, 3D view) is for the host to apply.
    RestoreView {
        name: String,
    },
    /// Place a worksheet in the drawing as a table. `at` is the top left corner and `size` the
    /// frame in mm (paper mm on a sheet layer). The table is drawn from the calculated worksheet.
    AddWorksheetTable {
        worksheet: ResourceId,
        #[schemars(with = "[f64; 2]")]
        at: DVec2,
        #[schemars(with = "[f64; 2]")]
        size: DVec2,
        #[serde(default)]
        text_height: Option<f64>,
        #[serde(default)]
        layer: Option<LayerId>,
        #[serde(default)]
        class: Option<ClassId>,
        #[serde(default)]
        attrs: Attributes,
    },
    /// Change tables: the worksheet, the text height or the size of the frame (the top left corner stays).
    SetWorksheetTable {
        ids: Vec<ObjectId>,
        #[serde(default)]
        worksheet: Option<ResourceId>,
        #[serde(default)]
        text_height: Option<f64>,
        #[serde(default)]
        #[schemars(with = "Option<[f64; 2]>")]
        size: Option<DVec2>,
    },
    /// Make a group of objects. They must be on one layer and in the same group (or in none).
    /// A click on a group selects it as a whole. Returns the ID of the group in `created`.
    Group {
        ids: Vec<ObjectId>,
        #[serde(default)]
        name: Option<String>,
    },
    /// Add an object as a member of a group (on the layer of the group). Use it when you draw inside a group
    /// you have entered. Returns the ID of the object in `created`.
    AddObjectIn {
        parent: ObjectId,
        shape: Shape,
        #[serde(default)]
        class: Option<ClassId>,
        #[serde(default)]
        attrs: Attributes,
        /// The ID of the new object. Without one a new ID is made. A program that makes the same
        /// objects again and again (the shapes of a plug-in object) gives IDs that follow from the
        /// source (`Uid::derive`), so two users who do it at the same time make the same IDs. It
        /// fails if an object with this ID exists.
        #[serde(default)]
        id: Option<ObjectId>,
    },
    /// Move objects into a group (`parent`) or out of all groups (no parent). The objects must be on the
    /// layer of the group. A group that loses its last member goes.
    SetParent {
        ids: Vec<ObjectId>,
        #[serde(default)]
        parent: Option<ObjectId>,
    },
    /// Dissolve groups by one level: the members stay (in the group above, if any) and the group object goes.
    Ungroup {
        ids: Vec<ObjectId>,
    },
    /// Turn objects about a point. A group turns as one unit. Angles are radians, counterclockwise.
    /// Hardscapes, landscape areas and site models cannot be turned.
    RotateObjects {
        ids: Vec<ObjectId>,
        #[schemars(with = "[f64; 2]")]
        center: DVec2,
        angle: f64,
    },
    /// Copy objects and move the copies by `delta`. A group is copied with its members. Returns the
    /// IDs of the copies of `ids` in `created`, then the IDs of copied members.
    CopyObjects {
        ids: Vec<ObjectId>,
        #[serde(default)]
        #[schemars(with = "[f64; 2]")]
        delta: DVec2,
    },
    /// Make a symbol definition from objects (groups count as their members). The insertion point is
    /// in the drawing (default: the center of the objects). With `replace` the objects are replaced by one instance.
    /// Returns the ID of the definition and then, with `replace`, the ID of the instance in `created`.
    CreateSymbol {
        name: String,
        ids: Vec<ObjectId>,
        #[serde(default)]
        #[schemars(with = "Option<[f64; 2]>")]
        insertion: Option<DVec2>,
        #[serde(default)]
        replace: bool,
    },
    /// Replace symbol instances by groups of plain objects.
    ConvertSymbolToGroup {
        ids: Vec<ObjectId>,
    },
    /// Edit the definition of a symbol in place: its 2D components become a group at the instance
    /// (the instance is hidden meanwhile). Returns the ID of the group in `created`.
    EditSymbol {
        id: ObjectId,
    },
    /// End editing in place: the objects of the edit group become the 2D components of the definition.
    ExitSymbolEdit {
        group: ObjectId,
    },
    /// Set the visibility mode of layers and classes: visible, grey (drawn in grey, cannot be
    /// picked or edited) or invisible. See `crate::visibility`.
    SetVisibility {
        #[serde(default)]
        layers: Vec<LayerId>,
        #[serde(default)]
        classes: Vec<ClassId>,
        mode: crate::visibility::VisMode,
    },
    /// Scale, mirror, turn or move objects (a group as one unit), in place or as copies. With
    /// `copy` the originals stay and the copies are returned in `created`. See `edit2d::Transform`.
    TransformObjects {
        ids: Vec<ObjectId>,
        transform: crate::edit2d::Transform,
        #[serde(default)]
        copy: bool,
    },
    /// Add an object with a new shape that takes everything else from `source`: layer, class,
    /// attributes, group and record data (not the transient editing keys of symbols). The edit
    /// tools use it for the pieces they cut from an object. Returns the ID in `created`.
    AddObjectLike {
        source: ObjectId,
        shape: Shape,
    },
    /// Duplicate array: linear, rectangular or circular copies of objects (a group as one unit).
    /// Returns the IDs of the copies of `ids` in `created`. See `edit2d::ArrayParams`.
    ArrayObjects {
        ids: Vec<ObjectId>,
        array: crate::edit2d::ArrayParams,
    },
    /// Move, turn or scale objects in 3D, or copy them (MOD-05; the 3D tools of the modeler). The
    /// map `matrix` has 12 numbers (the three columns of the 3x3 part, then the translation) in
    /// world coordinates (the `z` includes the elevation of the layer). Surface models and
    /// component instances take any affine map through their transform (a turn about any axis,
    /// a stretch along any axes, a shear). Plan objects (plants, hardscapes, site models, symbols,
    /// extrudes and the like) take only maps that keep the vertical: a move (its height is
    /// ignored, with a note: their heights come from their layer), a turn about a vertical axis,
    /// and a scale in the plan, with the rules of `TransformObjects`. A group moves as one unit.
    /// With `copy` the originals stay; `count` copies are made, the first placed by the map, the
    /// next by the map applied twice, and so on (an array along a vector, or around an axis), and
    /// their IDs are returned in `created`, copy by copy. One undo step.
    TransformObjects3d {
        ids: Vec<ObjectId>,
        matrix: [f64; 12],
        #[serde(default)]
        copy: bool,
        #[serde(default = "one")]
        count: u32,
    },
    /// Add a review issue (REV-04). A nil `issue.id` (and nil viewpoint ids) make new IDs; an ID
    /// from a BCF file stays. `pictures` are the PNG snapshots of the viewpoints: each becomes an
    /// `image` resource, once per hash. Returns the ID of the issue first in `created`, then those
    /// of its viewpoints.
    AddIssue {
        issue: Box<crate::issue::Issue>,
        #[serde(default)]
        pictures: Vec<crate::picture::ImageResource>,
    },
    /// Change fields of an issue. Fields that are left out stay. `now` is the new change time
    /// (milliseconds since 1970). A patch that changes nothing makes no undo step.
    ModifyIssue {
        id: crate::issue::IssueId,
        patch: Box<crate::issue::IssuePatch>,
        now: i64,
    },
    /// Delete an issue with its comments. A snapshot picture that no other viewpoint uses goes too.
    DeleteIssue {
        id: crate::issue::IssueId,
    },
    /// Add a comment to the thread of an issue. A nil `comment.id` makes a new ID (returned in
    /// `created`).
    AddIssueComment {
        comment: Box<crate::issue::Comment>,
    },
    /// Change the text of a comment. `now` is the edit time.
    EditIssueComment {
        id: crate::issue::CommentId,
        text: String,
        now: i64,
    },
    /// Delete a comment.
    DeleteIssueComment {
        id: crate::issue::CommentId,
    },
    /// Add a viewpoint to an issue, with its PNG snapshot if it has one. Returns the ID in
    /// `created`.
    AddIssueViewpoint {
        issue: crate::issue::IssueId,
        viewpoint: Box<crate::issue::Viewpoint>,
        #[serde(default)]
        picture: Option<Box<crate::picture::ImageResource>>,
        now: i64,
    },
    /// Replace a viewpoint of an issue (the one with the same ID) with a new one, for example a
    /// new camera or a new snapshot. A snapshot that no viewpoint uses any more goes.
    ModifyIssueViewpoint {
        issue: crate::issue::IssueId,
        viewpoint: Box<crate::issue::Viewpoint>,
        #[serde(default)]
        picture: Option<Box<crate::picture::ImageResource>>,
        now: i64,
    },
    /// Delete a viewpoint of an issue. Comments that referred to it keep their text.
    DeleteIssueViewpoint {
        issue: crate::issue::IssueId,
        viewpoint: crate::issue::ViewpointId,
        now: i64,
    },
    /// Add a markup (REV-11, `crate::markup`): ink drawn on a view, with its viewpoint and its
    /// marks. A nil `markup.id` makes a new ID (returned first in `created`). Marks without a
    /// number get one. One undo step.
    AddMarkup {
        markup: Box<crate::markup::Markup>,
    },
    /// Change the name, the note or the issue of a markup. A patch that changes nothing makes no
    /// undo step.
    ModifyMarkup {
        id: crate::markup::MarkupId,
        patch: Box<crate::markup::MarkupPatch>,
    },
    /// Delete a markup with its marks.
    DeleteMarkup {
        id: crate::markup::MarkupId,
    },
    /// Add a mark to a markup. A mark number of 0 makes the next number (returned in `created`
    /// as the markup ID is not new, the number is in the `report` of the outcome as `mark`).
    /// One undo step, so one drawn stroke is one step.
    AddMark {
        markup: crate::markup::MarkupId,
        mark: Box<crate::markup::Mark>,
    },
    /// Delete one mark of a markup.
    DeleteMark {
        markup: crate::markup::MarkupId,
        mark: u32,
    },
    /// Change the colour or the width of a mark.
    SetMarkStyle {
        markup: crate::markup::MarkupId,
        mark: u32,
        #[serde(default)]
        color: Option<crate::markup::Rgb>,
        #[serde(default)]
        width: Option<f64>,
    },
    /// Delete all marks of a markup. The markup, its viewpoint and its note stay.
    ClearMarkup {
        markup: crate::markup::MarkupId,
    },
    /// Edit a surface model (MOD-06, see `crate::surface`): add edges, erase edges or faces, or
    /// reverse faces. One undo step; an edit that fails changes nothing.
    EditSurface {
        id: ObjectId,
        edit: crate::surface::Edit,
    },
    /// Mesh to surface model (MOD-12, see `crate::surface::surface_from_triangles`): the mesh
    /// object `id` (`mesh3d`) becomes a surface model, in place (same ID, layer, class and
    /// data). Vertices within `tolerance` mm weld (default: the length tolerance of surface
    /// models), triangles in one plane merge into faces with holes, and with `merge` false every
    /// triangle stays a face. `soften_below_angle` (degrees, 0 to 180) softens the edges under
    /// the angle with the soften engine of MOD-08. A mesh over the limits of a surface model
    /// (vertices, edges, faces, loop vertices) is refused with the counts and nothing changes.
    /// One undo step. The outcome has a `report` with the counts.
    Mesh3dToSurface {
        id: ObjectId,
        #[serde(default)]
        tolerance: Option<f64>,
        #[serde(default)]
        soften_below_angle: Option<f64>,
        #[serde(default = "yes")]
        merge: bool,
    },
    /// Make Group (MOD-07, see `crate::component`): the chosen faces and edges of the surface model
    /// `model` and the chosen `objects` (groups, component instances, whole surface models) go into
    /// a new group. The geometry moves into a surface model of its own (same ids and placement), so
    /// it no longer welds to the rest. The objects and the model must be on one layer and in one
    /// group. Returns the ID of the group, then the ID of the new surface model, if one was made.
    MakeGroup {
        #[serde(default)]
        model: Option<ObjectId>,
        #[serde(default)]
        faces: Vec<crate::surface::FaceId>,
        #[serde(default)]
        edges: Vec<crate::surface::EdgeId>,
        #[serde(default)]
        objects: Vec<ObjectId>,
        #[serde(default)]
        name: Option<String>,
    },
    /// Make Component: the same choice as `MakeGroup` becomes the parts of a new component
    /// definition (a symbol), and, with `replace` (default true), one instance takes its place.
    /// Returns the ID of the definition, then the ID of the instance.
    MakeComponent {
        name: String,
        #[serde(default)]
        model: Option<ObjectId>,
        #[serde(default)]
        faces: Vec<crate::surface::FaceId>,
        #[serde(default)]
        edges: Vec<crate::surface::EdgeId>,
        #[serde(default)]
        objects: Vec<ObjectId>,
        #[serde(default = "yes")]
        replace: bool,
    },
    /// Explode groups and component instances: their surface models merge into the surface model of
    /// the level (the first one among the siblings, else the first one of the group becomes it),
    /// welding and making faces by the rules of surface models; groups and instances inside move up
    /// one level. An instance that was the last user of its definition takes the definition with it.
    Explode {
        ids: Vec<ObjectId>,
    },
    /// Make Unique: each instance gets a copy of its definition. Instances in one call that share a
    /// definition share the copy. Fails for an instance that is the only user of its definition.
    MakeUnique {
        ids: Vec<ObjectId>,
    },
    /// Edit Component: the parts of the definition become objects in an edit group at the instance
    /// (the instance is hidden meanwhile). Returns the ID of the edit group.
    EditComponent {
        id: ObjectId,
    },
    /// Close Component: the objects of the edit group become the parts of the definition, and every
    /// instance shows the change. If somebody else changed the definition while it was open, the
    /// close is refused (a conflict) unless `resolve` says what to do: `keep_as_new` keeps this
    /// edit as a new component for this instance, `discard` throws this edit away.
    CloseComponent {
        group: ObjectId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        resolve: Option<crate::component::Resolve>,
    },
    /// Hide (`hidden: true`) or show the objects and the members of the groups among them (MOD-05).
    /// The mark is the data key `kadakas.hidden`, which `set_data` cannot write. A hidden object
    /// stays in the document. Views, picking and exports leave it out.
    SetHidden {
        ids: Vec<ObjectId>,
        hidden: bool,
    },
    /// Several commands as one undo step. Stops at the first error.
    Batch {
        commands: Vec<Command>,
    },
}

/// The run of [`Editor::execute_stepwise`]: the document as it is now, and a way to run the next
/// command on it.
pub struct StepRun<'a, 'b> {
    tx: &'b mut Tx<'a>,
    out: &'b mut Outcome,
    limits: (usize, u64),
}

impl StepRun<'_, '_> {
    /// The document, with the changes of the commands that ran before.
    pub fn doc(&self) -> &Document {
        self.tx.doc
    }

    /// The IDs of the objects, layers and classes that the commands so far made, in order.
    pub fn created(&self) -> &[Uid] {
        &self.out.created
    }

    /// The notes of the commands so far (see [`Outcome::notes`]), in order. A caller that runs
    /// one command reads what that command added from the length before and after.
    pub fn notes(&self) -> &[String] {
        &self.out.notes
    }

    /// Runs one command. An error ends the step and the editor takes back the commands that ran.
    pub fn run(&mut self, cmd: &Command) -> Result<(), CommandError> {
        check_picture_limits(self.limits, cmd)?;
        self.tx.run(cmd, self.out)
    }
}

/// Refuses a command with a picture that is over the limits `(bytes, pixels)`.
fn check_picture_limits((bytes, pixels): (usize, u64), cmd: &Command) -> Result<(), CommandError> {
    let mut found = Vec::new();
    cmd.pictures(&mut found);
    for p in found {
        // A picture that stays in the file has a size up to 2 bytes too big (the padding is
        // not known without reading it): give it that much room, so a file of exactly the
        // limit is never refused for it.
        let len = if p.data.is_lazy() {
            p.byte_len().saturating_sub(2)
        } else {
            p.byte_len()
        };
        if len > bytes {
            return Err(CommandError::Invalid(format!(
                "the picture file is larger than {bytes} bytes"
            )));
        }
        if u64::from(p.width) * u64::from(p.height) > pixels {
            return Err(CommandError::Invalid(format!(
                "the picture has more than {pixels} pixels"
            )));
        }
    }
    Ok(())
}

#[derive(Debug, thiserror::Error, PartialEq)]
pub enum CommandError {
    #[error("object {0} does not exist")]
    NoObject(ObjectId),
    #[error("layer {0} does not exist")]
    NoLayer(LayerId),
    #[error("class {0} does not exist")]
    NoClass(ClassId),
    #[error("layer {0} is locked")]
    LayerLocked(LayerId),
    #[error("layer {0} is not empty")]
    LayerNotEmpty(LayerId),
    #[error("a document must keep at least one layer")]
    LastLayer,
    #[error("resource {0} does not exist")]
    NoResource(ResourceId),
    #[error("resource {0} is used by {1} object(s). Reassign them to another resource first")]
    ResourceInUse(ResourceId, usize),
    #[error("issue {0} does not exist")]
    NoIssue(crate::issue::IssueId),
    #[error("comment {0} does not exist")]
    NoComment(crate::issue::CommentId),
    #[error("markup {0} does not exist")]
    NoMarkup(crate::markup::MarkupId),
    #[error("markup {0} has no mark {1}")]
    NoMark(crate::markup::MarkupId, u32),
    #[error("invalid value: {0}")]
    Invalid(String),
    /// An edit of a surface model was refused (MOD-11 keeps the reason typed, so that the API can
    /// give a stable id without running the edit again).
    #[error("invalid value: {0}")]
    Surface(crate::surface::SurfaceError),
    /// A mesh could not become a surface model (MOD-12): the typed reason keeps the counts.
    #[error("{0}")]
    MeshToSurface(crate::surface::ConvertError),
}

/// Result of a successful command.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Outcome {
    /// IDs of new objects, layers and classes, in creation order.
    pub created: Vec<Uid>,
    /// What the command changed that was not asked for, in words (for example the material of a
    /// face that merged into another face in `edit_surface`). Left out when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
    /// A report that the command makes for its caller (for example the counts of
    /// `mesh3d_to_surface`). Left out when empty.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub report: Option<serde_json::Value>,
    /// How many objects lost their exact data (see `exact`) to the caps on its size. The notes
    /// say it in words; the count lets a program say it in the language of the person.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub exact_capped: usize,
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

/// Snapshot of the document parts that are not objects.
#[derive(Clone, Debug, PartialEq)]
struct Meta {
    drawing: crate::sheets::Drawing,
    layers: Vec<Layer>,
    classes: Vec<Class>,
    resources: Resources,
    active_layer: LayerId,
    active_class: ClassId,
    georef: Option<crate::georef::Georeference>,
}

impl Command {
    /// The pictures that this command brings into the document, those of the commands in a batch
    /// too.
    pub fn pictures<'a>(&'a self, out: &mut Vec<&'a crate::picture::ImageResource>) {
        match self {
            Command::SetPlantPicture {
                picture: Some(p), ..
            } => out.push(p),
            Command::AddResource {
                body: ResourceBody::Image(i),
                ..
            } => out.push(i),
            Command::ModifyResource {
                body: Some(ResourceBody::Image(i)),
                ..
            } => out.push(i),
            Command::AddIssue { pictures, .. } => out.extend(pictures.iter()),
            Command::AddIssueViewpoint {
                picture: Some(p), ..
            }
            | Command::ModifyIssueViewpoint {
                picture: Some(p), ..
            } => out.push(p),
            Command::Batch { commands } => commands.iter().for_each(|c| c.pictures(out)),
            _ => {}
        }
    }
}

impl Meta {
    fn of(doc: &Document) -> Self {
        Meta {
            drawing: doc.drawing.clone(),
            layers: doc.layers.clone(),
            classes: doc.classes.clone(),
            resources: doc.resources.clone(),
            active_layer: doc.active_layer,
            active_class: doc.active_class,
            georef: doc.georef.clone(),
        }
    }

    fn restore(&self, doc: &mut Document) {
        doc.drawing = self.drawing.clone();
        doc.layers = self.layers.clone();
        doc.classes = self.classes.clone();
        doc.resources = self.resources.clone();
        doc.active_layer = self.active_layer;
        doc.active_class = self.active_class;
        doc.georef = self.georef.clone();
    }

    fn is_finite(&self) -> bool {
        self.drawing
            .saved_views
            .iter()
            .all(crate::sheets::SavedView::is_finite)
            && self
                .layers
                .iter()
                .all(|l| l.elevation.is_finite() && l.scale.is_finite())
            && self.classes.iter().all(|c| c.attrs.is_finite())
    }
}

/// Up to this many removed objects are put back one by one. More are
/// merged in one pass over the object list.
const FEW: usize = 8;

/// The change that one command made, with enough data to undo and redo it.
/// It holds only what changed: no copy of the whole object list.
#[derive(Clone, Debug)]
pub struct Patch {
    /// Removed objects with their index in the z-order before the command, ascending.
    removed: Vec<(usize, Object)>,
    /// New objects with their index in the z-order after the command, ascending.
    added: Vec<(usize, Object)>,
    /// Objects that changed in place, as (before, after).
    modified: Vec<(Object, Object)>,
    meta: Option<(Meta, Meta)>,
    /// The history of versions before and after, if the step changed it. It is apart from `meta`
    /// so that a new version does not copy the layers, classes and resources into the step.
    history: Option<(Option<HistoryData>, Option<HistoryData>)>,
    /// The issues before and after, if the step changed them (REV-04). The data is shared
    /// (`Arc`), so a step that did not touch the issues holds nothing.
    issues: Option<(crate::issue::Issues, crate::issue::Issues)>,
    /// The markups before and after, if the step changed them (REV-11). Shared like the issues.
    markups: Option<(crate::markup::Markups, crate::markup::Markups)>,
    /// A rough size in bytes, for the history limit (see [`Editor::set_history_limit`]).
    bytes: u64,
    /// The identity of the step, which stays through undo and redo (revisions do not). Counts
    /// from 1 in one editor; 0 only while the patch is being made.
    serial: u64,
    /// Who made the step.
    origin: Origin,
}

/// Costs in the estimate of the size of a patch, in bytes.
const OBJECT_BYTES: u64 = 320;
const META_PART_BYTES: u64 = 200;
/// What a picture resource counts in a patch. The text itself is shared and counts once, in the
/// document.
const IMAGE_PART_BYTES: u64 = 1024;

pub(crate) fn object_bytes(o: &Object) -> u64 {
    OBJECT_BYTES
        + match &o.shape {
            Shape::Underlay(u) => u.png.resident_len() as u64,
            Shape::SurfaceModel(s) => s.approx_bytes(),
            _ => 0,
        }
}

fn issue_pairs<'a>(
    l: &[&'a crate::issue::Issue],
) -> Vec<(crate::issue::IssueId, &'a crate::issue::Issue)> {
    l.iter().map(|x| (x.id, *x)).collect()
}

fn comment_pairs<'a>(
    l: &[&'a crate::issue::Comment],
) -> Vec<(crate::issue::CommentId, &'a crate::issue::Comment)> {
    l.iter().map(|x| (x.id, *x)).collect()
}

/// The issues and comments that differ between two states. A change of a comment is also a
/// change of its issue, so a follower of the issues sees the activity. Only the chunks of the two
/// lists that the states do not share are compared: the rest did not change.
fn issue_changes(
    old: &crate::issue::Issues,
    new: &crate::issue::Issues,
    added: &mut IdsByKind,
    changed: &mut IdsByKind,
    removed: &mut IdsByKind,
) {
    if old == new {
        return;
    }
    let ((old_i, new_i), (old_c, new_c)) = new.unshared(old);
    let (a, c, r) = change::diff_by_id(&issue_pairs(&old_i), &issue_pairs(&new_i));
    (added.issues, changed.issues, removed.issues) = (a, c, r);
    let (a, c, r) = change::diff_by_id(&comment_pairs(&old_c), &comment_pairs(&new_c));
    (added.comments, changed.comments, removed.comments) = (a, c, r);
    let mut touched = Vec::new();
    for cid in added
        .comments
        .iter()
        .chain(&changed.comments)
        .chain(&removed.comments)
    {
        if let Some(c) = new_c.iter().chain(&old_c).find(|c| c.id == *cid) {
            touched.push(c.issue);
        }
    }
    for id in touched {
        if !changed.issues.contains(&id)
            && !added.issues.contains(&id)
            && !removed.issues.contains(&id)
        {
            changed.issues.push(id);
        }
    }
}

impl Meta {
    /// A rough size in bytes.
    fn approx_bytes(&self) -> u64 {
        // A picture is shared text: the steps of the history point to the same text. It counts as a
        // fixed cost, and the sum does not serialize megabytes of text.
        let resources: u64 = self
            .resources
            .iter()
            .map(|r| match &r.body {
                ResourceBody::Image(_) | ResourceBody::ImportBase(_) => IMAGE_PART_BYTES,
                _ => serde_json::to_vec(r).map_or(META_PART_BYTES, |v| v.len() as u64),
            })
            .sum();
        (self.layers.len() + self.classes.len()) as u64 * META_PART_BYTES + resources + 512
    }
}

impl Patch {
    /// What this patch changes, as a change set (forward) or what its undo changes (backward).
    fn change_set(&self, forward: bool, revision: u64, op: &str, origin: Origin) -> ChangeSet {
        let ids = |list: &[(usize, Object)]| list.iter().map(|(_, o)| o.id).collect::<Vec<_>>();
        let modified: Vec<ObjectId> = self.modified.iter().map(|(b, _)| b.id).collect();
        let (new, changed, gone) =
            change::object_changes(&ids(&self.added), &ids(&self.removed), &modified, forward);
        let mut added = IdsByKind {
            objects: new,
            ..Default::default()
        };
        let mut changed = IdsByKind {
            objects: changed,
            ..Default::default()
        };
        let mut removed = IdsByKind {
            objects: gone,
            ..Default::default()
        };
        let mut document = DocumentChanged {
            history: self.history.is_some(),
            ..DocumentChanged::default()
        };
        if let Some((before, after)) = &self.issues {
            let (old, new) = if forward {
                (before, after)
            } else {
                (after, before)
            };
            issue_changes(old, new, &mut added, &mut changed, &mut removed);
        }
        let markups_changed = self.markups.is_some();
        if let Some((before, after)) = &self.meta {
            let (old, new) = if forward {
                (before, after)
            } else {
                (after, before)
            };
            fn layers(m: &Meta) -> Vec<(LayerId, &Layer)> {
                m.layers.iter().map(|l| (l.id, l)).collect()
            }
            fn classes(m: &Meta) -> Vec<(ClassId, &Class)> {
                m.classes.iter().map(|l| (l.id, l)).collect()
            }
            fn resources(m: &Meta) -> Vec<(ResourceId, &Resource)> {
                m.resources.iter().map(|l| (l.id, l)).collect()
            }
            let (a, c, r) = change::diff_by_id(&layers(old), &layers(new));
            (added.layers, changed.layers, removed.layers) = (a, c, r);
            let (a, c, r) = change::diff_by_id(&classes(old), &classes(new));
            (added.classes, changed.classes, removed.classes) = (a, c, r);
            let (a, c, r) = change::diff_by_id(&resources(old), &resources(new));
            (added.resources, changed.resources, removed.resources) = (a, c, r);
            document = DocumentChanged {
                active_layer: old.active_layer != new.active_layer,
                active_class: old.active_class != new.active_class,
                georef: old.georef != new.georef,
                drawing: old.drawing != new.drawing,
                history: self.history.is_some(),
                markups: false,
            };
        }
        document.markups = markups_changed;
        ChangeSet {
            revision,
            op: op.to_string(),
            origin,
            added,
            changed,
            removed,
            document,
            detail: None,
        }
    }

    fn is_empty(&self) -> bool {
        self.removed.is_empty()
            && self.added.is_empty()
            && self.modified.is_empty()
            && self.meta.is_none()
            && self.history.is_none()
            && self.issues.is_none()
            && self.markups.is_none()
    }

    fn apply(&self, doc: &mut Document, forward: bool) {
        if forward {
            for (_, after) in &self.modified {
                if let Some(slot) = doc.objects.get_mut(&after.id) {
                    *slot = after.clone();
                }
            }
            remove_at(&mut doc.objects, &self.removed);
            insert_at(&mut doc.objects, &self.added);
        } else {
            remove_at(&mut doc.objects, &self.added);
            insert_at(&mut doc.objects, &self.removed);
            for (before, _) in &self.modified {
                if let Some(slot) = doc.objects.get_mut(&before.id) {
                    *slot = before.clone();
                }
            }
        }
        if let Some((before, after)) = &self.meta {
            if forward { after } else { before }.restore(doc);
        }
        if let Some((before, after)) = &self.history {
            doc.history = if forward { after } else { before }.clone();
        }
        if let Some((before, after)) = &self.issues {
            doc.issues = if forward { after } else { before }.clone();
        }
        if let Some((before, after)) = &self.markups {
            doc.markups = if forward { after } else { before }.clone();
        }
    }
}

// Counts the calls that move all later entries of the list (`shift_insert`, `shift_remove`): each
// costs the size of the list, so a restore must make few of them. Tests read it.
#[cfg(test)]
thread_local! {
    static SHIFTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Removes the objects at these (ascending) indices.
fn remove_at(objects: &mut Objects, items: &[(usize, Object)]) {
    debug_assert!(
        items.windows(2).all(|w| w[0].0 < w[1].0),
        "indices must ascend"
    );
    if items.len() <= FEW {
        for (index, _) in items.iter().rev() {
            #[cfg(test)]
            SHIFTS.with(|c| c.set(c.get() + 1));
            objects.shift_remove_index(*index);
        }
        return;
    }
    let mut skip = items.iter().map(|(i, _)| *i).peekable();
    let old = std::mem::take(objects);
    for (i, (id, o)) in old.into_iter().enumerate() {
        if skip.peek() == Some(&i) {
            skip.next();
        } else {
            objects.insert(id, o);
        }
    }
}

/// Inserts objects so that each ends up at its (ascending) index.
fn insert_at(objects: &mut Objects, items: &[(usize, Object)]) {
    debug_assert!(
        items.windows(2).all(|w| w[0].0 < w[1].0),
        "indices must ascend"
    );
    if items.len() <= FEW {
        for (index, o) in items {
            #[cfg(test)]
            SHIFTS.with(|c| c.set(c.get() + 1));
            objects.shift_insert(*index, o.id, o.clone());
        }
        return;
    }
    let old = std::mem::take(objects);
    let mut rest = old.into_iter();
    let mut pending = items.iter().peekable();
    let total = rest.len() + items.len();
    for i in 0..total {
        if let Some((_, o)) = pending.next_if(|(index, _)| *index == i) {
            objects.insert(o.id, o.clone());
        } else if let Some((id, o)) = rest.next() {
            objects.insert(id, o);
        }
    }
}

fn yes() -> bool {
    true
}

fn one() -> u32 {
    1
}

/// Removes repeated IDs and keeps the first of each.
fn unique(ids: &[ObjectId]) -> Vec<ObjectId> {
    let mut seen = HashSet::with_capacity(ids.len());
    ids.iter().copied().filter(|id| seen.insert(*id)).collect()
}

/// The items of the longest run that is increasing in the second field. Items are in the order of
/// the first list. O(n log n).
fn longest_increasing(items: &[(ObjectId, usize)]) -> Vec<ObjectId> {
    // tails[k]: the index of the item that ends the best run of length k + 1.
    let mut tails: Vec<usize> = Vec::new();
    let mut prev: Vec<Option<usize>> = vec![None; items.len()];
    for (i, (_, p)) in items.iter().enumerate() {
        let k = tails.partition_point(|t| items[*t].1 < *p);
        prev[i] = k.checked_sub(1).map(|j| tails[j]);
        if k == tails.len() {
            tails.push(i);
        } else {
            tails[k] = i;
        }
    }
    let mut out = Vec::new();
    let mut at = tails.last().copied();
    while let Some(i) = at {
        out.push(items[i].0);
        at = prev[i];
    }
    out.reverse();
    out
}

/// Turns indices in the current object list into indices before earlier
/// removals. `removed` and `current` must be ascending.
fn indices_before(removed: &[usize], current: &[usize]) -> Vec<usize> {
    let mut j = 0;
    current
        .iter()
        .map(|&c| {
            while j < removed.len() && removed[j] <= c + j {
                j += 1;
            }
            c + j
        })
        .collect()
}

/// Records what a command changes, to build its `Patch`.
struct Tx<'a> {
    doc: &'a mut Document,
    /// Objects that existed before the command, as they were before their first change.
    before: IndexMap<ObjectId, Object>,
    /// Objects that the command created and has not removed, in creation order.
    added: Vec<ObjectId>,
    added_set: HashSet<ObjectId>,
    /// Pre-existing objects that the command removed: (index before the command, ID), ascending.
    removed: Vec<(usize, ObjectId)>,
    /// How many `Batch` commands are running (nested). A batch brings the annotations up to date
    /// once, at its end, so a command that changes only data (`SetData`) does not scan all objects
    /// each time.
    batch_depth: usize,
    /// What the caps on exact data took away in this command (`cap_exact`).
    exact_notes: Vec<String>,
    exact_capped: usize,
}

impl<'a> Tx<'a> {
    fn new(doc: &'a mut Document) -> Self {
        Tx {
            doc,
            before: IndexMap::new(),
            added: Vec::new(),
            added_set: HashSet::new(),
            removed: Vec::new(),
            batch_depth: 0,
            exact_notes: Vec::new(),
            exact_capped: 0,
        }
    }

    /// Call before changing an object that may be older than this command.
    /// Removes the names (`site::SITE_KEY`, in the data of objects and layers) that point at the
    /// site models in `gone`, in the same step as their deletion, so that undo brings them back.
    fn forget_site_names(&mut self, gone: &[ObjectId]) {
        if gone.is_empty() {
            return;
        }
        let points_at = |v: &Value| {
            v.as_str()
                .and_then(crate::uid::Uid::parse)
                .is_some_and(|u| gone.contains(&ObjectId(u)))
        };
        let named: Vec<ObjectId> = self
            .doc
            .objects
            .values()
            .filter(|o| o.data.get(crate::site::SITE_KEY).is_some_and(points_at))
            .map(|o| o.id)
            .collect();
        for id in named {
            self.touch(id);
            if let Some(o) = self.doc.object_mut(id) {
                o.data.remove(crate::site::SITE_KEY);
            }
        }
        for l in self.doc.layers.iter_mut() {
            if l.extra.get(crate::site::SITE_KEY).is_some_and(points_at) {
                l.extra.remove(crate::site::SITE_KEY);
            }
        }
    }

    fn touch(&mut self, id: ObjectId) {
        if !self.before.contains_key(&id)
            && !self.added_set.contains(&id)
            && let Some(o) = self.doc.object(id)
        {
            self.before.insert(id, o.clone());
        }
    }

    fn editable(&self, id: ObjectId) -> Result<(), CommandError> {
        let obj = self.doc.object(id).ok_or(CommandError::NoObject(id))?;
        self.check_layer(obj.layer)?;
        if self.doc.drawing.grey.classes.contains(&obj.class) {
            return Err(CommandError::Invalid(format!(
                "object {id} is in a grey class and cannot be edited. Make the class visible first"
            )));
        }
        Ok(())
    }

    fn check_layer(&self, id: LayerId) -> Result<(), CommandError> {
        match self.doc.layer(id) {
            None => Err(CommandError::NoLayer(id)),
            Some(l) if l.locked => Err(CommandError::LayerLocked(id)),
            Some(_) if self.doc.drawing.grey.layers.contains(&id) => {
                Err(CommandError::Invalid(format!(
                    "layer {id} is grey: its objects cannot be selected or edited. Make it visible first"
                )))
            }
            Some(_) => Ok(()),
        }
    }

    /// Gives an object that this command made another ID.
    fn rename_new(&mut self, old: ObjectId, new: ObjectId) -> Result<(), CommandError> {
        if old == new {
            return Ok(());
        }
        if self.doc.objects.contains_key(&new) {
            return Err(CommandError::Invalid(format!(
                "an object with the ID {new} exists"
            )));
        }
        let at = self
            .doc
            .objects
            .get_index_of(&old)
            .expect("made by this command");
        let (_, mut o) = self.doc.objects.shift_remove_index(at).expect("checked");
        o.id = new;
        self.doc.objects.shift_insert(at, new, o);
        for id in self.added.iter_mut().filter(|i| **i == old) {
            *id = new;
        }
        if self.added_set.remove(&old) {
            self.added_set.insert(new);
        }
        Ok(())
    }

    fn alloc(&mut self) -> Result<Uid, CommandError> {
        Ok(self.doc.alloc_id())
    }

    fn check_class(&self, id: ClassId) -> Result<(), CommandError> {
        self.doc
            .class(id)
            .map(|_| ())
            .ok_or(CommandError::NoClass(id))
    }

    /// Removes objects that exist and are editable. Objects made by this same command just disappear. Older ones are recorded.
    fn remove_objects(&mut self, ids: Vec<ObjectId>) {
        let new: HashSet<ObjectId> = ids
            .iter()
            .copied()
            .filter(|id| self.added_set.contains(id))
            .collect();
        let old: Vec<ObjectId> = ids.iter().copied().filter(|id| !new.contains(id)).collect();
        let mut current: Vec<(usize, ObjectId)> = old
            .iter()
            .map(|&id| (self.doc.objects.get_index_of(&id).expect("checked"), id))
            .collect();
        current.sort_unstable();
        let before_idx = indices_before(
            &self.removed.iter().map(|(i, _)| *i).collect::<Vec<_>>(),
            &current.iter().map(|(i, _)| *i).collect::<Vec<_>>(),
        );
        for &(_, id) in &current {
            self.touch(id);
        }
        self.removed.extend(
            before_idx
                .into_iter()
                .zip(current.iter().map(|(_, id)| *id)),
        );
        self.removed.sort_unstable();
        self.added.retain(|id| !new.contains(id));
        self.added_set.retain(|id| !new.contains(id));
        if ids.len() == 1 {
            self.doc.objects.shift_remove(&ids[0]);
        } else if !ids.is_empty() {
            let gone: HashSet<ObjectId> = ids.into_iter().collect();
            self.doc.objects.retain(|id, _| !gone.contains(id));
        }
    }

    /// Makes the objects and the settings of the document equal to those of `target` (see
    /// `Editor::restore_content`). An object that is gone, changed or out of place in the z-order
    /// is removed and put back where `target` has it; the others stay.
    fn replace_content(&mut self, target: &Document, keep_issue_pictures: bool) {
        let cur_ids: Vec<ObjectId> = self.doc.objects.keys().copied().collect();
        // The objects that keep their place: the longest run of the current order that is also in
        // the order of `target`, among the objects that did not change.
        let pos: HashMap<ObjectId, usize> = target
            .objects
            .keys()
            .enumerate()
            .map(|(i, id)| (*id, i))
            .collect();
        let same: Vec<(ObjectId, usize)> = cur_ids
            .iter()
            .filter_map(|id| {
                let p = *pos.get(id)?;
                (self.doc.objects.get(id) == target.objects.get(id)).then_some((*id, p))
            })
            .collect();
        let keep: HashSet<ObjectId> = longest_increasing(&same).into_iter().collect();
        let remove: Vec<ObjectId> = cur_ids
            .iter()
            .copied()
            .filter(|id| !keep.contains(id))
            .collect();
        self.remove_objects(remove);
        // The new list in the order of `target`, made in one pass: the kept objects come from the
        // old list (they are in the same relative order), the others from `target`.
        let mut kept: HashMap<ObjectId, Object> =
            std::mem::take(&mut self.doc.objects).into_iter().collect();
        let mut objects = Objects::with_capacity(target.objects.len());
        for (id, o) in &target.objects {
            if keep.contains(id)
                && let Some(old) = kept.remove(id)
            {
                objects.insert(*id, old);
            } else {
                objects.insert(*id, o.clone());
                self.added.push(*id);
                self.added_set.insert(*id);
            }
        }
        self.doc.objects = objects;
        let doc = &mut *self.doc;
        doc.layers = target.layers.clone();
        doc.classes = target.classes.clone();
        // The pictures that issues use as snapshots are not part of a version: they stay.
        let snapshots: Vec<String> = if keep_issue_pictures {
            doc.issues
                .snapshots()
                .into_iter()
                .map(String::from)
                .collect()
        } else {
            Vec::new()
        };
        let mut resources = target.resources.clone();
        for h in &snapshots {
            if resources.find_image(h).is_none()
                && let Some(rid) = doc.resources.find_image(h)
                && let Some(r) = doc.resources.get(rid)
            {
                resources.push(r.clone());
            }
        }
        doc.resources = resources;
        doc.drawing = target.drawing.clone();
        doc.georef = target.georef.clone();
        if doc.layer(doc.active_layer).is_none() {
            doc.active_layer = target.active_layer;
        }
        if doc.class(doc.active_class).is_none() {
            doc.active_class = target.active_class;
        }
    }

    fn run(&mut self, cmd: &Command, out: &mut Outcome) -> Result<(), CommandError> {
        match cmd {
            Command::AddObject {
                shape,
                layer,
                class,
                attrs,
            } => {
                let layer = layer.unwrap_or(self.doc.active_layer);
                let class = class.unwrap_or(self.doc.active_class);
                self.check_layer(layer)?;
                self.check_class(class)?;
                validate_shape(shape)?;
                self.check_shape_refs(shape)?;
                self.check_sheet_rules(layer, shape, None)?;
                validate_attrs(attrs)?;
                self.check_attr_refs(attrs)?;
                let id = ObjectId(self.alloc()?);
                self.added.push(id);
                self.added_set.insert(id);
                let mut o = Object::new(id, layer, class, shape.clone());
                o.attrs = attrs.clone();
                self.doc.objects.insert(id, o);
                self.sync_title_block(id);
                out.created.push(id.0);
                #[cfg(feature = "fault-injection")]
                if crate::fault::take() {
                    panic!("injected fault after the first change");
                }
            }
            Command::DeleteObjects { ids } => {
                let ids = unique(ids);
                for &id in &ids {
                    self.editable(id)?;
                }
                // A group goes with its members, and a group that loses its last member goes too.
                let ids = self.with_group_members(&ids);
                for &id in &ids {
                    self.editable(id)?;
                }
                self.release_edited(&ids);
                let sites: Vec<ObjectId> = ids
                    .iter()
                    .copied()
                    .filter(|i| {
                        matches!(
                            self.doc.object(*i).map(|o| &o.shape),
                            Some(Shape::SiteModel { .. })
                        )
                    })
                    .collect();
                self.remove_objects(ids);
                self.forget_site_names(&sites);
            }
            Command::MoveObjects { ids, delta } => {
                if !delta.is_finite() {
                    return Err(CommandError::Invalid(NOT_FINITE.into()));
                }
                let ids = unique(ids);
                for &id in &ids {
                    self.editable(id)?;
                }
                // A group moves with its members.
                let ids = if ids.iter().any(|i| self.doc.is_group(*i)) {
                    self.doc.leaves(&ids)
                } else {
                    ids
                };
                for id in ids {
                    self.editable(id)?;
                    self.touch(id);
                    let o = self.doc.object_mut(id).expect("checked");
                    let before = crate::provenance::SiteSources::read(o).zip(match &o.shape {
                        Shape::SiteModel { points, lines, .. } => {
                            Some((points.clone(), lines.clone()))
                        }
                        _ => None,
                    });
                    o.shape.translate(*delta);
                    crate::hardscape::translate_object_data(o, *delta);
                    // A model that moves as a whole keeps its sources as they were.
                    if let (Some((mut tags, (op, ol))), Shape::SiteModel { points, lines, .. }) =
                        (before, &o.shape)
                    {
                        tags.moved((&op, &ol), (points, lines));
                        o.data.insert(
                            crate::provenance::SITE_SOURCES_KEY.to_string(),
                            tags.to_value(),
                        );
                    }
                }
            }
            Command::ModifyObject {
                id,
                shape,
                layer,
                class,
                attrs,
            } => {
                self.editable(*id)?;
                if let Some(l) = layer {
                    self.check_layer(*l)?;
                }
                if let Some(c) = class {
                    self.check_class(*c)?;
                }
                if let Some(s) = shape {
                    validate_shape(s)?;
                    self.check_shape_refs(s)?;
                    self.guard_path(*id, Some(s))?;
                    if let Shape::LandscapeArea { boundary, .. }
                    | Shape::Hardscape { boundary, .. } = s
                    {
                        self.check_holes(*id, boundary)?;
                    }
                }
                if let Some(a) = attrs {
                    validate_attrs(a)?;
                    self.check_attr_refs(a)?;
                }
                {
                    let o = self.doc.object(*id).expect("checked");
                    // A member stays on the layer of its group, and a group with members on the layer of its members.
                    if layer.is_some_and(|l| l != o.layer)
                        && (o.parent.is_some() || self.doc.is_group(o.id))
                    {
                        return Err(CommandError::Invalid(
                            "an object in a group or a group keeps its layer. Ungroup it first"
                                .into(),
                        ));
                    }
                    if shape.as_ref().is_some_and(|s| {
                        matches!(s, Shape::Group { .. }) != matches!(o.shape, Shape::Group { .. })
                    }) {
                        return Err(CommandError::Invalid("a group cannot become another kind of object, and an object cannot become a group".into()));
                    }
                    self.check_sheet_rules(
                        layer.unwrap_or(o.layer),
                        shape.as_ref().unwrap_or(&o.shape),
                        Some(*id),
                    )?;
                }
                self.touch(*id);
                // A linked plant keeps its style when its shape is edited (see `plants::link`).
                let linked_before = shape
                    .as_ref()
                    .and_then(|_| self.doc.object(*id))
                    .filter(|o| crate::plants::link::link(o).is_some())
                    .cloned();
                let area_before = shape
                    .as_ref()
                    .and_then(|_| self.doc.object(*id))
                    .filter(|o| matches!(o.shape, Shape::Hardscape { .. }))
                    .cloned();
                let o = self.doc.object_mut(*id).expect("checked");
                if let Some(s) = shape {
                    // The tags of the sources of a site model follow the points and lines that
                    // are still there; the rest go with the sources that are gone.
                    if let (
                        Shape::SiteModel {
                            points: op,
                            lines: ol,
                            ..
                        },
                        Shape::SiteModel {
                            points: np,
                            lines: nl,
                            ..
                        },
                    ) = (&o.shape, s)
                        && let Some(tags) = crate::provenance::SiteSources::read(o)
                    {
                        let carried = tags.carry((op, ol), (np, nl));
                        if carried == tags {
                            // nothing to change
                        } else if carried.is_empty() {
                            o.data.remove(crate::provenance::SITE_SOURCES_KEY);
                        } else {
                            o.data.insert(
                                crate::provenance::SITE_SOURCES_KEY.to_string(),
                                carried.to_value(),
                            );
                        }
                    }
                    o.shape = s.clone();
                }
                if let Some(l) = layer {
                    o.layer = *l;
                }
                if let Some(c) = class {
                    o.class = *c;
                }
                if let Some(a) = attrs {
                    o.attrs = a.clone();
                }
                if let Some(prev) = linked_before {
                    let mut now = self.doc.object(*id).expect("checked").clone();
                    crate::plants::link::adopt_shape_edit(self.doc, &prev, &mut now);
                    *self.doc.object_mut(*id).expect("checked") = now;
                }
                if let Some(prev) = area_before {
                    let mut now = self.doc.object(*id).expect("checked").clone();
                    crate::hardscape::data::fix_edge_elevations(&prev, &mut now);
                    *self.doc.object_mut(*id).expect("checked") = now;
                }
            }
            Command::SetVertex { id, index, kind, p } => {
                self.editable(*id)?;
                let len = self
                    .doc
                    .object(*id)
                    .and_then(|o| o.shape.vertices())
                    .map(Vec::len);
                match len {
                    None => return Err(CommandError::Invalid("object has no vertices".into())),
                    Some(len) if *index >= len => {
                        return Err(CommandError::Invalid(format!(
                            "vertex index {index} is out of range (0..{len})"
                        )));
                    }
                    Some(_) => {}
                }
                self.guard_path(*id, None)?;
                let mut v = self
                    .doc
                    .object(*id)
                    .expect("checked")
                    .shape
                    .vertices()
                    .expect("checked")[*index];
                if let Some(k) = kind {
                    v.kind = *k;
                }
                if let Some(p) = p {
                    v.p = *p;
                }
                validate_vertex(&v)?;
                if let Some(vs) = self.doc.object(*id).and_then(|o| o.shape.vertices()) {
                    let mut moved = vs.clone();
                    moved[*index] = v;
                    self.check_holes(*id, &moved)?;
                }
                self.touch(*id);
                self.doc
                    .object_mut(*id)
                    .expect("checked")
                    .shape
                    .vertices_mut()
                    .expect("checked")[*index] = v;
            }
            Command::SetHidden { ids, hidden } => {
                let ids = unique(ids);
                if ids.is_empty() {
                    return Err(CommandError::Invalid("give at least one object".into()));
                }
                for &id in &ids {
                    self.editable(id)?;
                }
                for id in self.doc.with_members(&ids) {
                    self.editable(id)?;
                    self.touch(id);
                    let o = self.doc.object_mut(id).expect("checked");
                    if *hidden {
                        o.data.insert(
                            crate::visibility::HIDDEN_KEY.to_string(),
                            serde_json::Value::Bool(true),
                        );
                    } else {
                        o.data.remove(crate::visibility::HIDDEN_KEY);
                    }
                }
            }
            Command::SetData { id, set, remove } => {
                if let Some(k) = set
                    .keys()
                    .chain(remove.iter())
                    .find(|k| k.as_str() == crate::visibility::HIDDEN_KEY)
                {
                    return Err(CommandError::Invalid(format!(
                        "the data key '{k}' is reserved. Use the command set_hidden"
                    )));
                }
                if let Some(k) = set
                    .keys()
                    .chain(remove.iter())
                    .find(|k| self.is_record_key(k))
                {
                    return Err(CommandError::Invalid(format!(
                        "the data key '{k}' is a record. Use the record commands"
                    )));
                }
                if let Some(k) = set.keys().chain(remove.iter()).find(|k| {
                    crate::plants::link::RESERVED_DATA_KEYS.contains(&k.as_str())
                        || crate::symbols::RESERVED_KEYS.contains(&k.as_str())
                        || k.as_str() == crate::worksheet_table::KEY
                }) {
                    return Err(CommandError::Invalid(format!(
                        "the data key '{k}' is reserved. Use the style commands (plants, hardscapes, landscape areas)"
                    )));
                }
                if let Some(v) = set.get(crate::provenance::KEY) {
                    crate::provenance::check(v).map_err(CommandError::Invalid)?;
                }
                self.editable(*id)?;
                self.touch(*id);
                let o = self.doc.object_mut(*id).expect("checked");
                for (k, v) in set {
                    o.data.insert(k.clone(), v.clone());
                }
                for k in remove {
                    o.data.remove(k);
                }
            }
            Command::AddLayer {
                name,
                elevation,
                scale,
                kind,
            } => {
                validate_layer_numbers(Some(*elevation), *scale)?;
                let id = LayerId(self.alloc()?);
                self.doc.layers.push(Layer {
                    extra: Default::default(),
                    id,
                    name: name.clone(),
                    kind: kind.unwrap_or_default(),
                    visible: true,
                    locked: false,
                    elevation: *elevation,
                    scale: scale.unwrap_or(if *kind == Some(LayerKind::Sheet) {
                        1.0
                    } else {
                        100.0
                    }),
                });
                self.on_layer_added(id);
                out.created.push(id.0);
            }
            Command::ModifyLayer {
                id,
                name,
                visible,
                locked,
                elevation,
                scale,
            } => {
                validate_layer_numbers(*elevation, *scale)?;
                let l = self
                    .doc
                    .layers
                    .iter_mut()
                    .find(|l| l.id == *id)
                    .ok_or(CommandError::NoLayer(*id))?;
                if let Some(v) = name {
                    l.name = v.clone();
                }
                if let Some(v) = visible {
                    l.visible = *v;
                }
                if let Some(v) = locked {
                    l.locked = *v;
                }
                if let Some(v) = elevation {
                    l.elevation = *v;
                }
                if let Some(v) = scale {
                    l.scale = *v;
                }
            }
            Command::SetLayerSource { id, source } => {
                if let Some(why) = source.as_ref().and_then(|s| s.problem()) {
                    return Err(CommandError::Invalid(format!(
                        "the layer source is not valid: {why}"
                    )));
                }
                let l = self
                    .doc
                    .layers
                    .iter_mut()
                    .find(|l| l.id == *id)
                    .ok_or(CommandError::NoLayer(*id))?;
                match source {
                    Some(s) => l.extra.insert(
                        crate::provenance::LAYER_KEY.into(),
                        serde_json::to_value(s).expect("plain data"),
                    ),
                    None => l.extra.remove(crate::provenance::LAYER_KEY),
                };
            }
            Command::SetLayerSite { id, site } => {
                if let Some(s) = site
                    && !matches!(
                        self.doc.object(*s).map(|o| &o.shape),
                        Some(Shape::SiteModel { .. })
                    )
                {
                    return Err(CommandError::Invalid(format!(
                        "object {s} is not a site model"
                    )));
                }
                let l = self
                    .doc
                    .layers
                    .iter_mut()
                    .find(|l| l.id == *id)
                    .ok_or(CommandError::NoLayer(*id))?;
                match site {
                    Some(s) => l
                        .extra
                        .insert(crate::site::SITE_KEY.into(), serde_json::json!(s)),
                    None => l.extra.remove(crate::site::SITE_KEY),
                };
            }
            Command::DeleteLayer { id } => {
                self.doc.layer(*id).ok_or(CommandError::NoLayer(*id))?;
                if self.doc.objects.values().any(|o| o.layer == *id) {
                    return Err(CommandError::LayerNotEmpty(*id));
                }
                if self.doc.layers.len() == 1 {
                    return Err(CommandError::LastLayer);
                }
                self.doc.layers.retain(|l| l.id != *id);
                self.doc.drawing.sheets.remove(id);
                if self.doc.active_layer == *id {
                    self.doc.active_layer = self.doc.layers[0].id;
                }
            }
            Command::AddClass { name, attrs } => {
                validate_attrs(attrs)?;
                self.check_attr_refs(attrs)?;
                let id = ClassId(self.alloc()?);
                self.doc.classes.push(Class {
                    extra: Default::default(),
                    id,
                    name: name.clone(),
                    visible: true,
                    attrs: attrs.clone(),
                });
                out.created.push(id.0);
            }
            Command::ModifyClass {
                id,
                name,
                visible,
                attrs,
            } => {
                if let Some(a) = attrs {
                    validate_attrs(a)?;
                    self.check_attr_refs(a)?;
                }
                let c = self
                    .doc
                    .classes
                    .iter_mut()
                    .find(|c| c.id == *id)
                    .ok_or(CommandError::NoClass(*id))?;
                if let Some(v) = name {
                    c.name = v.clone();
                }
                if let Some(v) = visible {
                    c.visible = *v;
                }
                if let Some(v) = attrs {
                    c.attrs = v.clone();
                }
            }
            Command::DeleteClass { id, move_to } => {
                self.check_class(*id)?;
                if *id == NONE_CLASS {
                    return Err(CommandError::Invalid(
                        "the default class cannot be deleted".into(),
                    ));
                }
                let to = move_to.unwrap_or(NONE_CLASS);
                self.check_class(to)?;
                if to == *id {
                    return Err(CommandError::Invalid(
                        "the objects cannot move to the class that is deleted".into(),
                    ));
                }
                // Every place that names the class moves with the objects (see `classes`): nothing
                // is left with an id that is gone, and nothing is dropped without a word.
                let affected: Vec<ObjectId> = self
                    .doc
                    .objects
                    .values()
                    .filter(|o| {
                        o.class == *id
                            || matches!(&o.shape, Shape::Viewport(v)
                                if v.class_overrides.contains_key(id)
                                    || v.annotations.iter().any(|a| a.class == *id))
                    })
                    .map(|o| o.id)
                    .collect();
                let mut moved: Vec<ObjectId> = Vec::new();
                for oid in affected {
                    self.editable(oid)?;
                    self.touch(oid);
                    let o = self.doc.object_mut(oid).expect("checked");
                    if o.class == *id {
                        o.class = to;
                        moved.push(oid);
                    }
                    crate::classes::remap_object(o, *id, to);
                }
                crate::classes::remap_resources(&mut self.doc.resources, *id, to);
                crate::classes::remap_drawing(&mut self.doc.drawing, *id, to, &moved);
                self.doc.classes.retain(|c| c.id != *id);
                self.doc.drawing.grey.classes.remove(id);
                if self.doc.active_class == *id {
                    self.doc.active_class = to;
                }
            }
            Command::SetActive { layer, class } => {
                if let Some(l) = layer {
                    self.doc.layer(*l).ok_or(CommandError::NoLayer(*l))?;
                    if self.doc.drawing.grey.layers.contains(l) {
                        return Err(CommandError::Invalid(
                            "the active layer cannot be grey".into(),
                        ));
                    }
                    self.doc.active_layer = *l;
                }
                if let Some(c) = class {
                    self.check_class(*c)?;
                    self.doc.active_class = *c;
                }
            }
            Command::SetGeoreference { georef } => {
                if georef
                    .as_ref()
                    .is_some_and(|g| !g.is_finite() || g.origin.abs().max_element() > MAX_COORD)
                {
                    return Err(CommandError::Invalid(NOT_FINITE.into()));
                }
                self.doc.georef = georef.clone();
            }
            Command::SetViewRules { rules } => {
                rules.validate().map_err(CommandError::Invalid)?;
                self.doc.drawing.view_rules = (**rules).clone();
            }
            Command::SetSun { .. }
            | Command::SetMaterialSlot { .. }
            | Command::SetRenderStyle { .. } => self.run_present(cmd)?,
            Command::AddResource { .. }
            | Command::ModifyResource { .. }
            | Command::DeleteResource { .. }
            | Command::AddPlants { .. }
            | Command::SetPlantStyle { .. }
            | Command::SetPlantPicture { .. } => self.run_plant(cmd, out)?,
            Command::Group { .. }
            | Command::Ungroup { .. }
            | Command::AddObjectIn { .. }
            | Command::SetParent { .. }
            | Command::RotateObjects { .. }
            | Command::CopyObjects { .. }
            | Command::CreateSymbol { .. }
            | Command::ConvertSymbolToGroup { .. }
            | Command::EditSymbol { .. }
            | Command::ExitSymbolEdit { .. } => self.run_group(cmd, out)?,
            Command::AddIssue { .. }
            | Command::ModifyIssue { .. }
            | Command::DeleteIssue { .. }
            | Command::AddIssueComment { .. }
            | Command::EditIssueComment { .. }
            | Command::DeleteIssueComment { .. }
            | Command::AddIssueViewpoint { .. }
            | Command::ModifyIssueViewpoint { .. }
            | Command::DeleteIssueViewpoint { .. } => self.run_issue(cmd, out)?,
            Command::AddMarkup { .. }
            | Command::ModifyMarkup { .. }
            | Command::DeleteMarkup { .. }
            | Command::AddMark { .. }
            | Command::DeleteMark { .. }
            | Command::SetMarkStyle { .. }
            | Command::ClearMarkup { .. } => self.run_markup(cmd, out)?,
            Command::AttachRecord { .. }
            | Command::DetachRecord { .. }
            | Command::SetRecordFields { .. } => self.run_record(cmd)?,
            Command::EditSurface { id, edit } => self.run_surface(*id, edit, out)?,
            Command::Mesh3dToSurface {
                id,
                tolerance,
                soften_below_angle,
                merge,
            } => self.run_mesh_to_surface(*id, *tolerance, *soften_below_angle, *merge, out)?,
            Command::MakeGroup { .. }
            | Command::MakeComponent { .. }
            | Command::Explode { .. }
            | Command::MakeUnique { .. }
            | Command::EditComponent { .. }
            | Command::CloseComponent { .. } => self.run_component(cmd, out)?,
            Command::AddWorksheetTable { .. } | Command::SetWorksheetTable { .. } => {
                self.run_table(cmd, out)?
            }
            Command::AddHardscape { .. }
            | Command::AddLandscapeArea { .. }
            | Command::SetHardscape { .. }
            | Command::SetLandscapeArea { .. } => self.run_area(cmd, out)?,
            Command::AddSheet { .. }
            | Command::SetSheet { .. }
            | Command::SetProject { .. }
            | Command::SetProjectGuid { .. }
            | Command::SaveView { .. }
            | Command::DeleteView { .. }
            | Command::UseRenderStyle { .. }
            | Command::RenameView { .. }
            | Command::MoveView { .. }
            | Command::RestoreView { .. } => self.run_drawing(cmd, out)?,
            Command::TransformObjects { .. }
            | Command::TransformObjects3d { .. }
            | Command::ArrayObjects { .. }
            | Command::AddObjectLike { .. } => self.run_transform(cmd, out)?,
            Command::Arrange { ids, how } => {
                let ids = unique(ids);
                if ids.is_empty() {
                    return Err(CommandError::Invalid("give at least one object".into()));
                }
                for &id in &ids {
                    self.editable(id)?;
                }
                let moved: HashSet<ObjectId> = ids.iter().copied().collect();
                let order: Vec<ObjectId> = self.doc.objects.keys().copied().collect();
                let doc = &*self.doc;
                let layer_of = |i: ObjectId| doc.object(i).map_or(FIRST_LAYER, |o| o.layer);
                let target = arranged(&order, &layer_of, &moved, *how);
                if target != order {
                    // The moved objects leave and come back at their new places. That is how
                    // the patch records a change of the stacking order.
                    let mut objs: Vec<(ObjectId, Object)> = Vec::new();
                    for &id in &order {
                        if moved.contains(&id) {
                            objs.push((id, self.doc.object(id).expect("checked").clone()));
                        }
                    }
                    self.remove_objects(ids.clone());
                    let mut place: Vec<(usize, ObjectId)> = target
                        .iter()
                        .enumerate()
                        .filter(|(_, i)| moved.contains(i))
                        .map(|(k, i)| (k, *i))
                        .collect();
                    place.sort_unstable();
                    let mut by_id: std::collections::HashMap<ObjectId, Object> =
                        objs.into_iter().collect();
                    for (k, id) in place {
                        let o = by_id.remove(&id).expect("moved");
                        self.doc.objects.shift_insert(k, id, o);
                        self.added.push(id);
                        self.added_set.insert(id);
                    }
                }
            }
            Command::MoveLayer { id, index } => {
                let from = self
                    .doc
                    .layers
                    .iter()
                    .position(|l| l.id == *id)
                    .ok_or(CommandError::NoLayer(*id))?;
                let l = self.doc.layers.remove(from);
                let to = (*index).min(self.doc.layers.len());
                self.doc.layers.insert(to, l);
            }
            Command::SetVisibility {
                layers,
                classes,
                mode,
            } => {
                use crate::visibility::VisMode;
                if layers.is_empty() && classes.is_empty() {
                    return Err(CommandError::Invalid(
                        "give at least one layer or class".into(),
                    ));
                }
                for l in layers {
                    self.doc.layer(*l).ok_or(CommandError::NoLayer(*l))?;
                }
                for c in classes {
                    self.check_class(*c)?;
                }
                if *mode == VisMode::Grey && layers.contains(&self.doc.active_layer) {
                    return Err(CommandError::Invalid(
                        "the active layer cannot be grey. Make another layer active first".into(),
                    ));
                }
                for l in layers {
                    if let Some(layer) = self.doc.layers.iter_mut().find(|x| x.id == *l) {
                        layer.visible = *mode != VisMode::Invisible;
                    }
                    if *mode == VisMode::Grey {
                        self.doc.drawing.grey.layers.insert(*l);
                    } else {
                        self.doc.drawing.grey.layers.remove(l);
                    }
                }
                for c in classes {
                    if let Some(class) = self.doc.classes.iter_mut().find(|x| x.id == *c) {
                        class.visible = *mode != VisMode::Invisible;
                    }
                    if *mode == VisMode::Grey {
                        self.doc.drawing.grey.classes.insert(*c);
                    } else {
                        self.doc.drawing.grey.classes.remove(c);
                    }
                }
            }
            Command::Batch { commands } => {
                self.batch_depth += 1;
                for c in commands {
                    self.run(c, out)?;
                }
                self.batch_depth -= 1;
            }
        }
        self.annot_after(cmd)?;
        self.retaining_after(cmd)?;
        self.present_prune();
        Ok(())
    }

    /// After a successful run: every object that the command touched must
    /// still have finite numbers, so the document can always be saved and
    /// reopened.
    fn check_result(&self) -> Result<(), CommandError> {
        // A shape of an unknown kind (from a newer file) cannot be made or changed here. Delete is allowed.
        if self
            .added
            .iter()
            .filter_map(|id| self.doc.object(*id))
            .any(|o| matches!(o.shape, Shape::Unknown { .. }))
        {
            return Err(CommandError::Invalid(
                "an object of an unknown kind cannot be created".into(),
            ));
        }
        for (id, before) in &self.before {
            if matches!(before.shape, Shape::Unknown { .. }) && self.doc.object(*id).is_some() {
                return Err(CommandError::Invalid(format!(
                    "object {} is of an unknown kind and cannot be edited. Only delete works",
                    id.0
                )));
            }
        }
        // The limit of guides (MOD-05): a step that adds a guide may not take the document over it.
        if self
            .added
            .iter()
            .filter_map(|id| self.doc.object(*id))
            .any(crate::guide::is_guide)
            && self.doc.guide_count() > crate::guide::MAX_GUIDES
        {
            return Err(CommandError::Invalid(format!(
                "a document may hold at most {} guides",
                crate::guide::MAX_GUIDES
            )));
        }
        let mut touched = self
            .added
            .iter()
            .chain(self.before.keys())
            .filter_map(|id| self.doc.object(*id));
        if touched.clone().any(|o| !o.is_finite()) {
            Err(CommandError::Invalid(NOT_FINITE.into()))
        } else if touched.any(|o| !o.shape.is_in_range()) {
            Err(CommandError::Invalid(OUT_OF_RANGE.into()))
        } else {
            Ok(())
        }
    }

    /// The caps on exact data (`exact::MAX_OBJECT_BYTES` for one object and
    /// `exact::MAX_DOCUMENT_BYTES` for the document), for every way that a command can bring
    /// payload bytes into the document: a new object, a copy, a changed shape. An object that
    /// would pass a cap keeps its triangles and loses its payload, usable or not, and the
    /// command says so in a note. An object that did not grow keeps what it has.
    fn cap_exact(&mut self) {
        use crate::exact::{MAX_DOCUMENT_BYTES, MAX_OBJECT_BYTES};
        let bytes_of = |o: &Object| match &o.shape {
            Shape::Mesh3d(m) => m.exact_bytes(),
            _ => 0,
        };
        let mut cands: Vec<ObjectId> = Vec::new();
        for id in &self.added {
            if self.doc.object(*id).is_some_and(|o| bytes_of(o) > 0) {
                cands.push(*id);
            }
        }
        for (id, before) in &self.before {
            if self
                .doc
                .object(*id)
                .is_some_and(|a| bytes_of(a) > bytes_of(before))
            {
                cands.push(*id);
            }
        }
        if cands.is_empty() {
            return;
        }
        let mut base: usize = self.doc.objects.values().map(bytes_of).sum();
        for id in &cands {
            base -= self.doc.object(*id).map_or(0, bytes_of);
        }
        let (mut over_object, mut over_document) = (0usize, 0usize);
        for id in cands {
            let bytes = self.doc.object(id).map_or(0, bytes_of);
            let reason = if bytes > MAX_OBJECT_BYTES {
                over_object += 1;
                true
            } else if base + bytes > MAX_DOCUMENT_BYTES {
                over_document += 1;
                true
            } else {
                base += bytes;
                false
            };
            if reason && let Some(Shape::Mesh3d(m)) = self.doc.object_mut(id).map(|o| &mut o.shape)
            {
                m.drop_exact();
            }
        }
        self.exact_capped += over_object + over_document;
        let who = |n: usize| {
            if n == 1 {
                "1 object keeps its triangles only".to_string()
            } else {
                format!("{n} objects keep their triangles only")
            }
        };
        if over_object > 0 {
            self.exact_notes.push(format!(
                "{}: its exact data is over the limit of {MAX_OBJECT_BYTES} bytes for one object",
                who(over_object)
            ));
        }
        if over_document > 0 {
            self.exact_notes.push(format!(
                "{}: the exact data of the document would pass the limit of {MAX_DOCUMENT_BYTES} bytes",
                who(over_document)
            ));
        }
    }

    fn finish(
        self,
        meta_before: Meta,
        history_before: Option<HistoryData>,
        issues_before: crate::issue::Issues,
        markups_before: crate::markup::Markups,
    ) -> Patch {
        let doc = &*self.doc;
        let removed: Vec<(usize, Object)> = self
            .removed
            .iter()
            .map(|(i, id)| (*i, self.before[id].clone()))
            .collect();
        // In the order of the list, not in the order they were made: an object that was made and
        // then arranged to the back comes first. `insert_at` and `remove_at` need this order.
        let mut added: Vec<(usize, Object)> = self
            .added
            .iter()
            .filter_map(|id| doc.objects.get_full(id))
            .map(|(i, _, o)| (i, o.clone()))
            .collect();
        added.sort_unstable_by_key(|(i, _)| *i);
        let modified: Vec<(Object, Object)> = self
            .before
            .iter()
            .filter_map(|(id, b)| {
                doc.object(*id)
                    .filter(|a| *a != b)
                    .map(|a| (b.clone(), a.clone()))
            })
            .collect();
        let meta_after = Meta::of(doc);
        let meta = (meta_before != meta_after).then_some((meta_before, meta_after));
        let history =
            (history_before != doc.history).then(|| (history_before, doc.history.clone()));
        let issues =
            (issues_before != doc.issues).then(|| (issues_before.lean(), doc.issues.lean()));
        let markups =
            (markups_before != doc.markups).then(|| (markups_before.clone(), doc.markups.clone()));
        let objects = |l: &[(usize, Object)]| l.iter().map(|(_, o)| object_bytes(o)).sum::<u64>();
        let bytes = objects(&removed)
            + objects(&added)
            + modified
                .iter()
                .map(|(b, a): &(Object, Object)| object_bytes(b) + object_bytes(a))
                .sum::<u64>()
            + meta
                .as_ref()
                .map_or(0, |(b, a)| b.approx_bytes() + a.approx_bytes())
            // The history is large and its parts are shared: a step counts what the new value
            // holds that the old one does not, and only if the step changed it. A layer edit
            // with a 16 MiB history in the document does not cost 32 MiB of undo budget, and a
            // new version costs its own change, not the whole history again.
            // A step of the issues keeps the pointers of the two states and the parts that they
            // do not share (the rest is shared with the document and counted there).
            + issues
                .as_ref()
                .map_or(0, |(b, a)| crate::issue::Issues::step_bytes(b, a))
            // The markup of a step: the pointers and the parts that the two states do not share.
            + markups
                .as_ref()
                .map_or(0, |(b, a)| crate::markup::Markups::step_bytes(b, a))
            + history.as_ref().map_or(0, |(b, a)| {
                a.as_ref()
                    .map_or(0, |h| h.bytes_not_in(b.as_ref()) as u64)
            });
        Patch {
            removed,
            added,
            modified,
            meta,
            history,
            issues,
            markups,
            bytes,
            serial: 0,
            origin: Origin::User,
        }
    }
}

const NOT_FINITE: &str = "numbers must be finite";
const OUT_OF_RANGE: &str = "numbers must not be larger than 1e9 mm";

fn validate_attrs(attrs: &Attributes) -> Result<(), CommandError> {
    if attrs.is_finite() {
        Ok(())
    } else {
        Err(CommandError::Invalid(NOT_FINITE.into()))
    }
}

fn validate_layer_numbers(elevation: Option<f64>, scale: Option<f64>) -> Result<(), CommandError> {
    if elevation.is_some_and(|e| !e.is_finite()) || scale.is_some_and(|s| !s.is_finite()) {
        return Err(CommandError::Invalid(NOT_FINITE.into()));
    }
    if elevation.is_some_and(|e| e.abs() > MAX_COORD) {
        return Err(CommandError::Invalid(OUT_OF_RANGE.into()));
    }
    if scale.is_some_and(|s| s <= 0.0) {
        return Err(CommandError::Invalid("scale must be positive".into()));
    }
    Ok(())
}

fn validate_vertex(v: &Vertex) -> Result<(), CommandError> {
    if !v.is_finite() {
        return Err(CommandError::Invalid(NOT_FINITE.into()));
    }
    if matches!(v.kind, VertexKind::Arc { radius } if radius < 0.0) {
        return Err(CommandError::Invalid(
            "vertex radius must be zero or more".into(),
        ));
    }
    Ok(())
}

fn validate_shape(shape: &Shape) -> Result<(), CommandError> {
    let bad = |m: &str| Err(CommandError::Invalid(m.into()));
    if matches!(shape, Shape::Unknown { .. }) {
        return bad("an object of an unknown kind cannot be created");
    }
    if let Some(m) = crate::sheets::shape_problem(shape) {
        return bad(&m);
    }
    if !shape.is_finite() {
        return bad(NOT_FINITE);
    }
    if !shape.is_in_range() {
        return bad(OUT_OF_RANGE);
    }
    if let Some(problem) = shape.problem() {
        return bad(&problem);
    }
    if let Some(vs) = shape.vertices() {
        vs.iter().try_for_each(validate_vertex)?;
    }
    if matches!(shape, Shape::Hardscape { .. } | Shape::LandscapeArea { .. })
        && shape
            .vertices()
            .is_some_and(|v| v.len() > crate::hardscape::data::MAX_VERTICES)
    {
        return bad("a boundary has at most 50000 points");
    }
    if !shape.has_valid_thickness() {
        return bad("thickness must be positive");
    }
    match shape {
        Shape::Circle { radius, .. } | Shape::Arc { radius, .. } if *radius <= 0.0 => {
            bad("radius must be positive")
        }
        Shape::Arc { start, end, .. } if arc_sweep(*start, *end) == 0.0 => {
            bad("arc sweep must not be zero")
        }
        Shape::Plant { spread, .. } if *spread <= 0.0 => bad("spread must be positive"),
        Shape::Irrigation(i) => i.problem().map_or(Ok(()), |m| bad(&m)),
        Shape::ExistingTree {
            dbh,
            spread,
            height,
            rpz_factor,
            ..
        } => {
            if *dbh <= 0.0 || *spread <= 0.0 || *height <= 0.0 {
                bad("trunk diameter, spread and height must be positive")
            } else if rpz_factor.is_some_and(|f| f < 0.0) {
                bad("the root protection factor must be zero or more")
            } else {
                Ok(())
            }
        }
        Shape::PlantTag { height, .. } if *height <= 0.0 => bad("tag text height must be positive"),
        Shape::Symbol { scale, scale_y, .. } if *scale == 0.0 || *scale_y == Some(0.0) => {
            bad("the scale of a symbol must not be zero")
        }
        Shape::Text { height, .. } if *height <= 0.0 => bad("text height must be positive"),
        Shape::Polyline { points, .. } if points.len() < 2 => {
            bad("polyline needs 2 or more points")
        }
        Shape::Polyline3d { points, .. } if points.len() < 2 => {
            bad("polyline3d needs 2 or more points")
        }
        Shape::SiteModel {
            settings, lines, ..
        } => match settings.problem() {
            Some(m) => bad(m),
            None if lines.iter().any(|l| l.points.len() < 2) => {
                bad("a site model line needs 2 or more points")
            }
            None => Ok(()),
        },
        Shape::LandscapeArea { boundary, .. }
        | Shape::Hardscape { boundary, .. }
        | Shape::SiteModifier { boundary, .. }
            if boundary.len() < 3 =>
        {
            bad("boundary needs 3 or more points")
        }
        _ => Ok(()),
    }
}

/// A document with undo and redo history.
pub struct Editor {
    doc: Document,
    undo: Vec<Patch>,
    redo: Vec<Patch>,
    revision: u64,
    /// Who makes the changes now (see [`Editor::set_origin`]).
    origin: Origin,
    /// The latest change sets (see `crate::change`).
    log: ChangeLog,
    /// Most bytes that the undo steps may hold (see [`Editor::set_history_limit`]).
    history_limit: u64,
    /// The largest picture file and the most pixels that a command may bring (see
    /// [`Editor::set_picture_limits`]).
    picture_limits: (usize, u64),
    /// The run that is open now (see [`Editor::begin_run`]). While it is open, the history limit
    /// does not drop old steps, so the steps of the run can be merged or taken back by their
    /// number.
    open_run: Option<u64>,
    /// The step that the last undo or redo moved, and whether it went forward (redo).
    last_moved: Option<(u64, bool)>,
    /// The highest serial of a step that the history limit dropped (0: none).
    max_trimmed_serial: u64,
    /// True while a restore of a saved version runs: the content of a version comes as it is
    /// (a finding and placeholders, never a refusal), so the limit of models over all
    /// instances is not held against it.
    restoring: bool,
    /// The models over all instances, valid for the revision it is stored with (see
    /// `check_total_models`).
    total_cache: Option<(u64, usize)>,
    /// The total that the step in progress leaves, stored with its revision when it succeeds.
    pending_total: Option<usize>,
    /// How often the total was counted over all objects (the rest of the steps add and take off
    /// the models of the objects they touch). Tests read it.
    total_recounts: u64,
}

/// Source of the serials of undo steps. One counter for the process, so a serial from an editor
/// that was replaced never names a step of another one.
static SERIALS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// The start of a run of many commands that become one undo step (a script). See
/// [`Editor::begin_run`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RunMark {
    revision: u64,
    /// How many undo steps there were when the run began. While a run is open the history limit
    /// drops none, so the steps of the run are the ones above this length.
    undo_len: usize,
    /// Tells this run from every other (a document that was replaced has no such run).
    id: u64,
}

static RUN_IDS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

impl Default for Editor {
    fn default() -> Self {
        Editor::new(Document::default())
    }
}

/// Source of revision numbers. They are unique across all editors in the process,
/// so a cache keyed by revision never mixes up two documents.
static REVISIONS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

fn next_revision() -> u64 {
    REVISIONS.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

impl Editor {
    /// An editor for an empty document whose IDs count 2, 3, 4 and so on (see
    /// `Document::with_sequential_ids`). For tests and fixtures.
    pub fn with_sequential_ids() -> Self {
        Editor::new(Document::with_sequential_ids())
    }

    /// Makes the IDs of this document count on from its largest small ID (see
    /// `Document::use_sequential_ids_after_existing`).
    pub fn use_sequential_ids(&mut self) {
        self.doc.use_sequential_ids_after_existing();
    }

    pub fn new(doc: Document) -> Self {
        let revision = next_revision();
        Editor {
            doc,
            undo: Vec::new(),
            redo: Vec::new(),
            revision,
            origin: Origin::User,
            // A client that asks for changes before this editor existed gets `truncated`.
            log: ChangeLog::starting_at(revision),
            history_limit: u64::MAX,
            picture_limits: (
                crate::picture::MAX_PICTURE_BYTES,
                crate::picture::MAX_PICTURE_PIXELS,
            ),
            open_run: None,
            last_moved: None,
            max_trimmed_serial: 0,
            restoring: false,
            total_cache: None,
            pending_total: None,
            total_recounts: 0,
        }
    }

    /// The document. It changes only through `execute`, `undo` and `redo`.
    pub fn doc(&self) -> &Document {
        &self.doc
    }

    /// Changes whenever the document changes (command, undo or redo), and differs
    /// between editors. Use it to decide when derived data, like a 3D mesh, is stale.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Runs a command as one undo step. On error the document is unchanged.
    ///
    /// If the command panics, the changes it made so far are taken back before the panic goes on:
    /// the document, the revision and the history are what they were. (A program built with
    /// `panic = "abort"`, such as the web build, never gets here.)
    pub fn execute(&mut self, cmd: &Command) -> Result<Outcome, CommandError> {
        self.check_pictures(cmd)?;
        self.transact(
            || change::op_name(cmd).unwrap_or_else(|| "command".into()),
            None,
            |tx, out| tx.run(cmd, out),
        )
    }

    /// Runs several commands as one undo step, like `Command::Batch`, but the caller makes each
    /// command only when its turn comes, from the document as the commands before it left it. The
    /// API uses it to turn the names of layers and classes into IDs one command at a time, so that
    /// a command can name a layer that an earlier command of the same batch added.
    pub fn execute_stepwise(
        &mut self,
        f: impl FnOnce(&mut StepRun<'_, '_>) -> Result<(), CommandError>,
    ) -> Result<Outcome, CommandError> {
        let limits = self.picture_limits;
        self.transact(
            || "batch".into(),
            None,
            |tx, out| f(&mut StepRun { tx, out, limits }),
        )
    }

    /// Runs a command and sets the history of the document (the named versions) in the same undo
    /// step, so that undo takes back both. `op` names the step in the change set, with an optional
    /// `detail` (see [`Editor::set_history_with`]). An update from DXF (IOP-23) saves its versions
    /// "before" and "after" with its changes this way.
    pub fn execute_with_history(
        &mut self,
        cmd: &Command,
        history: Option<crate::history::HistoryData>,
        op: &str,
        detail: Option<Value>,
    ) -> Result<Outcome, CommandError> {
        self.check_pictures(cmd)?;
        self.transact(
            || op.to_string(),
            detail,
            |tx, out| {
                tx.run(cmd, out)?;
                tx.doc.history = history;
                Ok(())
            },
        )
    }

    /// Runs `body` on a transaction as one undo step. The name of the step is made only when the
    /// step changed something.
    fn transact(
        &mut self,
        op: impl FnOnce() -> String,
        detail: Option<Value>,
        body: impl FnOnce(&mut Tx, &mut Outcome) -> Result<(), CommandError>,
    ) -> Result<Outcome, CommandError> {
        let meta_before = Meta::of(&self.doc);
        let history_before = self.doc.history.clone();
        // Without the index: the live data keeps it from one command to the next.
        let issues_before = self.doc.issues.lean();
        let markups_before = self.doc.markups.clone();
        let mut tx = Tx::new(&mut self.doc);
        let mut out = Outcome::default();
        let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            body(&mut tx, &mut out).and_then(|()| {
                tx.cap_exact();
                out.notes.append(&mut tx.exact_notes);
                out.exact_capped += tx.exact_capped;
                tx.check_result()
            })
        }));
        let result = match ran {
            Ok(r) => r,
            Err(payload) => {
                // Every change was recorded by `touch` and the lists of the transaction, so the
                // patch of a failed command undoes it.
                let patch = tx.finish(meta_before, history_before, issues_before, markups_before);
                patch.apply(&mut self.doc, false);
                std::panic::resume_unwind(payload);
            }
        };
        let mut patch = tx.finish(meta_before, history_before, issues_before, markups_before);
        let result = result.and_then(|()| match &patch.meta {
            Some((_, after)) if !after.is_finite() => Err(CommandError::Invalid(NOT_FINITE.into())),
            _ => Ok(()),
        });
        self.pending_total = None;
        let result = result.and_then(|()| {
            if self.restoring {
                Ok(())
            } else {
                self.check_total_models(&patch)
            }
        });
        match result {
            Ok(()) => {
                if !patch.is_empty() {
                    self.revision = next_revision();
                    let mut cs = patch.change_set(true, self.revision, &op(), self.origin);
                    cs.detail = detail;
                    self.log.push(cs);
                    patch.serial = SERIALS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    patch.origin = self.origin;
                    self.undo.push(patch);
                    self.redo.clear();
                    if self.open_run.is_none() {
                        self.trim_history();
                    }
                }
                // The total belongs to the revision that is current now (a step that changed
                // nothing keeps the revision, and so keeps a total that was true for it).
                if let Some(t) = self.pending_total {
                    self.total_cache = Some((self.revision, t));
                }
                Ok(out)
            }
            Err(e) => {
                patch.apply(&mut self.doc, false);
                Err(e)
            }
        }
    }

    /// Puts the history that waited in the file into the document (DOC-21), with the notes of
    /// the check. It is no change of the document: there is no undo step and the revision stays,
    /// because the history was always the document's, only not read yet.
    pub fn adopt_history(
        &mut self,
        history: Option<crate::history::HistoryData>,
        notes: Vec<String>,
    ) {
        self.doc.history = history;
        self.doc.lazy_history = None;
        for n in notes {
            self.doc.add_load_note(n);
        }
    }

    /// Replaces the pictures that cannot be found by placeholders (see
    /// `Document::replace_missing_pictures`) as one undo step, so the person can take it back. The
    /// undo brings back the handles of the pictures that are not there; the next save asks again.
    /// Returns how many pictures were replaced.
    pub fn replace_missing_pictures_with_undo(
        &mut self,
        missing: &std::collections::HashSet<String>,
    ) -> usize {
        let mut count = 0;
        let ids: Vec<ObjectId> = self
            .doc
            .objects
            .iter()
            .filter(|(_, o)| {
                matches!(&o.shape, Shape::Underlay(u)
                    if u.png.lazy().is_some_and(|l| missing.contains(l.hash())))
            })
            .map(|(id, _)| *id)
            .collect();
        let _ = self.transact(
            || "replace_missing_pictures".to_string(),
            None,
            |tx, _| {
                for id in &ids {
                    tx.touch(*id);
                }
                count = tx.doc.replace_missing_pictures(missing);
                Ok(())
            },
        );
        count
    }

    /// Changes the document without an undo step and without a new revision. For a repair that
    /// makes the memory equal to the file that was just saved (the pictures that could not be
    /// found became placeholders in the file): it is no edit by the person.
    pub fn repair_without_undo(&mut self, f: impl FnOnce(&mut crate::model::Document)) {
        f(&mut self.doc);
    }

    /// Sets or clears the history of the document (the named versions, see `crate::history`) as
    /// one undo step. Returns false if nothing changed.
    pub fn set_history(&mut self, history: Option<crate::history::HistoryData>) -> bool {
        self.set_history_with(history, "set_history", None)
    }

    /// Like [`Editor::set_history`], with the name of the step (the `op` of the change set) and a
    /// detail that goes into the change set (what the change was, for the ones who follow the
    /// events).
    pub fn set_history_with(
        &mut self,
        history: Option<crate::history::HistoryData>,
        op: &str,
        detail: Option<Value>,
    ) -> bool {
        let before = self.revision;
        let _ = self.transact(
            || op.to_string(),
            detail,
            |tx, _| {
                tx.doc.history = history;
                Ok(())
            },
        );
        self.revision != before
    }

    /// Makes the content of the document equal to `target` as one undo step (REV-01 restore): the
    /// objects with their z-order, the layers, classes, resources, drawing data and the
    /// georeference. The history is set to `history`. The active layer and class stay if `target`
    /// has them. Objects that did not change keep their place in the undo step, so a restore of a
    /// big document costs what changed. Returns false if nothing changed.
    pub fn restore_content(
        &mut self,
        target: &Document,
        history: Option<crate::history::HistoryData>,
    ) -> Result<bool, CommandError> {
        self.restore_content_with(target, history, "restore", None)
    }

    /// Like [`Editor::restore_content`], with the name of the step and a detail for the change
    /// set (see [`Editor::set_history_with`]).
    pub fn restore_content_with(
        &mut self,
        target: &Document,
        history: Option<crate::history::HistoryData>,
        op: &str,
        detail: Option<Value>,
    ) -> Result<bool, CommandError> {
        let before = self.revision;
        self.restoring = true;
        let done = self.transact(
            || op.to_string(),
            detail,
            |tx, _| {
                tx.replace_content(target, true);
                tx.doc.history = history;
                Ok(())
            },
        );
        self.restoring = false;
        done?;
        self.note_definition_problems();
        Ok(self.revision != before)
    }

    /// The models over all instances, counted over all objects.
    fn count_total(&mut self) -> usize {
        self.total_recounts += 1;
        crate::component::total_models(&self.doc)
    }

    /// The total after `patch` was applied forward (or taken back, with `forward` off) to a
    /// document whose total was `base` before. `None` if the patch changes the resources (then
    /// the models of an instance may change too, and the objects must be counted again). Reads
    /// the resources of the document now, which are those of both states.
    fn total_through(&self, base: usize, patch: &Patch, forward: bool) -> Option<usize> {
        if patch.meta.is_some() {
            return None;
        }
        let mut cache = crate::component::ExpansionCache::new(&self.doc.resources);
        let mut models = |o: &Object| crate::component::instance_models(o, &mut cache).unwrap_or(0);
        let (mut gain, mut loss) = (0usize, 0usize);
        for (_, o) in &patch.added {
            if forward {
                gain += models(o)
            } else {
                loss += models(o)
            }
        }
        for (_, o) in &patch.removed {
            if forward {
                loss += models(o)
            } else {
                gain += models(o)
            }
        }
        for (b, a) in &patch.modified {
            let (new, old) = if forward { (a, b) } else { (b, a) };
            gain += models(new);
            loss += models(old);
        }
        Some((base + gain).saturating_sub(loss))
    }

    /// The total of the document as it is, kept from step to step. Tests use it to check the
    /// running total against a count from scratch.
    #[doc(hidden)]
    pub fn running_total(&self) -> Option<usize> {
        self.total_cache
            .filter(|(rev, _)| *rev == self.revision)
            .map(|(_, t)| t)
    }

    /// How often the total was counted over all objects. Tests read it.
    #[doc(hidden)]
    pub fn total_recounts(&self) -> u64 {
        self.total_recounts
    }

    /// After an undo or a redo: keeps the total (from the patch, or by a count) and says so in
    /// the notes if the document is over the limit of models. An undo can bring back instances
    /// that other changes made room for, so the limit is not held against it.
    fn total_after_move(&mut self, before: Option<usize>, patch: &Patch, forward: bool) {
        let total = match before.and_then(|b| self.total_through(b, patch, forward)) {
            Some(t) => t,
            None => self.count_total(),
        };
        self.total_cache = Some((self.revision, total));
        if total > crate::component::MAX_TOTAL_MODELS {
            self.note_definition_problems();
        }
    }

    /// Refuses a step that takes the models over all instances over
    /// [`component::MAX_TOTAL_MODELS`] (MOD-07): the scene of an instance holds its own copy of the
    /// points, so the total is what memory must hold. A step that does not make the total
    /// larger is always allowed, also in a document that is over the limit already (it came
    /// with a file, a restored version or another user, and it has a finding).
    ///
    /// The total of the document is kept from step to step. A step that changes no resource
    /// adds the models of the instances it adds and takes off those it removes, so a script that
    /// adds a thousand instances one by one does not walk all objects a thousand times. A step
    /// that changes the resources (or a first step) counts all instances once.
    fn check_total_models(&mut self, patch: &Patch) -> Result<(), CommandError> {
        let cached = self
            .total_cache
            .filter(|(rev, _)| *rev == self.revision)
            .map(|(_, t)| t);
        let after = match cached.and_then(|before| self.total_through(before, patch, true)) {
            Some(t) => t,
            None => self.count_total(),
        };
        self.pending_total = Some(after);
        if after <= crate::component::MAX_TOTAL_MODELS {
            return Ok(());
        }
        // Over the limit. What was the total before the step?
        let before = match cached {
            Some(t) => t,
            None => {
                patch.apply(&mut self.doc, false);
                let t = crate::component::total_models(&self.doc);
                patch.apply(&mut self.doc, true);
                t
            }
        };
        if after <= before {
            return Ok(());
        }
        self.pending_total = None;
        let mut cache = crate::component::ExpansionCache::new(&self.doc.resources);
        let budget = crate::component::Budget::of(&self.doc, &mut cache);
        let message = budget
            .error(&self.doc, &mut cache)
            .map_or_else(|| "too many models".to_string(), |e| e.to_string());
        Err(CommandError::Invalid(message))
    }

    /// A definition that came with a restored version or from other users can be over a limit
    /// (the limits are held by the commands, not by the content that arrives). It stays, its
    /// instances are drawn as marked placeholders, and the person gets a note instead of a
    /// surprise at the next local edit.
    fn note_definition_problems(&mut self) {
        for note in crate::component::definition_findings(&self.doc) {
            if !self.doc.load_notes().contains(&note) {
                self.doc.add_load_note(note);
            }
        }
    }

    pub fn undo(&mut self) -> bool {
        let Some(p) = self.undo.pop() else {
            return false;
        };
        let before = self.running_total();
        p.apply(&mut self.doc, false);
        self.revision = next_revision();
        self.total_after_move(before, &p, false);
        self.log
            .push(p.change_set(false, self.revision, "undo", self.origin));
        self.last_moved = Some((p.serial, false));
        self.redo.push(p);
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(p) = self.redo.pop() else {
            return false;
        };
        let before = self.running_total();
        p.apply(&mut self.doc, true);
        self.revision = next_revision();
        self.total_after_move(before, &p, true);
        self.log
            .push(p.change_set(true, self.revision, "redo", self.origin));
        self.last_moved = Some((p.serial, true));
        self.undo.push(p);
        true
    }

    /// Makes this document equal to `doc`, which came from other users of a shared document
    /// (collaboration, PLAT-07). It is not a command: it has no undo step and it empties the undo
    /// and redo history, because the steps no longer fit the document. It logs one change set with
    /// the origin `Remote` that lists the added, changed and removed things, so subscribers learn
    /// exactly what changed and keep their caches for the rest. Returns `None` (and does nothing)
    /// if the document is already equal. The generator of IDs of the current document stays.
    pub fn apply_remote(&mut self, mut doc: Document) -> Option<ChangeSet> {
        // The history is local to the file: it does not travel with a shared document.
        doc.history = self.doc.history.clone();
        if doc == self.doc {
            return None;
        }
        fn objs(d: &Document) -> Vec<(ObjectId, &Object)> {
            d.objects.iter().map(|(k, v)| (*k, v)).collect()
        }
        fn layers(m: &Meta) -> Vec<(LayerId, &Layer)> {
            m.layers.iter().map(|l| (l.id, l)).collect()
        }
        fn classes(m: &Meta) -> Vec<(ClassId, &Class)> {
            m.classes.iter().map(|l| (l.id, l)).collect()
        }
        fn resources(m: &Meta) -> Vec<(ResourceId, &Resource)> {
            m.resources.iter().map(|l| (l.id, l)).collect()
        }
        let (a, c, r) = change::diff_by_id(&objs(&self.doc), &objs(&doc));
        let mut added = IdsByKind {
            objects: a,
            ..Default::default()
        };
        let mut changed = IdsByKind {
            objects: c,
            ..Default::default()
        };
        let mut removed = IdsByKind {
            objects: r,
            ..Default::default()
        };
        let (old, new) = (Meta::of(&self.doc), Meta::of(&doc));
        (added.layers, changed.layers, removed.layers) =
            change::diff_by_id(&layers(&old), &layers(&new));
        (added.classes, changed.classes, removed.classes) =
            change::diff_by_id(&classes(&old), &classes(&new));
        (added.resources, changed.resources, removed.resources) =
            change::diff_by_id(&resources(&old), &resources(&new));
        issue_changes(
            &self.doc.issues,
            &doc.issues,
            &mut added,
            &mut changed,
            &mut removed,
        );
        let document = DocumentChanged {
            active_layer: old.active_layer != new.active_layer,
            active_class: old.active_class != new.active_class,
            georef: old.georef != new.georef,
            drawing: old.drawing != new.drawing,
            history: false,
            markups: self.doc.markups != doc.markups,
        };
        // The generator of IDs belongs to this editor, not to the document that came in.
        doc.swap_ids(&mut self.doc);
        self.doc = doc;
        self.note_definition_problems();
        self.undo.clear();
        self.redo.clear();
        self.revision = next_revision();
        let cs = ChangeSet {
            revision: self.revision,
            op: "remote".into(),
            origin: Origin::Remote,
            added,
            changed,
            removed,
            document,
            detail: None,
        };
        self.log.push(cs.clone());
        Some(cs)
    }

    /// Writes stacking keys into the objects and layers (the field `order` in `extra`) without a
    /// command, an undo step, a revision or a change set. The keys are bookkeeping for
    /// collaboration (see `kadakas-collab`): the document must carry them so that a saved file
    /// keeps them, but they are not a change that a user made or that anything draws, exports or
    /// caches (the revision exists to find stale caches, and nothing reads the keys but the
    /// collaboration code). An undo step needs no key either: it restores the objects it saved, and
    /// the collaboration code writes the keys again at the next sync. Returns true if a key
    /// changed.
    pub fn stamp_order_keys(
        &mut self,
        objects: &std::collections::HashMap<ObjectId, String>,
        layers: &std::collections::HashMap<LayerId, String>,
    ) -> bool {
        let mut changed = false;
        let set = |extra: &mut serde_json::Map<String, Value>, key: &String| {
            if extra.get("order").and_then(Value::as_str) == Some(key.as_str()) {
                return false;
            }
            extra.insert("order".into(), Value::String(key.clone()));
            true
        };
        for (id, key) in objects {
            if let Some(o) = self.doc.object_mut(*id) {
                changed |= set(&mut o.extra, key);
            }
        }
        for l in &mut self.doc.layers {
            if let Some(key) = layers.get(&l.id) {
                changed |= set(&mut l.extra, key);
            }
        }
        changed
    }

    /// Who makes the changes from now on. The change sets say it (see `crate::change`). A new
    /// editor starts with `Origin::User`.
    pub fn set_origin(&mut self, origin: Origin) {
        self.origin = origin;
    }

    pub fn origin(&self) -> Origin {
        self.origin
    }

    /// The latest change sets: one for every command, undo and redo since the editor was made
    /// (older ones go when the log is full).
    pub fn change_log(&self) -> &ChangeLog {
        &self.log
    }

    /// The change sets with a revision above `revision`, oldest first, and whether older ones
    /// that the caller needs were dropped.
    pub fn changes_since(&self, revision: u64) -> change::ChangesSince<'_> {
        self.log.since(revision)
    }

    /// A rough size of the undo and redo steps in bytes.
    pub fn history_bytes(&self) -> u64 {
        self.undo.iter().chain(&self.redo).map(|p| p.bytes).sum()
    }

    /// A rough size of the change log in bytes.
    pub fn log_bytes(&self) -> u64 {
        self.log.approx_bytes()
    }

    /// Caps the undo steps by size: when the steps hold more bytes, the oldest ones are dropped
    /// (the newest step always stays). `u64::MAX`: no cap.
    /// Sets the largest picture file (bytes) and the most pixels that a command may bring into the
    /// document. The limits never go above those of the file format. Every way to add a picture
    /// passes here: `SetPlantPicture`, `AddResource`, `ModifyResource` and `Batch`.
    pub fn set_picture_limits(&mut self, max_bytes: usize, max_pixels: u64) {
        self.picture_limits = (
            max_bytes.min(crate::picture::MAX_PICTURE_BYTES),
            max_pixels.min(crate::picture::MAX_PICTURE_PIXELS),
        );
    }

    fn check_pictures(&self, cmd: &Command) -> Result<(), CommandError> {
        check_picture_limits(self.picture_limits, cmd)
    }

    pub fn set_history_limit(&mut self, bytes: u64) {
        self.history_limit = bytes;
        self.trim_history();
    }

    fn trim_history(&mut self) {
        if self.history_limit == u64::MAX {
            return;
        }
        let mut total = self.history_bytes();
        let mut drop = 0;
        while total > self.history_limit && drop + 1 < self.undo.len() {
            total -= self.undo[drop].bytes;
            drop += 1;
        }
        self.max_trimmed_serial = self
            .undo
            .drain(..drop)
            .map(|p| p.serial)
            .fold(self.max_trimmed_serial, u64::max);
        // Redo steps count too: they go first when the size is over the cap.
        while total > self.history_limit && !self.redo.is_empty() {
            total -= self.redo.remove(0).bytes;
        }
    }

    /// Number of steps that `undo` can take back.
    pub fn undo_depth(&self) -> usize {
        self.undo.len()
    }

    /// Takes back the last `steps` steps and forgets them: they cannot be redone. For a host that
    /// refuses a call after it ran (see `SessionLimits`).
    pub fn rollback(&mut self, steps: usize) {
        if steps == 0 || self.undo.is_empty() {
            return;
        }
        for _ in 0..steps {
            let Some(p) = self.undo.pop() else { break };
            p.apply(&mut self.doc, false);
            self.revision = next_revision();
            self.log
                .push(p.change_set(false, self.revision, "rollback", self.origin));
        }
        self.redo.clear();
    }

    /// Opens a run: the commands that follow are meant to become one undo step (or to be taken
    /// back). The history limit does not drop steps until [`Editor::squash_run`] or
    /// [`Editor::rollback_run`], so the steps of the run are counted exactly.
    pub fn begin_run(&mut self) -> RunMark {
        let id = RUN_IDS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.open_run = Some(id);
        RunMark {
            revision: self.revision,
            undo_len: self.undo.len(),
            id,
        }
    }

    /// True if this run is the one that is open in this editor.
    pub fn run_is_open(&self, mark: &RunMark) -> bool {
        self.open_run == Some(mark.id)
    }

    /// How many undo steps the run has made so far. Exact: it is the number of steps above the
    /// length at the start, so a step that a command in the run took back again (a call that
    /// failed and undid its own steps) is not counted, and no step from before the run is.
    pub fn run_steps(&self, mark: &RunMark) -> usize {
        self.undo.len().saturating_sub(mark.undo_len)
    }

    /// The bytes of the undo steps (an estimate), for a limit.
    pub fn undo_bytes(&self) -> u64 {
        self.history_bytes()
    }

    /// Ends a run and merges its steps into one. The change sets of the single steps leave the
    /// log (nobody read them) and the sum takes their place, so a follower of the log, such as
    /// the collaboration client or `events.poll`, sees the run once. Returns the number of steps
    /// that the run had. A run that is not the open one of this editor (the document was
    /// replaced) is left alone and gives 0.
    pub fn squash_run(&mut self, mark: RunMark, op: &str) -> usize {
        if !self.run_is_open(&mark) {
            return 0;
        }
        let steps = self.run_steps(&mark);
        self.open_run = None;
        if steps >= 2 {
            self.log.remove_after(mark.revision);
            self.squash_last(steps, op);
        }
        self.trim_history();
        steps
    }

    /// Ends a run and takes all of it back. The steps are forgotten (they cannot be redone) and
    /// leave no trace in the log. A run that is not the open one of this editor is left alone.
    pub fn rollback_run(&mut self, mark: RunMark) {
        if !self.run_is_open(&mark) {
            return;
        }
        let steps = self.run_steps(&mark);
        self.open_run = None;
        for _ in 0..steps {
            let Some(p) = self.undo.pop() else { break };
            p.apply(&mut self.doc, false);
        }
        if steps > 0 {
            self.redo.clear();
            self.log.remove_after(mark.revision);
            // Caches of the states in between must not be taken for this one.
            self.revision = next_revision();
        }
        self.trim_history();
    }

    /// Merges the last `steps` undo steps into one, so that one undo takes back all of them (a
    /// script that made many changes is one step for the person). Returns how many steps were
    /// merged: `steps`, or fewer if the history has fewer (the oldest steps may have been dropped
    /// by the history limit). Fewer than two steps are left as they are. The redo steps are
    /// forgotten, as after any new change. The change log keeps the change sets of the single
    /// steps and gets one more with the sum of them, named `op`, for the origin that is set now.
    ///
    /// The merged step is made from the document before and after, like a restore of a version, so
    /// it holds exactly the net change; a step that undid another one disappears from it.
    pub fn squash_last(&mut self, steps: usize, op: &str) -> usize {
        let steps = steps.min(self.undo.len());
        if steps < 2 {
            return steps;
        }
        let after = self.doc.clone();
        let mut popped: Vec<Patch> = Vec::with_capacity(steps);
        for _ in 0..steps {
            let p = self.undo.pop().expect("the history has this many steps");
            p.apply(&mut self.doc, false);
            popped.push(p);
        }
        self.redo.clear();
        let (history, issues) = (after.history.clone(), after.issues.clone());
        let markups = after.markups.clone();
        let merged = self.transact(
            || op.to_string(),
            None,
            |tx, _| {
                tx.replace_content(&after, false);
                tx.doc.active_layer = after.active_layer;
                tx.doc.active_class = after.active_class;
                tx.doc.history = history;
                tx.doc.issues = issues;
                tx.doc.markups = markups;
                Ok(())
            },
        );
        if merged.is_err() {
            // The document was valid after the steps, so this does not happen. If it does, the
            // steps come back as they were.
            for p in popped.into_iter().rev() {
                p.apply(&mut self.doc, true);
                self.undo.push(p);
            }
            return 0;
        }
        steps
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }
}

#[cfg(test)]
mod tests {

    fn line_json(x: f64) -> serde_json::Value {
        serde_json::json!({"op": "add_object", "shape":
            {"kind": "line", "a": [x, 0.0], "b": [x + 1.0, 1.0]}})
    }

    /// A batch that makes `n` lines and then arranges the ones in `which` to the back or front:
    /// the new objects are not made in the order they end up in. Redo and undo must give exactly
    /// the document, whatever `n` is (the helpers have a path for few objects and one for many).
    fn batch_with_arrange(n: usize, which: &[usize], how: &str) {
        // Some objects that were there before.
        let fresh = || {
            let mut ed = Editor::with_sequential_ids();
            for k in 0..3 {
                ed.execute(&serde_json::from_value(line_json(100.0 + f64::from(k))).unwrap())
                    .unwrap();
            }
            ed
        };
        let mut ed = fresh();
        let before = ed.doc().clone();
        // The ids of the new lines are the next ones in a sequential editor.
        let mut probe = fresh();
        let made: Vec<ObjectId> = (0..n)
            .map(|k| {
                let out = probe
                    .execute(&serde_json::from_value(line_json(f64::from(k as u32))).unwrap())
                    .unwrap();
                ObjectId(out.created[0])
            })
            .collect();
        let mut commands: Vec<serde_json::Value> = (0..n).map(|k| line_json(k as f64)).collect();
        for &w in which {
            commands.push(serde_json::json!({"op": "arrange", "ids": [made[w % n]], "how": how}));
        }
        let batch: Command =
            serde_json::from_value(serde_json::json!({"op": "batch", "commands": commands}))
                .unwrap();
        ed.execute(&batch).unwrap();
        let after = ed.doc().clone();
        assert_eq!(after.objects.len(), 3 + n);
        assert!(ed.undo(), "undo, n = {n}");
        assert_eq!(ed.doc(), &before, "undo left something behind, n = {n}");
        assert!(ed.redo(), "redo, n = {n}");
        assert_eq!(ed.doc(), &after, "redo, n = {n}");
        assert!(ed.undo());
        assert_eq!(ed.doc(), &before);
    }

    #[test]
    fn squashed_steps_undo_and_redo_as_one() {
        let mut ed = Editor::with_sequential_ids();
        for k in 0..3 {
            ed.execute(&serde_json::from_value(line_json(f64::from(k))).unwrap())
                .unwrap();
        }
        let before = ed.doc().clone();
        let depth = ed.undo_depth();
        // Four steps: a layer, two lines, a delete of the first old line.
        let steps = [
            serde_json::json!({"op": "add_layer", "name": "Made by a script"}),
            line_json(50.0),
            line_json(60.0),
            serde_json::json!({"op": "delete_objects", "ids": [ed.doc().objects.keys().next().unwrap()]}),
        ];
        for c in steps {
            ed.execute(&serde_json::from_value(c).unwrap()).unwrap();
        }
        let after = ed.doc().clone();
        assert_eq!(ed.undo_depth(), depth + 4);
        assert_eq!(ed.squash_last(4, "script"), 4);
        assert_eq!(ed.undo_depth(), depth + 1, "one step is left");
        assert_eq!(ed.doc(), &after, "the document did not change");
        assert!(ed.undo());
        assert_eq!(ed.doc(), &before, "one undo takes back all of it");
        assert!(ed.redo());
        assert_eq!(ed.doc(), &after, "and one redo brings it back");
        // Fewer than two steps are left alone; more than there are is cut to what exists.
        assert_eq!(ed.squash_last(1, "x"), 1);
        assert_eq!(ed.squash_last(1000, "x"), depth + 1);
        assert_eq!(ed.undo_depth(), 1);
    }

    #[test]
    fn a_run_is_one_step_also_with_a_tiny_history_limit_and_leaves_one_change_set() {
        let mut ed = Editor::with_sequential_ids();
        ed.set_history_limit(1);
        for k in 0..2 {
            ed.execute(&serde_json::from_value(line_json(f64::from(k))).unwrap())
                .unwrap();
        }
        let before = ed.doc().clone();
        let revision = ed.revision();
        let mark = ed.begin_run();
        for k in 0..5 {
            ed.execute(&serde_json::from_value(line_json(10.0 + f64::from(k))).unwrap())
                .unwrap();
        }
        assert_eq!(
            ed.run_steps(&mark),
            5,
            "the limit did not drop steps of the run"
        );
        let after = ed.doc().clone();
        assert_eq!(ed.squash_run(mark, "script.eval"), 5);
        assert_eq!(ed.doc(), &after);
        let changes = ed.changes_since(revision);
        assert_eq!(changes.changes.len(), 1, "one change set for the run");
        assert_eq!(changes.changes[0].added.len(), 5);
        assert!(ed.undo(), "one undo");
        assert_eq!(ed.doc(), &before);
        assert!(ed.redo());
        assert_eq!(ed.doc(), &after);
    }

    #[test]
    fn steps_that_a_command_of_the_run_took_back_are_not_counted_and_the_edit_before_the_run_stays()
    {
        let mut ed = Editor::with_sequential_ids();
        ed.execute(&serde_json::from_value(line_json(0.0)).unwrap())
            .unwrap();
        let before_run = ed.doc().clone();
        let mark = ed.begin_run();
        // A call of the run that makes a step and takes it back (as a session limit does).
        ed.execute(&serde_json::from_value(line_json(1.0)).unwrap())
            .unwrap();
        ed.rollback(1);
        ed.execute(&serde_json::from_value(line_json(2.0)).unwrap())
            .unwrap();
        assert_eq!(ed.run_steps(&mark), 1, "exact: one step above the start");
        // A failure takes back the step of the run and not the edit before it.
        ed.rollback_run(mark);
        assert_eq!(ed.doc(), &before_run, "the person's edit survives");
        assert!(ed.can_undo(), "and can still be undone");
        // The same in a run that works: the edit before the run is not merged into its step.
        let mark = ed.begin_run();
        ed.execute(&serde_json::from_value(line_json(5.0)).unwrap())
            .unwrap();
        ed.rollback(1);
        ed.execute(&serde_json::from_value(line_json(6.0)).unwrap())
            .unwrap();
        ed.execute(&serde_json::from_value(line_json(7.0)).unwrap())
            .unwrap();
        let after = ed.doc().clone();
        assert_eq!(ed.squash_run(mark, "script"), 2);
        assert_eq!(ed.doc(), &after);
        assert!(ed.undo());
        assert_eq!(
            ed.doc(),
            &before_run,
            "one undo takes back the run, not the edit before it"
        );
        assert!(ed.undo(), "the earlier edit is a step of its own");
    }

    #[test]
    fn a_run_of_another_editor_is_left_alone() {
        let mut a = Editor::with_sequential_ids();
        let mut b = Editor::with_sequential_ids();
        let mark = a.begin_run();
        assert!(a.run_is_open(&mark) && !b.run_is_open(&mark));
        b.execute(&serde_json::from_value(line_json(1.0)).unwrap())
            .unwrap();
        let doc = b.doc().clone();
        assert_eq!(b.squash_run(mark, "x"), 0);
        b.rollback_run(mark);
        assert_eq!(b.doc(), &doc, "nothing of the foreign run was applied");
    }

    #[test]
    fn a_run_that_is_taken_back_leaves_no_trace() {
        let mut ed = Editor::with_sequential_ids();
        ed.execute(&serde_json::from_value(line_json(0.0)).unwrap())
            .unwrap();
        let before = ed.doc().clone();
        let (revision, depth) = (ed.revision(), ed.undo_depth());
        let mark = ed.begin_run();
        for k in 0..3 {
            ed.execute(&serde_json::from_value(line_json(5.0 + f64::from(k))).unwrap())
                .unwrap();
        }
        ed.rollback_run(mark);
        assert_eq!(ed.doc(), &before);
        assert_eq!(ed.undo_depth(), depth);
        assert!(!ed.can_redo());
        assert!(
            ed.changes_since(revision).changes.is_empty(),
            "the log has nothing of it"
        );
        assert_ne!(
            ed.revision(),
            revision,
            "a new revision, so no cache takes it for the old state"
        );
        // An empty run changes nothing.
        let mark = ed.begin_run();
        let r = ed.revision();
        ed.rollback_run(mark);
        assert_eq!(ed.revision(), r);
        let mark = ed.begin_run();
        assert_eq!(ed.squash_run(mark, "x"), 0);
    }

    #[test]
    fn a_squash_does_not_bring_back_a_picture_that_the_run_removed() {
        // The pictures of issues stay across a restore of a version (they are not part of it), but a
        // run that removed an issue and its picture must not get the picture back.
        let mut ed = Editor::with_sequential_ids();
        let mark = ed.begin_run();
        ed.execute(&serde_json::from_value(line_json(1.0)).unwrap())
            .unwrap();
        ed.execute(&serde_json::from_value(line_json(2.0)).unwrap())
            .unwrap();
        let after = ed.doc().resources.len();
        ed.squash_run(mark, "x");
        assert_eq!(ed.doc().resources.len(), after);
    }

    #[test]
    fn a_batch_that_arranges_what_it_made_undoes_and_redoes_exactly() {
        for n in 1..=20 {
            batch_with_arrange(n, &[n - 1], "back");
            batch_with_arrange(n, &[0], "front");
            batch_with_arrange(n, &[n - 1, 0], "back");
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(100))]

        #[test]
        fn batches_with_arrange_undo_and_redo_exactly(
            n in 1usize..30,
            which in prop::collection::vec(0usize..30, 1..5),
            how in prop::sample::select(vec!["back", "front", "forward", "backward"]),
        ) {
            batch_with_arrange(n, &which, how);
        }
    }

    /// A restore of a big drawing, its undo and its redo move the entries of the list a few times,
    /// not once for each object (that was quadratic).
    #[test]
    fn a_restore_of_many_objects_does_not_shift_the_list_for_each_one() {
        let mut ed = Editor::with_sequential_ids();
        for i in 0..3000 {
            ed.execute(&Command::AddObject {
                shape: Shape::Circle {
                    center: DVec2::new(f64::from(i), 0.0),
                    radius: 1.0,
                },
                layer: None,
                class: None,
                attrs: Attributes::default(),
            })
            .unwrap();
        }
        let before = ed.doc().clone();
        // The target: every second object changed, and the order reversed for the others.
        let mut target = before.clone();
        let mut items: Vec<_> = target.objects.drain(..).collect();
        items.reverse();
        for (n, (id, mut o)) in items.into_iter().enumerate() {
            if n % 2 == 0 {
                o.shape = Shape::Circle {
                    center: DVec2::new(5.0, f64::from(n as u32)),
                    radius: 2.0,
                };
            }
            target.objects.insert(id, o);
        }
        SHIFTS.with(|c| c.set(0));
        assert!(ed.restore_content(&target, None).unwrap());
        assert_eq!(
            ed.doc().objects.keys().collect::<Vec<_>>(),
            target.objects.keys().collect::<Vec<_>>()
        );
        assert!(ed.doc().objects.values().eq(target.objects.values()));
        assert!(ed.undo());
        assert_eq!(ed.doc(), &before);
        assert!(ed.redo());
        assert!(ed.doc().objects.values().eq(target.objects.values()));
        let shifts = SHIFTS.with(std::cell::Cell::get);
        assert!(shifts <= 3 * FEW, "{shifts} shifts of a list of 3000");
    }
    use super::*;
    use proptest::prelude::*;

    fn line(x: f64) -> Command {
        Command::AddObject {
            shape: Shape::Line {
                a: DVec2::new(x, 0.0),
                b: DVec2::new(x, 10.0),
            },
            layer: None,
            class: None,
            attrs: Attributes::default(),
        }
    }

    #[test]
    fn set_georeference_undoes_and_rejects_bad_numbers() {
        use crate::georef::Georeference;
        let g = Georeference {
            crs: "EPSG:3067".into(),
            origin: DVec2::new(1.0, 2.0),
            rotation: 0.0,
            user_origin: DVec2::ZERO,
        };
        let mut ed = Editor::default();
        ed.execute(&Command::SetGeoreference {
            georef: Some(g.clone()),
        })
        .unwrap();
        assert_eq!(ed.doc().georef, Some(g.clone()));
        let json = serde_json::to_string(ed.doc()).unwrap();
        assert_eq!(Document::from_json(&json).unwrap().georef, Some(g.clone()));
        assert!(ed.undo());
        assert_eq!(ed.doc().georef, None);
        assert!(ed.redo());
        let bad = Georeference {
            rotation: f64::NAN,
            ..g
        };
        assert!(
            ed.execute(&Command::SetGeoreference { georef: Some(bad) })
                .is_err()
        );
        ed.execute(&Command::SetGeoreference { georef: None })
            .unwrap();
        assert_eq!(ed.doc().georef, None);
    }

    #[test]
    fn undo_redo_restores_order() {
        let mut ed = Editor::default();
        let ids: Vec<ObjectId> = (0..4)
            .map(|i| ObjectId(ed.execute(&line(i as f64)).unwrap().created[0]))
            .collect();
        let full = ed.doc.clone();
        ed.execute(&Command::DeleteObjects {
            ids: vec![ids[1], ids[2]],
        })
        .unwrap();
        assert_eq!(ed.doc.objects.len(), 2);
        ed.undo();
        assert_eq!(ed.doc, full);
        ed.redo();
        assert_eq!(ed.doc.objects.len(), 2);
    }

    #[test]
    fn failed_batch_rolls_back() {
        let mut ed = Editor::default();
        let before = ed.doc.objects.clone();
        let err = ed.execute(&Command::Batch {
            commands: vec![
                line(0.0),
                Command::DeleteObjects {
                    ids: vec![ObjectId::from_num(999)],
                },
            ],
        });
        assert_eq!(err, Err(CommandError::NoObject(ObjectId::from_num(999))));
        assert_eq!(ed.doc.objects, before);
        assert!(!ed.can_undo());
    }

    #[test]
    fn locked_layer_rejects_edits() {
        let mut ed = Editor::default();
        let id = ObjectId(ed.execute(&line(0.0)).unwrap().created[0]);
        ed.execute(&Command::ModifyLayer {
            id: LayerId::from_num(1),
            name: None,
            visible: None,
            locked: Some(true),
            elevation: None,
            scale: None,
        })
        .unwrap();
        let r = ed.execute(&Command::MoveObjects {
            ids: vec![id],
            delta: DVec2::X,
        });
        assert_eq!(r, Err(CommandError::LayerLocked(LayerId::from_num(1))));
    }

    #[test]
    fn layer_changes_undo() {
        let mut ed = Editor::default();
        let lid = ed
            .execute(&Command::AddLayer {
                name: "Site".into(),
                elevation: 0.0,
                scale: None,
                kind: None,
            })
            .unwrap()
            .created[0];
        ed.execute(&Command::SetActive {
            layer: Some(LayerId(lid)),
            class: None,
        })
        .unwrap();
        ed.undo();
        assert_eq!(ed.doc.active_layer, FIRST_LAYER);
        ed.undo();
        assert_eq!(ed.doc.layers.len(), 1);
    }

    fn add_to(ed: &mut Editor, shape: Shape) -> ObjectId {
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

    fn circle() -> Shape {
        Shape::Circle {
            center: DVec2::ZERO,
            radius: 5.0,
        }
    }

    fn lock_layer(ed: &mut Editor, id: LayerId, locked: bool) {
        ed.execute(&Command::ModifyLayer {
            id,
            name: None,
            visible: None,
            locked: Some(locked),
            elevation: None,
            scale: None,
        })
        .unwrap();
    }

    #[test]
    fn add_object_uses_active_layer_and_class_by_default() {
        let mut ed = Editor::default();
        let lid = ed
            .execute(&Command::AddLayer {
                name: "Site".into(),
                elevation: 0.0,
                scale: None,
                kind: None,
            })
            .unwrap()
            .created[0];
        let cid = ed
            .execute(&Command::AddClass {
                name: "Trees".into(),
                attrs: Attributes::default(),
            })
            .unwrap()
            .created[0];
        ed.execute(&Command::SetActive {
            layer: Some(LayerId(lid)),
            class: Some(ClassId(cid)),
        })
        .unwrap();

        let id = add_to(&mut ed, circle());
        let o = ed.doc.object(id).unwrap();
        assert_eq!((o.layer, o.class), (LayerId(lid), ClassId(cid)));

        // Explicit layer and class win over the active ones.
        let out = ed
            .execute(&Command::AddObject {
                shape: circle(),
                layer: Some(FIRST_LAYER),
                class: Some(NONE_CLASS),
                attrs: Attributes::default(),
            })
            .unwrap();
        let o = ed.doc.object(ObjectId(out.created[0])).unwrap();
        assert_eq!((o.layer, o.class), (FIRST_LAYER, NONE_CLASS));
    }

    #[test]
    fn add_object_rejects_missing_or_locked_layer_and_class() {
        let mut ed = Editor::default();
        let add = |layer, class| Command::AddObject {
            shape: circle(),
            layer,
            class,
            attrs: Attributes::default(),
        };
        assert_eq!(
            ed.execute(&add(Some(LayerId::from_num(99)), None)),
            Err(CommandError::NoLayer(LayerId::from_num(99)))
        );
        assert_eq!(
            ed.execute(&add(None, Some(ClassId::from_num(99)))),
            Err(CommandError::NoClass(ClassId::from_num(99)))
        );
        lock_layer(&mut ed, LayerId::from_num(1), true);
        assert_eq!(
            ed.execute(&add(None, None)),
            Err(CommandError::LayerLocked(LayerId::from_num(1)))
        );
        assert!(ed.doc.objects.is_empty());
    }

    #[test]
    fn invalid_shapes_are_rejected_with_a_reason() {
        let cases = [
            (
                Shape::Circle {
                    center: DVec2::ZERO,
                    radius: 0.0,
                },
                "radius must be positive",
            ),
            (
                Shape::Arc {
                    center: DVec2::ZERO,
                    radius: -1.0,
                    start: 0.0,
                    end: 1.0,
                },
                "radius must be positive",
            ),
            (
                Shape::Plant {
                    at: DVec2::ZERO,
                    species: "x".into(),
                    spread: 0.0,
                    height: 1.0,
                },
                "spread must be positive",
            ),
            (
                Shape::Text {
                    at: DVec2::ZERO,
                    text: "x".into(),
                    height: -2.0,
                },
                "text height must be positive",
            ),
            (
                Shape::Polyline {
                    points: crate::curve::corners(&[DVec2::ZERO]),
                    closed: false,
                },
                "polyline needs 2 or more points",
            ),
            (
                Shape::Polyline3d {
                    points: vec![glam::DVec3::ZERO],
                    closed: false,
                },
                "polyline3d needs 2 or more points",
            ),
            (
                Shape::LandscapeArea {
                    boundary: crate::curve::corners(&[DVec2::ZERO, DVec2::X]),
                    name: "a".into(),
                },
                "boundary needs 3 or more points",
            ),
            (
                Shape::Hardscape {
                    boundary: crate::curve::corners(&[DVec2::ZERO, DVec2::X]),
                    material: "m".into(),
                    thickness: None,
                    elevation: None,
                },
                "boundary needs 3 or more points",
            ),
        ];
        for (shape, msg) in cases {
            let mut ed = Editor::default();
            let r = ed.execute(&Command::AddObject {
                shape: shape.clone(),
                layer: None,
                class: None,
                attrs: Attributes::default(),
            });
            assert_eq!(
                r,
                Err(CommandError::Invalid(msg.into())),
                "{}",
                shape.kind()
            );
            assert!(ed.doc.objects.is_empty());
            assert!(!ed.can_undo());
        }

        // The smallest valid shapes are accepted.
        let mut ed = Editor::default();
        add_to(
            &mut ed,
            Shape::Polyline {
                points: crate::curve::corners(&[DVec2::ZERO, DVec2::X]),
                closed: false,
            },
        );
        add_to(
            &mut ed,
            Shape::Hardscape {
                boundary: crate::curve::corners(&[DVec2::ZERO, DVec2::X, DVec2::Y]),
                material: "m".into(),
                thickness: None,
                elevation: None,
            },
        );
        add_to(
            &mut ed,
            Shape::Locus3d {
                p: glam::DVec3::new(1.0, 2.0, 3.0),
            },
        );
        add_to(
            &mut ed,
            Shape::Polyline3d {
                points: vec![glam::DVec3::ZERO, glam::DVec3::ONE],
                closed: false,
            },
        );
        assert_eq!(ed.doc.objects.len(), 4);
        let far = Shape::Locus3d {
            p: glam::DVec3::new(0.0, 0.0, 1e10),
        };
        let r = ed.execute(&Command::AddObject {
            shape: far,
            layer: None,
            class: None,
            attrs: Attributes::default(),
        });
        assert_eq!(r, Err(CommandError::Invalid(OUT_OF_RANGE.into())));
    }

    #[test]
    fn modify_object_with_invalid_shape_changes_nothing() {
        let mut ed = Editor::default();
        let id = add_to(&mut ed, circle());
        let r = ed.execute(&Command::ModifyObject {
            id,
            shape: Some(Shape::Circle {
                center: DVec2::ZERO,
                radius: -1.0,
            }),
            layer: None,
            class: None,
            attrs: None,
        });
        assert_eq!(
            r,
            Err(CommandError::Invalid("radius must be positive".into()))
        );
        assert_eq!(ed.doc.object(id).unwrap().shape, circle());
    }

    #[test]
    fn delete_objects_removes_and_reports_errors() {
        let mut ed = Editor::default();
        let a = add_to(&mut ed, circle());
        let b = add_to(&mut ed, circle());
        assert_eq!(
            ed.execute(&Command::DeleteObjects {
                ids: vec![ObjectId::from_num(999)]
            }),
            Err(CommandError::NoObject(ObjectId::from_num(999)))
        );
        assert_eq!(ed.doc.objects.len(), 2);

        ed.execute(&Command::DeleteObjects { ids: vec![a] })
            .unwrap();
        assert!(ed.doc.object(a).is_none());
        assert!(ed.doc.object(b).is_some());

        lock_layer(&mut ed, LayerId::from_num(1), true);
        assert_eq!(
            ed.execute(&Command::DeleteObjects { ids: vec![b] }),
            Err(CommandError::LayerLocked(LayerId::from_num(1)))
        );
        assert!(ed.doc.object(b).is_some());
    }

    #[test]
    fn move_objects_translates_and_rolls_back_on_error() {
        let mut ed = Editor::default();
        let a = add_to(
            &mut ed,
            Shape::Line {
                a: DVec2::ZERO,
                b: DVec2::X,
            },
        );
        let b = add_to(
            &mut ed,
            Shape::Line {
                a: DVec2::Y,
                b: DVec2::ONE,
            },
        );

        ed.execute(&Command::MoveObjects {
            ids: vec![a, b],
            delta: DVec2::new(10.0, -1.0),
        })
        .unwrap();
        assert_eq!(
            ed.doc.object(a).unwrap().shape,
            Shape::Line {
                a: DVec2::new(10.0, -1.0),
                b: DVec2::new(11.0, -1.0)
            }
        );

        // The second id is missing, so the first move must be undone too.
        let before = ed.doc.clone();
        let r = ed.execute(&Command::MoveObjects {
            ids: vec![a, ObjectId::from_num(999)],
            delta: DVec2::X,
        });
        assert_eq!(r, Err(CommandError::NoObject(ObjectId::from_num(999))));
        assert_eq!(ed.doc, before);
    }

    #[test]
    fn modify_object_changes_only_given_fields() {
        let mut ed = Editor::default();
        let lid = LayerId(
            ed.execute(&Command::AddLayer {
                name: "B".into(),
                elevation: 0.0,
                scale: None,
                kind: None,
            })
            .unwrap()
            .created[0],
        );
        let cid = ClassId(
            ed.execute(&Command::AddClass {
                name: "C".into(),
                attrs: Attributes::default(),
            })
            .unwrap()
            .created[0],
        );
        let id = add_to(&mut ed, circle());
        let original = ed.doc.object(id).unwrap().clone();

        // Only the attributes change.
        let attrs = Attributes {
            pen: Some(Color([1, 2, 3, 255])),
            fill: None,
            line_weight: Some(0.7),
            ..Default::default()
        };
        ed.execute(&Command::ModifyObject {
            id,
            shape: None,
            layer: None,
            class: None,
            attrs: Some(attrs.clone()),
        })
        .unwrap();
        let o = ed.doc.object(id).unwrap();
        assert_eq!(o.attrs, attrs);
        assert_eq!(
            (o.layer, o.class, &o.shape),
            (original.layer, original.class, &original.shape)
        );

        // Layer, class and shape change together.
        let new_shape = Shape::Rect {
            min: DVec2::ZERO,
            max: DVec2::ONE,
        };
        ed.execute(&Command::ModifyObject {
            id,
            shape: Some(new_shape.clone()),
            layer: Some(lid),
            class: Some(cid),
            attrs: None,
        })
        .unwrap();
        let o = ed.doc.object(id).unwrap();
        assert_eq!((o.layer, o.class), (lid, cid));
        assert_eq!(o.shape, new_shape);
        assert_eq!(o.attrs, attrs, "attrs untouched when None");
    }

    #[test]
    fn modify_object_errors_leave_object_unchanged() {
        let mut ed = Editor::default();
        let id = add_to(&mut ed, circle());
        let modify = |layer, class| Command::ModifyObject {
            id,
            shape: None,
            layer,
            class,
            attrs: None,
        };
        assert_eq!(
            ed.execute(&modify(Some(LayerId::from_num(99)), None)),
            Err(CommandError::NoLayer(LayerId::from_num(99)))
        );
        assert_eq!(
            ed.execute(&modify(None, Some(ClassId::from_num(99)))),
            Err(CommandError::NoClass(ClassId::from_num(99)))
        );
        assert_eq!(
            ed.execute(&Command::ModifyObject {
                id: ObjectId::from_num(999),
                shape: None,
                layer: None,
                class: None,
                attrs: None
            }),
            Err(CommandError::NoObject(ObjectId::from_num(999)))
        );

        // Moving an object into a locked layer is refused.
        let lid = LayerId(
            ed.execute(&Command::AddLayer {
                name: "Locked".into(),
                elevation: 0.0,
                scale: None,
                kind: None,
            })
            .unwrap()
            .created[0],
        );
        lock_layer(&mut ed, lid, true);
        assert_eq!(
            ed.execute(&modify(Some(lid), None)),
            Err(CommandError::LayerLocked(lid))
        );
        assert_eq!(ed.doc.object(id).unwrap().layer, FIRST_LAYER);

        // An object on a locked layer cannot be modified at all.
        lock_layer(&mut ed, lid, false);
        ed.execute(&Command::SetActive {
            layer: Some(lid),
            class: None,
        })
        .unwrap();
        let id2 = add_to(&mut ed, circle());
        lock_layer(&mut ed, lid, true);
        let r = ed.execute(&Command::ModifyObject {
            id: id2,
            shape: None,
            layer: None,
            class: None,
            attrs: None,
        });
        assert_eq!(r, Err(CommandError::LayerLocked(lid)));
    }

    #[test]
    fn add_layer_defaults_and_custom_scale() {
        let mut ed = Editor::default();
        let a = ed
            .execute(&Command::AddLayer {
                name: "Ground".into(),
                elevation: -150.0,
                scale: None,
                kind: None,
            })
            .unwrap()
            .created[0];
        let b = ed
            .execute(&Command::AddLayer {
                name: "Detail".into(),
                elevation: 0.0,
                scale: Some(20.0),
                kind: None,
            })
            .unwrap()
            .created[0];
        let la = ed.doc.layer(LayerId(a)).unwrap();
        assert_eq!(
            (
                la.name.as_str(),
                la.elevation,
                la.scale,
                la.visible,
                la.locked
            ),
            ("Ground", -150.0, 100.0, true, false)
        );
        assert_eq!(ed.doc.layer(LayerId(b)).unwrap().scale, 20.0);
        assert_ne!(a, b, "ids are unique");
    }

    #[test]
    fn modify_layer_updates_fields_and_checks_scale() {
        let mut ed = Editor::default();
        ed.execute(&Command::ModifyLayer {
            id: LayerId::from_num(1),
            name: Some("Renamed".into()),
            visible: Some(false),
            locked: Some(true),
            elevation: Some(3.0),
            scale: Some(50.0),
        })
        .unwrap();
        let l = ed.doc.layer(FIRST_LAYER).unwrap();
        assert_eq!(
            (l.name.as_str(), l.visible, l.locked, l.elevation, l.scale),
            ("Renamed", false, true, 3.0, 50.0)
        );

        let r = ed.execute(&Command::ModifyLayer {
            id: LayerId::from_num(1),
            name: None,
            visible: None,
            locked: None,
            elevation: None,
            scale: Some(0.0),
        });
        assert_eq!(
            r,
            Err(CommandError::Invalid("scale must be positive".into()))
        );
        assert_eq!(ed.doc.layer(FIRST_LAYER).unwrap().scale, 50.0);

        let r = ed.execute(&Command::ModifyLayer {
            id: LayerId::from_num(99),
            name: None,
            visible: None,
            locked: None,
            elevation: None,
            scale: None,
        });
        assert_eq!(r, Err(CommandError::NoLayer(LayerId::from_num(99))));
    }

    #[test]
    fn delete_layer_rules() {
        let mut ed = Editor::default();
        assert_eq!(
            ed.execute(&Command::DeleteLayer {
                id: LayerId::from_num(99)
            }),
            Err(CommandError::NoLayer(LayerId::from_num(99)))
        );
        assert_eq!(
            ed.execute(&Command::DeleteLayer {
                id: LayerId::from_num(1)
            }),
            Err(CommandError::LastLayer)
        );

        let lid = LayerId(
            ed.execute(&Command::AddLayer {
                name: "B".into(),
                elevation: 0.0,
                scale: None,
                kind: None,
            })
            .unwrap()
            .created[0],
        );
        ed.execute(&Command::SetActive {
            layer: Some(lid),
            class: None,
        })
        .unwrap();
        add_to(&mut ed, circle());
        assert_eq!(
            ed.execute(&Command::DeleteLayer { id: lid }),
            Err(CommandError::LayerNotEmpty(lid))
        );
        assert_eq!(ed.doc.layers.len(), 2);

        // Empty the active layer, then delete it: the active layer falls back to the first one.
        let id = ed.doc.objects[0].id;
        ed.execute(&Command::DeleteObjects { ids: vec![id] })
            .unwrap();
        ed.execute(&Command::DeleteLayer { id: lid }).unwrap();
        assert_eq!(ed.doc.layers.len(), 1);
        assert_eq!(ed.doc.active_layer, FIRST_LAYER);

        // Undo brings the layer and the active layer back.
        ed.undo();
        assert_eq!(ed.doc.layers.len(), 2);
        assert_eq!(ed.doc.active_layer, lid);
    }

    #[test]
    fn add_class_and_modify_class() {
        let mut ed = Editor::default();
        let attrs = Attributes {
            pen: Some(Color([9, 9, 9, 255])),
            fill: None,
            line_weight: Some(1.0),
            ..Default::default()
        };
        let cid = ClassId(
            ed.execute(&Command::AddClass {
                name: "Paths".into(),
                attrs: attrs.clone(),
            })
            .unwrap()
            .created[0],
        );
        let c = ed.doc.class(cid).unwrap();
        assert_eq!(
            (c.name.as_str(), c.visible, &c.attrs),
            ("Paths", true, &attrs)
        );

        ed.execute(&Command::ModifyClass {
            id: cid,
            name: Some("Walks".into()),
            visible: Some(false),
            attrs: None,
        })
        .unwrap();
        let c = ed.doc.class(cid).unwrap();
        assert_eq!(
            (c.name.as_str(), c.visible, &c.attrs),
            ("Walks", false, &attrs)
        );

        let new_attrs = Attributes::default();
        ed.execute(&Command::ModifyClass {
            id: cid,
            name: None,
            visible: None,
            attrs: Some(new_attrs.clone()),
        })
        .unwrap();
        assert_eq!(ed.doc.class(cid).unwrap().attrs, new_attrs);

        assert_eq!(
            ed.execute(&Command::ModifyClass {
                id: ClassId::from_num(99),
                name: None,
                visible: None,
                attrs: None
            }),
            Err(CommandError::NoClass(ClassId::from_num(99)))
        );
        ed.undo();
        assert_eq!(ed.doc.class(cid).unwrap().attrs, attrs);
    }

    #[test]
    fn set_active_changes_and_validates() {
        let mut ed = Editor::default();
        let cid = ClassId(
            ed.execute(&Command::AddClass {
                name: "C".into(),
                attrs: Attributes::default(),
            })
            .unwrap()
            .created[0],
        );
        ed.execute(&Command::SetActive {
            layer: None,
            class: Some(cid),
        })
        .unwrap();
        assert_eq!(ed.doc.active_class, cid);
        assert_eq!(ed.doc.active_layer, FIRST_LAYER);

        assert_eq!(
            ed.execute(&Command::SetActive {
                layer: Some(LayerId::from_num(99)),
                class: None
            }),
            Err(CommandError::NoLayer(LayerId::from_num(99)))
        );
        assert_eq!(
            ed.execute(&Command::SetActive {
                layer: None,
                class: Some(ClassId::from_num(99))
            }),
            Err(CommandError::NoClass(ClassId::from_num(99)))
        );
        assert_eq!(ed.doc.active_class, cid, "failed SetActive changes nothing");

        // A no-op command is not recorded in history.
        let mut fresh = Editor::default();
        fresh
            .execute(&Command::SetActive {
                layer: None,
                class: None,
            })
            .unwrap();
        assert!(!fresh.can_undo());

        ed.undo();
        assert_eq!(ed.doc.active_class, NONE_CLASS);
    }

    #[test]
    fn batch_is_one_undo_step_and_reports_all_created_ids() {
        let mut ed = Editor::default();
        let out = ed
            .execute(&Command::Batch {
                commands: vec![
                    Command::AddLayer {
                        name: "A".into(),
                        elevation: 0.0,
                        scale: None,
                        kind: None,
                    },
                    Command::AddLayer {
                        name: "B".into(),
                        elevation: 0.0,
                        scale: None,
                        kind: None,
                    },
                    Command::AddObject {
                        shape: circle(),
                        layer: None,
                        class: None,
                        attrs: Attributes::default(),
                    },
                ],
            })
            .unwrap();
        assert_eq!(out.created.len(), 3);
        assert_eq!(ed.doc.layers.len(), 3);
        assert_eq!(ed.doc.objects.len(), 1);

        assert!(ed.undo());
        assert_eq!(ed.doc.layers.len(), 1);
        assert!(ed.doc.objects.is_empty());
        assert!(!ed.can_undo());
    }

    #[test]
    fn failed_command_keeps_history_and_redo_is_cleared_by_new_commands() {
        let mut ed = Editor::default();
        assert!(!ed.undo());
        assert!(!ed.redo());

        add_to(&mut ed, circle());
        assert!(ed.undo());
        assert!(ed.can_redo());

        // A failed command does not touch the redo stack.
        assert!(
            ed.execute(&Command::DeleteObjects {
                ids: vec![ObjectId::from_num(999)]
            })
            .is_err()
        );
        assert!(ed.can_redo());

        // A successful command clears it.
        add_to(&mut ed, circle());
        assert!(!ed.can_redo());
        assert!(!ed.redo());
    }

    #[test]
    fn undo_and_redo_restore_layers_classes_and_active_state() {
        let mut ed = Editor::default();
        let lid = ed
            .execute(&Command::AddLayer {
                name: "L".into(),
                elevation: 2.0,
                scale: Some(10.0),
                kind: None,
            })
            .unwrap()
            .created[0];
        ed.execute(&Command::ModifyLayer {
            id: LayerId(lid),
            name: Some("M".into()),
            visible: None,
            locked: None,
            elevation: None,
            scale: None,
        })
        .unwrap();
        let after = ed.doc.clone();

        ed.undo();
        assert_eq!(ed.doc.layer(LayerId(lid)).unwrap().name, "L");
        ed.undo();
        assert!(ed.doc.layer(LayerId(lid)).is_none());
        assert!(!ed.can_undo(), "both steps are undone");

        ed.redo();
        ed.redo();
        assert_eq!(ed.doc, after);
    }

    #[test]
    fn modify_object_undo_redo_round_trip() {
        let mut ed = Editor::default();
        let id = add_to(&mut ed, circle());
        let original = ed.doc.object(id).unwrap().clone();
        let new_shape = Shape::Circle {
            center: DVec2::new(1.0, 1.0),
            radius: 2.0,
        };
        ed.execute(&Command::ModifyObject {
            id,
            shape: Some(new_shape.clone()),
            layer: None,
            class: None,
            attrs: None,
        })
        .unwrap();

        ed.undo();
        assert_eq!(ed.doc.object(id), Some(&original));
        ed.redo();
        assert_eq!(ed.doc.object(id).unwrap().shape, new_shape);
    }

    #[test]
    fn command_error_messages() {
        assert_eq!(
            CommandError::NoObject(ObjectId::from_num(3)).to_string(),
            format!("object {} does not exist", ObjectId::from_num(3)).as_str()
        );
        assert_eq!(
            CommandError::NoLayer(LayerId::from_num(4)).to_string(),
            format!("layer {} does not exist", LayerId::from_num(4)).as_str()
        );
        assert_eq!(
            CommandError::NoClass(ClassId::from_num(5)).to_string(),
            format!("class {} does not exist", ClassId::from_num(5)).as_str()
        );
        assert_eq!(
            CommandError::LayerLocked(LayerId::from_num(6)).to_string(),
            format!("layer {} is locked", LayerId::from_num(6)).as_str()
        );
        assert_eq!(
            CommandError::LayerNotEmpty(LayerId::from_num(7)).to_string(),
            format!("layer {} is not empty", LayerId::from_num(7)).as_str()
        );
        assert_eq!(
            CommandError::LastLayer.to_string(),
            "a document must keep at least one layer"
        );
        assert_eq!(
            CommandError::Invalid("bad".into()).to_string(),
            "invalid value: bad"
        );
    }

    #[test]
    fn command_json_uses_op_tag() {
        let c: Command =
            serde_json::from_str(r#"{"op":"move_objects","ids":["00000000-0000-0000-0000-000000000002"],"delta":[1.5,-2]}"#).unwrap();
        assert_eq!(
            c,
            Command::MoveObjects {
                ids: vec![ObjectId::from_num(2)],
                delta: DVec2::new(1.5, -2.0)
            }
        );
        let c: Command = serde_json::from_str(r#"{"op":"add_layer","name":"X"}"#).unwrap();
        assert_eq!(
            c,
            Command::AddLayer {
                name: "X".into(),
                elevation: 0.0,
                scale: None,
                kind: None
            }
        );
    }

    #[test]
    fn add_layer_rejects_non_positive_scale() {
        let mut ed = Editor::default();
        let r = ed.execute(&Command::AddLayer {
            name: "Bad".into(),
            elevation: 0.0,
            scale: Some(-5.0),
            kind: None,
        });
        assert_eq!(
            r,
            Err(CommandError::Invalid("scale must be positive".into()))
        );
        assert_eq!(ed.doc.layers.len(), 1);
    }

    // ---- regression tests for the review fixes ----

    fn ids_of(ed: &Editor) -> Vec<ObjectId> {
        ed.doc.objects.keys().copied().collect()
    }

    fn add_many(ed: &mut Editor, n: usize) -> Vec<ObjectId> {
        (0..n)
            .map(|i| {
                add_to(
                    ed,
                    Shape::Line {
                        a: DVec2::new(i as f64, 0.0),
                        b: DVec2::new(i as f64, 1.0),
                    },
                )
            })
            .collect()
    }

    #[test]
    fn typed_ids_are_uuid_texts_in_json() {
        assert_eq!(
            serde_json::to_value(ObjectId::from_num(7)).unwrap(),
            serde_json::json!("00000000-0000-0000-0000-000000000007")
        );
        assert_eq!(
            serde_json::from_str::<LayerId>("\"00000000-0000-0000-0000-000000000003\"").unwrap(),
            LayerId::from_num(3)
        );
        assert!(
            serde_json::from_str::<LayerId>("3").is_err(),
            "a number is not an ID"
        );
        assert_eq!(
            ObjectId::from_num(9).to_string(),
            "00000000-0000-0000-0000-000000000009"
        );
        assert_eq!(Uid::from(ClassId::from_num(4)), Uid::from_num(4));

        // New layers, classes and objects get different, version 7 IDs, in creation order.
        let mut ed = Editor::default();
        let lid = ed
            .execute(&Command::AddLayer {
                name: "L".into(),
                elevation: 0.0,
                scale: None,
                kind: None,
            })
            .unwrap()
            .created[0];
        let cid = ed
            .execute(&Command::AddClass {
                name: "C".into(),
                attrs: Attributes::default(),
            })
            .unwrap()
            .created[0];
        assert!(lid < cid);
        assert_eq!((lid.version(), cid.version()), (7, 7));
        assert!(ed.doc.layer(LayerId(lid)).is_some());
        assert!(ed.doc.class(ClassId(cid)).is_some());
    }

    #[test]
    fn undo_restores_exact_z_order_for_many_deleted_objects() {
        let mut ed = Editor::default();
        let ids = add_many(&mut ed, 30);
        let full = ids_of(&ed);
        // Delete scattered objects (more than the one-by-one limit) in two commands.
        let first: Vec<ObjectId> = ids.iter().copied().step_by(2).collect();
        let second: Vec<ObjectId> = ids.iter().copied().skip(1).step_by(4).collect();
        ed.execute(&Command::DeleteObjects { ids: first }).unwrap();
        let after_first = ids_of(&ed);
        ed.execute(&Command::DeleteObjects { ids: second }).unwrap();
        let after_second = ids_of(&ed);
        ed.undo();
        assert_eq!(ids_of(&ed), after_first);
        ed.undo();
        assert_eq!(ids_of(&ed), full);
        ed.redo();
        ed.redo();
        assert_eq!(ids_of(&ed), after_second);
    }

    #[test]
    fn batch_with_several_deletes_and_adds_undoes_to_exact_order() {
        let mut ed = Editor::default();
        let ids = add_many(&mut ed, 12);
        let full = ids_of(&ed);
        let batch = Command::Batch {
            commands: vec![
                Command::DeleteObjects {
                    ids: vec![ids[3], ids[9], ids[0]],
                },
                line(100.0),
                Command::DeleteObjects {
                    ids: vec![
                        ids[4], ids[11], ids[1], ids[2], ids[5], ids[6], ids[7], ids[8], ids[10],
                    ],
                },
                Command::MoveObjects {
                    ids: vec![],
                    delta: DVec2::X,
                },
                line(101.0),
            ],
        };
        ed.execute(&batch).unwrap();
        let after = ids_of(&ed);
        assert_eq!(after.len(), 2);
        ed.undo();
        assert_eq!(ids_of(&ed), full);
        ed.redo();
        assert_eq!(ids_of(&ed), after);
    }

    #[test]
    fn object_added_and_deleted_in_one_batch_leaves_no_history() {
        let mut ed = Editor::default();
        // The batch deletes the object it just made: its ID is planned.
        let planned = ObjectId(ed.doc.next_ids(1)[0]);
        let r = ed.execute(&Command::Batch {
            commands: vec![line(0.0), Command::DeleteObjects { ids: vec![planned] }],
        });
        assert!(r.is_ok());
        assert!(ed.doc.objects.is_empty());
        assert!(!ed.can_undo());
    }

    #[test]
    fn move_and_modify_of_new_object_in_same_batch_undo_cleanly() {
        let mut ed = Editor::default();
        let keep = add_to(&mut ed, circle());
        let before = ed.doc.clone();
        let new = ObjectId(ed.doc.next_ids(1)[0]);
        ed.execute(&Command::Batch {
            commands: vec![
                line(0.0),
                Command::MoveObjects {
                    ids: vec![new, keep],
                    delta: DVec2::X,
                },
                Command::SetData {
                    id: new,
                    set: BTreeMap::from([("k".into(), Value::from(1))]),
                    remove: vec![],
                },
            ],
        })
        .unwrap();
        assert_eq!(ed.doc.objects.len(), 2);
        ed.undo();
        // Undo keeps the ID counter on purpose, so only the content is compared.
        assert_eq!(ed.doc.objects, before.objects);
        assert_eq!(ed.doc.object(keep), before.object(keep));
    }

    #[test]
    fn duplicate_ids_are_applied_once() {
        let mut ed = Editor::default();
        let a = add_to(
            &mut ed,
            Shape::Line {
                a: DVec2::ZERO,
                b: DVec2::X,
            },
        );
        ed.execute(&Command::MoveObjects {
            ids: vec![a, a, a],
            delta: DVec2::new(5.0, 0.0),
        })
        .unwrap();
        assert_eq!(
            ed.doc.object(a).unwrap().shape,
            Shape::Line {
                a: DVec2::new(5.0, 0.0),
                b: DVec2::new(6.0, 0.0)
            }
        );
        ed.undo();
        assert_eq!(
            ed.doc.object(a).unwrap().shape,
            Shape::Line {
                a: DVec2::ZERO,
                b: DVec2::X
            }
        );

        let b = add_to(&mut ed, circle());
        let before = ids_of(&ed);
        ed.execute(&Command::DeleteObjects {
            ids: vec![b, a, b, a],
        })
        .unwrap();
        assert!(ed.doc.objects.is_empty());
        ed.undo();
        assert_eq!(ids_of(&ed), before);
    }

    #[test]
    fn non_finite_numbers_are_rejected_and_the_document_stays_saveable() {
        let mut ed = Editor::default();
        let a = add_to(
            &mut ed,
            Shape::Line {
                a: DVec2::ZERO,
                b: DVec2::X,
            },
        );
        let add = |shape| Command::AddObject {
            shape,
            layer: None,
            class: None,
            attrs: Attributes::default(),
        };
        let invalid = Err(CommandError::Invalid("numbers must be finite".into()));
        for shape in [
            Shape::Line {
                a: DVec2::new(f64::NAN, 0.0),
                b: DVec2::X,
            },
            Shape::Circle {
                center: DVec2::ZERO,
                radius: f64::INFINITY,
            },
            Shape::Plant {
                at: DVec2::ZERO,
                species: "x".into(),
                spread: f64::NAN,
                height: 1.0,
            },
            Shape::Text {
                at: DVec2::ZERO,
                text: "x".into(),
                height: f64::NAN,
            },
        ] {
            assert_eq!(ed.execute(&add(shape)), invalid);
        }
        assert_eq!(
            ed.execute(&Command::MoveObjects {
                ids: vec![a],
                delta: DVec2::new(f64::NAN, 0.0)
            }),
            invalid
        );
        let bad_attrs = Attributes {
            line_weight: Some(f64::NAN),
            ..Attributes::default()
        };
        assert_eq!(
            ed.execute(&Command::AddObject {
                shape: circle(),
                layer: None,
                class: None,
                attrs: bad_attrs.clone()
            }),
            invalid
        );
        assert_eq!(
            ed.execute(&Command::AddClass {
                name: "x".into(),
                attrs: bad_attrs.clone()
            }),
            invalid
        );
        assert_eq!(
            ed.execute(&Command::ModifyClass {
                id: NONE_CLASS,
                name: None,
                visible: None,
                attrs: Some(bad_attrs.clone())
            }),
            invalid
        );
        assert_eq!(
            ed.execute(&Command::ModifyObject {
                id: a,
                shape: None,
                layer: None,
                class: None,
                attrs: Some(bad_attrs)
            }),
            invalid
        );
        assert_eq!(
            ed.execute(&Command::AddLayer {
                name: "x".into(),
                elevation: f64::NAN,
                scale: None,
                kind: None
            }),
            invalid
        );
        assert_eq!(
            ed.execute(&Command::AddLayer {
                name: "x".into(),
                elevation: 0.0,
                scale: Some(f64::INFINITY),
                kind: None
            }),
            invalid
        );
        assert_eq!(
            ed.execute(&Command::ModifyLayer {
                id: FIRST_LAYER,
                name: None,
                visible: None,
                locked: None,
                elevation: Some(f64::NAN),
                scale: None
            }),
            invalid
        );
        assert_eq!(ed.doc.layers.len(), 1);
        assert_eq!(ed.doc.objects.len(), 1);
        assert!(ed.undo(), "only the first add is in the history");
        assert!(!ed.undo());
    }

    #[test]
    fn moving_out_of_range_is_rejected_and_rolled_back() {
        let mut ed = Editor::default();
        let a = add_to(
            &mut ed,
            Shape::Line {
                a: DVec2::splat(MAX_COORD),
                b: DVec2::splat(-MAX_COORD),
            },
        );
        let before = ed.doc.clone();
        let r = ed.execute(&Command::MoveObjects {
            ids: vec![a],
            delta: DVec2::splat(1.0),
        });
        assert_eq!(r, Err(CommandError::Invalid(OUT_OF_RANGE.into())));
        assert_eq!(ed.doc, before);
        let r = ed.execute(&Command::MoveObjects {
            ids: vec![a],
            delta: DVec2::splat(f64::MAX),
        });
        assert_eq!(r, Err(CommandError::Invalid(OUT_OF_RANGE.into())));
        assert_eq!(ed.doc, before);
        // Values at the limit are fine, and the file reopens.
        let json = serde_json::to_string(&ed.doc).unwrap();
        assert_eq!(Document::from_json(&json).unwrap(), ed.doc);
    }

    #[test]
    fn numbers_beyond_the_limit_and_bad_thickness_are_refused() {
        let mut ed = Editor::default();
        let add = |ed: &mut Editor, shape| {
            ed.execute(&Command::AddObject {
                shape,
                layer: None,
                class: None,
                attrs: Attributes::default(),
            })
        };
        let range = Err(CommandError::Invalid(OUT_OF_RANGE.into()));
        assert_eq!(
            add(
                &mut ed,
                Shape::Circle {
                    center: DVec2::new(1.1e9, 0.0),
                    radius: 1.0
                }
            ),
            range
        );
        assert_eq!(
            add(
                &mut ed,
                Shape::Circle {
                    center: DVec2::ZERO,
                    radius: 1e39
                }
            ),
            range
        );
        assert_eq!(
            add(
                &mut ed,
                Shape::Plant {
                    at: DVec2::ZERO,
                    species: "p".into(),
                    spread: 1.0,
                    height: 1e10
                }
            ),
            range
        );
        let slab = |thickness, elevation| Shape::Hardscape {
            boundary: crate::curve::corners(&[DVec2::ZERO, DVec2::X, DVec2::Y]),
            material: "m".into(),
            thickness,
            elevation,
        };
        assert_eq!(add(&mut ed, slab(Some(1e39), None)), range);
        assert_eq!(add(&mut ed, slab(None, Some(-1e10))), range);
        for t in [0.0, -5.0] {
            assert_eq!(
                add(&mut ed, slab(Some(t), None)),
                Err(CommandError::Invalid("thickness must be positive".into()))
            );
        }
        assert!(add(&mut ed, slab(Some(MAX_COORD), Some(MAX_COORD))).is_ok());
        assert!(add(&mut ed, slab(None, None)).is_ok());
        // Layers: the elevation is limited too.
        assert!(
            ed.execute(&Command::AddLayer {
                name: "x".into(),
                elevation: 1e10,
                scale: None,
                kind: None
            })
            .is_err()
        );
        assert!(
            ed.execute(&Command::AddLayer {
                name: "x".into(),
                elevation: -1e9,
                scale: None,
                kind: None
            })
            .is_ok()
        );
        // A loaded document is checked the same way.
        let mut doc = ed.doc.clone();
        if let Some(o) = doc.objects.values_mut().next() {
            o.shape = slab(Some(-1.0), None);
        }
        assert!(doc.validate().is_err());
        let mut doc = ed.doc.clone();
        doc.layers[0].elevation = 1e12;
        assert!(doc.validate().is_err());
    }

    #[test]
    fn arc_with_zero_sweep_is_rejected_and_full_circle_is_accepted() {
        let mut ed = Editor::default();
        let arc = |start, end| Command::AddObject {
            shape: Shape::Arc {
                center: DVec2::ZERO,
                radius: 1.0,
                start,
                end,
            },
            layer: None,
            class: None,
            attrs: Attributes::default(),
        };
        assert_eq!(
            ed.execute(&arc(1.0, 1.0)),
            Err(CommandError::Invalid("arc sweep must not be zero".into()))
        );
        ed.execute(&arc(0.0, std::f64::consts::TAU)).unwrap();
        ed.execute(&arc(0.0, -std::f64::consts::TAU)).unwrap();
        assert_eq!(ed.doc.objects.len(), 2);
    }

    #[test]
    fn set_data_merges_removes_and_undoes() {
        let mut ed = Editor::default();
        let id = add_to(&mut ed, circle());
        let set = |pairs: &[(&str, Value)]| {
            pairs
                .iter()
                .map(|(k, v)| (k.to_string(), v.clone()))
                .collect::<BTreeMap<_, _>>()
        };
        ed.execute(&Command::SetData {
            id,
            set: set(&[("a", Value::from(1)), ("b", Value::from("x"))]),
            remove: vec![],
        })
        .unwrap();
        ed.execute(&Command::SetData {
            id,
            set: set(&[("a", Value::from(2))]),
            remove: vec!["b".into(), "nope".into()],
        })
        .unwrap();
        assert_eq!(
            ed.doc.object(id).unwrap().data,
            set(&[("a", Value::from(2))])
        );
        ed.undo();
        assert_eq!(
            ed.doc.object(id).unwrap().data,
            set(&[("a", Value::from(1)), ("b", Value::from("x"))])
        );
        ed.undo();
        assert!(ed.doc.object(id).unwrap().data.is_empty());
        ed.redo();
        assert_eq!(ed.doc.object(id).unwrap().data.len(), 2);

        // A no-op is not recorded. Missing objects and locked layers are refused.
        let steps = ed.undo.len();
        ed.execute(&Command::SetData {
            id,
            set: BTreeMap::new(),
            remove: vec!["zzz".into()],
        })
        .unwrap();
        assert_eq!(ed.undo.len(), steps);
        assert_eq!(
            ed.execute(&Command::SetData {
                id: ObjectId::from_num(999),
                set: BTreeMap::new(),
                remove: vec![]
            }),
            Err(CommandError::NoObject(ObjectId::from_num(999)))
        );
        lock_layer(&mut ed, FIRST_LAYER, true);
        assert_eq!(
            ed.execute(&Command::SetData {
                id,
                set: set(&[("a", Value::from(3))]),
                remove: vec![]
            }),
            Err(CommandError::LayerLocked(FIRST_LAYER))
        );

        let c: Command =
            serde_json::from_str(r#"{"op":"set_data","id":"00000000-0000-0000-0000-000000000002","set":{"k":[1]},"remove":["z"]}"#)
                .unwrap();
        assert!(matches!(c, Command::SetData { .. }));
    }

    #[test]
    fn add_layer_can_make_a_sheet_layer() {
        let mut ed = Editor::default();
        let id = ed
            .execute(&Command::AddLayer {
                name: "Sheet".into(),
                elevation: 0.0,
                scale: None,
                kind: Some(LayerKind::Sheet),
            })
            .unwrap()
            .created[0];
        assert_eq!(ed.doc.layer(LayerId(id)).unwrap().kind, LayerKind::Sheet);
        assert_eq!(ed.doc.layer(FIRST_LAYER).unwrap().kind, LayerKind::Design);
        let json = serde_json::to_string(&ed.doc).unwrap();
        assert_eq!(Document::from_json(&json).unwrap(), ed.doc);
    }

    fn rounded_square() -> Shape {
        let arc = |x: f64, y: f64| Vertex::new(DVec2::new(x, y), VertexKind::Arc { radius: 10.0 });
        Shape::Hardscape {
            boundary: vec![
                arc(0.0, 0.0),
                arc(100.0, 0.0),
                arc(100.0, 100.0),
                arc(0.0, 100.0),
            ],
            material: "m".into(),
            thickness: None,
            elevation: None,
        }
    }

    #[test]
    fn set_vertex_changes_one_vertex_and_undoes() {
        let mut ed = Editor::default();
        let id = add_to(&mut ed, rounded_square());
        let before = ed.doc.clone();
        let set = |index, kind, p| Command::SetVertex { id, index, kind, p };
        ed.execute(&set(1, Some(VertexKind::Arc { radius: 25.0 }), None))
            .unwrap();
        ed.execute(&set(2, None, Some(DVec2::new(120.0, 110.0))))
            .unwrap();
        ed.execute(&set(
            3,
            Some(VertexKind::Bezier),
            Some(DVec2::new(-5.0, 99.0)),
        ))
        .unwrap();
        let vs = ed.doc.object(id).unwrap().shape.vertices().unwrap().clone();
        assert_eq!(
            vs[1],
            Vertex::new(DVec2::new(100.0, 0.0), VertexKind::Arc { radius: 25.0 })
        );
        assert_eq!(
            vs[2],
            Vertex::new(DVec2::new(120.0, 110.0), VertexKind::Arc { radius: 10.0 })
        );
        assert_eq!(
            vs[3],
            Vertex::new(DVec2::new(-5.0, 99.0), VertexKind::Bezier)
        );
        // Repeating a change is a no-op and is not recorded.
        assert_eq!(
            ed.execute(&set(1, Some(VertexKind::Arc { radius: 25.0 }), None))
                .unwrap()
                .created,
            Vec::<Uid>::new()
        );
        for _ in 0..3 {
            assert!(ed.undo());
        }
        assert_eq!(ed.doc, before);
    }

    #[test]
    fn set_vertex_errors_change_nothing() {
        let mut ed = Editor::default();
        let id = add_to(&mut ed, rounded_square());
        let circle_id = add_to(&mut ed, circle());
        let before = ed.doc.clone();
        let invalid = |m: &str| Err(CommandError::Invalid(m.into()));
        let set = |id, index, kind, p| Command::SetVertex { id, index, kind, p };
        assert_eq!(
            ed.execute(&set(id, 4, None, None)),
            invalid("vertex index 4 is out of range (0..4)")
        );
        assert_eq!(
            ed.execute(&set(circle_id, 0, None, None)),
            invalid("object has no vertices")
        );
        assert_eq!(
            ed.execute(&set(ObjectId::from_num(999), 0, None, None)),
            Err(CommandError::NoObject(ObjectId::from_num(999)))
        );
        for radius in [-1.0, f64::NAN, f64::INFINITY] {
            let kind = Some(VertexKind::Arc { radius });
            assert!(
                matches!(
                    ed.execute(&set(id, 0, kind, None)),
                    Err(CommandError::Invalid(_))
                ),
                "{radius}"
            );
        }
        assert_eq!(
            ed.execute(&set(id, 0, None, Some(DVec2::new(f64::NAN, 0.0)))),
            invalid(NOT_FINITE)
        );
        assert_eq!(ed.doc, before);
        // The same rules hold when a whole shape is added or modified.
        let bad = Shape::Polyline {
            points: vec![
                Vertex::corner(DVec2::ZERO),
                Vertex::new(DVec2::X, VertexKind::Arc { radius: -2.0 }),
            ],
            closed: false,
        };
        assert_eq!(
            ed.execute(&Command::AddObject {
                shape: bad,
                layer: None,
                class: None,
                attrs: Attributes::default()
            }),
            invalid("vertex radius must be zero or more")
        );
    }

    #[test]
    fn set_vertex_json_form() {
        let c: Command = serde_json::from_str(
            r#"{"op":"set_vertex","id":"00000000-0000-0000-0000-000000000002","index":1,"kind":{"kind":"arc","radius":30}}"#,
        )
        .unwrap();
        assert_eq!(
            c,
            Command::SetVertex {
                id: ObjectId::from_num(2),
                index: 1,
                kind: Some(VertexKind::Arc { radius: 30.0 }),
                p: None
            }
        );
        let c: Command =
            serde_json::from_str(r#"{"op":"set_vertex","id":"00000000-0000-0000-0000-000000000002","index":0,"p":[1,2]}"#).unwrap();
        assert_eq!(
            c,
            Command::SetVertex {
                id: ObjectId::from_num(2),
                index: 0,
                kind: None,
                p: Some(DVec2::new(1.0, 2.0))
            }
        );
    }
}

#[cfg(test)]
mod remote_tests {
    use super::*;

    #[test]
    fn apply_remote_logs_a_remote_change_set() {
        let mut ed = Editor::with_sequential_ids();
        let cmd: Command = serde_json::from_value(serde_json::json!({
            "op": "add_object", "shape": {"kind": "rect", "min": [0, 0], "max": [5, 5]}
        }))
        .unwrap();
        // The same document, edited elsewhere.
        let mut ed2 = Editor::new(ed.doc().clone());
        let id = ed2.execute(&cmd).unwrap().created[0];
        let other = ed2.doc().clone();
        let rev = ed.revision();
        assert_eq!(ed.apply_remote(ed.doc().clone()), None);
        let cs = ed.apply_remote(other.clone()).unwrap();
        assert_eq!(cs.origin, Origin::Remote);
        assert_eq!(cs.added.objects, vec![ObjectId(id)]);
        assert_ne!(ed.revision(), rev);
        assert_eq!(ed.changes_since(rev).changes.len(), 1);
        assert_eq!(ed.doc().objects.len(), 1);
        assert!(!ed.can_undo());
        let mut third = other.clone();
        third.objects.clear();
        let cs = ed.apply_remote(third).unwrap();
        assert_eq!(cs.removed.objects, vec![ObjectId(id)]);
        assert_eq!(Origin::parse("remote"), Some(Origin::Remote));
        assert_eq!(Origin::Remote.name(), "remote");
    }
}

#[cfg(test)]
mod arrange_tests {
    use super::*;

    fn rect(ed: &mut Editor, layer: Option<LayerId>) -> ObjectId {
        let cmd: Command = serde_json::from_value(serde_json::json!({
            "op": "add_object", "layer": layer,
            "shape": {"kind": "rect", "min": [0, 0], "max": [5, 5]}
        }))
        .unwrap();
        ObjectId(ed.execute(&cmd).unwrap().created[0])
    }

    fn order(ed: &Editor) -> Vec<ObjectId> {
        ed.doc().objects.keys().copied().collect()
    }

    fn arrange(ed: &mut Editor, ids: &[ObjectId], how: Arrange) {
        ed.execute(&Command::Arrange {
            ids: ids.to_vec(),
            how,
        })
        .unwrap();
    }

    #[test]
    fn arrange_moves_in_the_stacking_order_and_undoes() {
        let mut ed = Editor::with_sequential_ids();
        let ids: Vec<ObjectId> = (0..5).map(|_| rect(&mut ed, None)).collect();
        let start = order(&ed);
        arrange(&mut ed, &[ids[1]], Arrange::Front);
        assert_eq!(order(&ed), vec![ids[0], ids[2], ids[3], ids[4], ids[1]]);
        arrange(&mut ed, &[ids[3], ids[4]], Arrange::Back);
        assert_eq!(order(&ed), vec![ids[3], ids[4], ids[0], ids[2], ids[1]]);
        arrange(&mut ed, &[ids[3]], Arrange::Forward);
        assert_eq!(order(&ed), vec![ids[4], ids[3], ids[0], ids[2], ids[1]]);
        arrange(&mut ed, &[ids[2]], Arrange::Backward);
        assert_eq!(order(&ed), vec![ids[4], ids[3], ids[2], ids[0], ids[1]]);
        // The moved object is in the change set as changed, not added or removed.
        let rev = ed.revision();
        arrange(&mut ed, &[ids[0]], Arrange::Front);
        let cs = ed
            .changes_since(rev)
            .changes
            .last()
            .cloned()
            .cloned()
            .unwrap();
        assert_eq!(cs.changed.objects, vec![ids[0]]);
        assert!(cs.added.objects.is_empty() && cs.removed.objects.is_empty());
        // Undo and redo bring the order back, step by step.
        for _ in 0..5 {
            assert!(ed.undo());
        }
        assert_eq!(order(&ed), start);
        for _ in 0..5 {
            assert!(ed.redo());
        }
        assert_eq!(order(&ed), vec![ids[4], ids[3], ids[2], ids[1], ids[0]]);
        // An arrange that changes nothing makes no step.
        let depth = ed.undo_depth();
        arrange(&mut ed, &[ids[0]], Arrange::Front);
        assert_eq!(ed.undo_depth(), depth);
        assert!(matches!(
            ed.execute(&Command::Arrange {
                ids: vec![],
                how: Arrange::Front
            }),
            Err(CommandError::Invalid(_))
        ));
    }

    #[test]
    fn forward_and_backward_pass_only_objects_of_the_same_layer() {
        let mut ed = Editor::with_sequential_ids();
        ed.execute(&Command::AddLayer {
            name: "B".into(),
            elevation: 0.0,
            scale: None,
            kind: None,
        })
        .unwrap();
        let other = ed.doc().layers[1].id;
        let a = rect(&mut ed, None);
        let x = rect(&mut ed, Some(other));
        let b = rect(&mut ed, None);
        arrange(&mut ed, &[a], Arrange::Forward);
        assert_eq!(order(&ed), vec![x, b, a]);
        arrange(&mut ed, &[a], Arrange::Forward);
        assert_eq!(order(&ed), vec![x, b, a], "already on top of its layer");
        arrange(&mut ed, &[a], Arrange::Backward);
        assert_eq!(order(&ed), vec![x, a, b]);
    }

    #[test]
    fn layers_move_and_undo() {
        let mut ed = Editor::with_sequential_ids();
        for n in ["B", "C"] {
            ed.execute(&Command::AddLayer {
                name: n.into(),
                elevation: 0.0,
                scale: None,
                kind: None,
            })
            .unwrap();
        }
        let names = |ed: &Editor| -> Vec<String> {
            ed.doc().layers.iter().map(|l| l.name.clone()).collect()
        };
        let c = ed.doc().layers[2].id;
        ed.execute(&Command::MoveLayer { id: c, index: 0 }).unwrap();
        assert_eq!(names(&ed), vec!["C", "Layer 1", "B"]);
        ed.execute(&Command::MoveLayer { id: c, index: 99 })
            .unwrap();
        assert_eq!(names(&ed), vec!["Layer 1", "B", "C"]);
        assert!(ed.undo());
        assert_eq!(names(&ed), vec!["C", "Layer 1", "B"]);
        assert!(matches!(
            ed.execute(&Command::MoveLayer {
                id: LayerId::from_num(99),
                index: 0
            }),
            Err(CommandError::NoLayer(_))
        ));
    }

    #[test]
    fn a_command_and_the_history_are_one_undo_step() {
        use crate::history::HistoryData;
        let mut ed = Editor::new(Document::with_sequential_ids());
        let add = Command::AddObject {
            shape: Shape::Circle {
                center: DVec2::ZERO,
                radius: 5.0,
            },
            layer: None,
            class: None,
            attrs: Default::default(),
        };
        let history = HistoryData::new(serde_json::json!({"versions": []}));
        ed.execute_with_history(
            &add,
            Some(history.clone()),
            "import_update",
            Some(serde_json::json!({"x": 1})),
        )
        .unwrap();
        assert_eq!(ed.doc().objects.len(), 1);
        assert_eq!(ed.doc().history, Some(history.clone()));
        // Undo takes back the object and the history together; redo brings both.
        assert!(ed.undo());
        assert!(ed.doc().objects.is_empty() && ed.doc().history.is_none());
        assert!(ed.redo());
        assert_eq!(ed.doc().objects.len(), 1);
        assert_eq!(ed.doc().history, Some(history));
        // A failing command changes nothing, also not the history.
        let before = ed.doc().clone();
        let bad = Command::DeleteObjects {
            ids: vec![ObjectId::from_num(999)],
        };
        assert!(
            ed.execute_with_history(&bad, None, "import_update", None)
                .is_err()
        );
        assert_eq!(ed.doc(), &before);
    }
}
