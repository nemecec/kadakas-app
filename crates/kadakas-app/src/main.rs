// The web build leaves out the native features (agent server, files, GIS, scripts); their code is then unused.
#![cfg_attr(target_arch = "wasm32", allow(dead_code, unused_imports))]
// A release build on Windows has no console window. (`kadakas`, the command line tool, keeps it.)
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod about;
#[cfg(not(target_arch = "wasm32"))]
mod agent;
mod agent_activity_ui;
mod agent_pointer;
#[cfg(not(target_arch = "wasm32"))]
mod agent_status;
mod agent_view;
mod agent_view_ui;
mod annot_ui;
mod app;
#[cfg(not(target_arch = "wasm32"))]
mod app_updates;
mod area_ui;
mod array_ui;
mod autosave;
#[cfg(not(target_arch = "wasm32"))]
mod autosave_fs;
mod autosave_ui;
#[cfg(not(target_arch = "wasm32"))]
mod bcf_dialog;
mod canvas;
mod canvas3d;
mod collab_ui;
mod compare_draw;
mod compare_ui;
#[cfg(not(target_arch = "wasm32"))]
mod crash_ui;
mod data_ui;
mod databar;
#[cfg(not(target_arch = "wasm32"))]
mod drawings_ui;
mod enum_names;
mod feedback_ui;
mod file_io;
#[cfg(not(target_arch = "wasm32"))]
mod gis_dialogs;
mod gis_ui;
mod grading_ui;
#[cfg(not(target_arch = "wasm32"))]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
mod handover;
mod icon_size;
mod icons;
#[cfg(not(target_arch = "wasm32"))]
mod io_dialog;
mod irrigation_ui;
mod issues_ui;
mod joint_ui;
mod keymap;
mod layout;
mod locale;
mod markup_ui;
mod open_gate;
mod panels;
mod paving_ui;
mod picture_ui;
mod plan_draw;
mod plan_worker;
mod plant_draw;
mod plant_sheet_ui;
mod plant_ui;
mod plugin_ui;
mod prefs;
mod prefs_ui;
mod present_ui;
mod privacy_ui;
mod profile_store;
mod profiles;
mod quick_search;
mod resource_ui;
mod rules_ui;
mod screenshot;
#[cfg(not(target_arch = "wasm32"))]
mod script_ui;
mod sheets_ui;
mod site_ui;
mod snap_ui;
mod solid_ui;
mod style_ui;
mod surface_draw;
mod surface_ui;
mod tess;
#[cfg(test)]
mod text_probe;
mod theme;
mod units_ui;
#[cfg(not(target_arch = "wasm32"))]
mod update_ui;
mod versions_ui;
mod view;
// The 3D view moved to a crate that the modeler shares (PLAT-11). The paths stay the same.
use kadakas_view3d::{gpu3d, view3d};

#[cfg(not(target_arch = "wasm32"))]
fn main() -> eframe::Result {
    let args: Vec<String> = std::env::args().collect();
    let env = std::env::var(kadakas_update::options::ENV_AGENT_PORT).ok();
    let port = agent::parse_agent_port(&args, env.as_deref());
    // Collaboration settings (`--collab-url`, `--collab-token`, `--allow-collab-url` and the
    // variables). Then the token variables leave the environment, so no child process (a Python
    // script, a converter) can read them. Only the options before `--` count.
    let collab_words = kadakas_update::options::pick(
        &args,
        &["--collab-url", "--collab-token", "--allow-collab-url"],
    );
    let collab =
        kadakas_ui_core::collab::CollabArgs::parse(&collab_words, &|k| std::env::var(k).ok());
    // The run id of the launcher goes the same way: read once, then out of the environment.
    app_updates::capture_env();
    // The panic hook and the native crash handler (PLAT-20), as early as the run id is known.
    crash_ui::install(&app_updates::launch_env);
    kadakas_sys::process::remove_secrets_from_env();
    let via_launcher = app_updates::launch_env(kadakas_update::handshake::ENV_VIA).is_some();
    // The folders for agents. A direct start (a terminal) uses the current folder when none is
    // named. A start through the launcher does not: its current folder is not the person's.
    // A folder that does not exist or is the root of a disk is dropped, with a line on stderr.
    let (allow_dirs, notes) = kadakas_update::options::check_dirs(agent::parse_allow_dirs(
        &args,
        std::env::var_os(kadakas_update::options::ENV_ALLOW_DIR).as_deref(),
        !via_launcher,
    ));
    if port.is_some() {
        for note in &notes {
            eprintln!("kadakas-app: {note}");
        }
    }
    // macOS: the inner bundle was started by something other than the launcher (Keep in Dock on
    // its icon, `open` on the bundle). Hand over to the launcher, which owns updates and `.kad`
    // files. If that fails, run alone as before.
    #[cfg(target_os = "macos")]
    if handover_to_launcher(&args, env.as_deref(), collab.token.as_deref(), via_launcher) {
        return Ok(());
    }
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1400.0, 900.0])
            .with_title("Kadakas")
            .with_icon(window_icon()),
        ..Default::default()
    };
    eframe::run_native(
        "Kadakas",
        options,
        Box::new(move |cc| {
            Ok(Box::new(app::KadakasApp::new(
                cc,
                port,
                allow_dirs.clone(),
                collab.clone(),
            )))
        }),
    )
}

