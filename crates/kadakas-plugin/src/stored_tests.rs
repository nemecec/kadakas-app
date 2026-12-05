//! Tests of plug-ins that come from the store (not compiled, nothing run), and of answers that an
//! engine hands over too long. The second group uses an engine that answers with fixed bytes.

use std::sync::Arc;

use kadakas_plugin_abi::{Manifest, Modifiers, Permission, ToolEvent};
use serde_json::{Map, json};

use super::*;
use crate::runtime::LoadedModule;
use crate::{ToolCall, ToolDone};

const WASM_HEAD: &[u8] = b"\0asm\x01\0\0\0";

fn manifest() -> Manifest {
    Manifest::from_bytes(MANIFEST.as_bytes()).unwrap()
}

fn stored(wasm: &[u8], manifest: Manifest, limits: &Limits) -> Result<Plugin, PluginError> {
    Plugin::stored(
        Arc::new(WasmtimeRuntime::new()),
        wasm.to_vec(),
        manifest,
        limits,
    )
}

#[test]
fn a_stored_plugin_is_checked_but_nothing_runs_and_nothing_compiles() {
    let p = stored(WASM_HEAD, manifest(), &Limits::default()).unwrap();
    assert!(!p.is_active());
    assert_eq!(p.manifest().id, "test.mod");
    assert_eq!(p.hash(), trust::hash(WASM_HEAD));
    assert_eq!(p.size(), WASM_HEAD.len());
}

#[test]
fn a_stored_plugin_that_breaks_a_rule_is_refused_with_the_reason() {
    let small = Limits {
        max_module_bytes: 4,
        ..Limits::default()
    };
    let e = stored(WASM_HEAD, manifest(), &small).unwrap_err();
    assert_eq!(
        e,
        PluginError::Limit("the module has 8 bytes. The limit is 4".into())
    );
    let e = stored(b"GIF89a-not-wasm", manifest(), &Limits::default()).unwrap_err();
    assert!(
        matches!(&e, PluginError::Invalid(m) if m.contains("not a WebAssembly module")),
        "{e:?}"
    );
    let e = stored(b"\0asm\x01\0\0\0junk", manifest(), &Limits::default()).unwrap_err();
    assert!(matches!(e, PluginError::Invalid(_)), "{e:?}");
    let mut asks = manifest();
    asks.permissions = vec![Permission::Network];
    let e = stored(WASM_HEAD, asks, &Limits::default()).unwrap_err();
    assert!(
        matches!(&e, PluginError::Refused(m) if m.contains("'test.mod'") && m.contains("'network'")),
        "{e:?}"
    );
    let mut bad = manifest();
    bad.id = "Bad Id".into();
    let e = stored(WASM_HEAD, bad, &Limits::default()).unwrap_err();
    assert!(
        matches!(&e, PluginError::Invalid(m) if m.contains("'Bad Id'")),
        "{e:?}"
    );
}

/// An engine whose module answers with fixed bytes.
struct Fixed {
    manifest: &'static str,
    reset: Vec<u8>,
    tool: Vec<u8>,
}

struct FixedModule {
    manifest: &'static str,
    reset: Vec<u8>,
    tool: Vec<u8>,
}

impl PluginRuntime for Fixed {
    fn name(&self) -> &'static str {
        "fixed"
    }

    fn load(&self, _: &[u8], _: &Limits) -> Result<Box<dyn LoadedModule>, PluginError> {
        Ok(Box::new(FixedModule {
            manifest: self.manifest,
            reset: self.reset.clone(),
            tool: self.tool.clone(),
        }))
    }
}

impl LoadedModule for FixedModule {
    fn describe(&self) -> Result<Vec<u8>, PluginError> {
        Ok(self.manifest.as_bytes().to_vec())
    }
    fn reset(&self, _: &[u8]) -> Result<Vec<u8>, PluginError> {
        Ok(self.reset.clone())
    }
    fn tool(&self, _: &[u8], _: bool) -> Result<Vec<u8>, PluginError> {
        Ok(self.tool.clone())
    }
}

const BOTH_KINDS: &str = r#"{"id":"test.fixed","name":"Fixed","version":"1.0","abi_version":2,"kinds":["object","tool"],"object":{"shape_type":"point","params":[]},"tool":{}}"#;

fn fixed(reset: &[u8], tool: &[u8], limits: &Limits) -> Plugin {
    Plugin::load(
        &Fixed {
            manifest: BOTH_KINDS,
            reset: reset.to_vec(),
            tool: tool.to_vec(),
        },
        WASM_HEAD,
        limits,
    )
    .unwrap()
}

fn at_origin() -> Geometry {
    Geometry::Point {
        at: [0.0, 0.0],
        rotation: 0.0,
    }
}

fn tool_step(p: &Plugin) -> Result<crate::ToolStep, PluginError> {
    p.tool_step(
        &permit_for(p),
        &ToolCall {
            event: &ToolEvent::Click { at: [1.0, 2.0] },
            modifiers: Modifiers::default(),
            state: &json!(null),
        },
        &Map::new(),
    )
}

#[test]
fn the_fixed_engine_gives_good_answers_through_the_same_checks() {
    let p = fixed(
        ONE_CIRCLE.as_bytes(),
        br#"{"status":"ok","state":{"n":1},"hint":"one","result":{"type":"shapes","shapes":[{"kind":"circle","center":[0,0],"radius":5}]}}"#,
        &Limits::default(),
    );
    let shapes = p.reset(&permit_for(&p), &Map::new(), &at_origin()).unwrap();
    assert_eq!(shapes.len(), 1);
    let step = tool_step(&p).unwrap();
    assert_eq!(step.state, json!({"n": 1}));
    assert_eq!(step.hint, "one");
    assert!(matches!(step.done, Some(ToolDone::Shapes(s)) if s.len() == 1));
}

#[test]
fn an_answer_over_the_limit_is_refused_even_if_the_engine_let_it_through() {
    let limits = Limits {
        max_output_bytes: 100,
        ..Limits::default()
    };
    let long = vec![b' '; 101];
    let p = fixed(&long, &long, &limits);
    let e = p
        .reset(&permit_for(&p), &Map::new(), &at_origin())
        .unwrap_err();
    assert_eq!(
        e,
        PluginError::Limit("the answer has 101 bytes. The limit is 100".into())
    );
    let e = tool_step(&p).unwrap_err();
    assert_eq!(
        e,
        PluginError::Limit("the answer has 101 bytes. The limit is 100".into())
    );
}