/// macOS: asks the launcher to start the app with the same options (PLAT-32). Returns true when
/// the launcher took over. The plan is `handover::plan`; this function only starts `open`.
#[cfg(all(not(target_arch = "wasm32"), target_os = "macos"))]
fn handover_to_launcher(
    args: &[String],
    env_port: Option<&str>,
    token: Option<&str>,
    via_launcher: bool,
) -> bool {
    use kadakas_update::options;
    let env_allow = std::env::var_os(options::ENV_ALLOW_DIR);
    let plan = handover::plan(
        args,
        &agent::parse_open_files(args),
        handover::HandoverEnv {
            agent_port: env_port,
            allow_dir: env_allow.as_deref(),
        },
        token,
        std::env::current_dir().ok().as_deref(),
    );
    let Some(open_args) = handover::launcher_open_args(
        std::env::current_exe().ok().as_deref(),
        via_launcher,
        &plan.files,
        &plan.options,
    ) else {
        return false;
    };
    for note in &plan.notes {
        eprintln!("kadakas-app: {note}");
    }
    if !plan.options.is_empty() {
        eprintln!(
            "kadakas-app: handing over to the launcher with your options. A Kadakas app that runs already keeps its own options."
        );
    }
    let mut open = std::process::Command::new("/usr/bin/open");
    open.args(open_args)
        // The two variables went into the options with absolute folders. The launcher must not
        // read them again: it does not start in the folder of the person.
        .env_remove(options::ENV_AGENT_PORT)
        .env_remove(options::ENV_ALLOW_DIR);
    // The token goes in the environment of `open` only, never on a command line. This process
    // removed it from its own environment already.
    if let Some(token) = &plan.token {
        open.env(options::ENV_COLLAB_TOKEN, token);
    }
    open.status().is_ok_and(|s| s.success())
}

/// The window icon: our own 256 px icon (`packaging/icons`, made by `make_icons.py`), so the
/// window does not show the egui default. An icon that cannot be decoded gives an empty icon
/// (the system default), never a crash.
#[cfg(not(target_arch = "wasm32"))]
fn window_icon() -> egui::IconData {
    eframe::icon_data::from_png_bytes(include_bytes!("../../../packaging/icons/256x256.png"))
        .unwrap_or_default()
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod icon_tests {
    #[test]
    fn window_icon_is_ours() {
        let icon = super::window_icon();
        assert_eq!((icon.width, icon.height), (256, 256));
        assert_eq!(icon.rgba.len(), 256 * 256 * 4);
        // Not blank: the picture has opaque and see-through pixels.
        assert!(icon.rgba.chunks(4).any(|p| p[3] == 255));
        assert!(icon.rgba.chunks(4).any(|p| p[3] < 255));
    }
}

/// The web entry point. `index.html` has a canvas with the id `kadakas_canvas`.
/// eframe asks for WebGPU first and falls back to WebGL2.
#[cfg(target_arch = "wasm32")]
fn main() {
    use kadakas_l10n::tr;
    use wasm_bindgen::JsCast as _;

    wasm_bindgen_futures::spawn_local(async {
        let document = web_sys::window()
            .and_then(|w| w.document())
            .expect("no document");
        let canvas = document
            .get_element_by_id("kadakas_canvas")
            .and_then(|e| e.dyn_into::<web_sys::HtmlCanvasElement>().ok())
            .expect("index.html needs a canvas with the id kadakas_canvas");
        let result = eframe::WebRunner::new()
            .start(
                canvas,
                eframe::WebOptions::default(),
                Box::new(|cc| Ok(Box::new(app::KadakasApp::new_web(cc)))),
            )
            .await;
        if let Some(note) = document.get_element_by_id("loading_text") {
            match result {
                Ok(()) => note.remove(),
                Err(e) => {
                    note.set_inner_html(&tr!("main-could-not-start", error = format!("{e:?}")))
                }
            }
        }
    });
}
