#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]
extern crate gpui_kit as gpui;
mod activity;
mod analysis;
mod analysis_cli;
mod artwork;
mod assets;
mod audio;
mod browser;
mod cache;
mod capture;
mod catalog;
mod collection;
mod cue;
mod diagnostics;
mod disclosure;
mod discovery;
mod folders;
mod level_meter;
mod levels;
mod library;
mod listening;
mod location;
#[cfg(test)]
mod media_bench;
mod musical_analysis;
pub use musical_analysis::observation as analysis_observation;
mod ordered_result;
mod overview;
mod panels;
mod places;
mod playback_indicator;
mod playback_reader;
mod player;
mod profile;
mod queue;
extern crate release_structure as release;
#[cfg(windows)]
mod pointer_capture;
mod row_icon_button;
mod settings;
mod shell;
mod signal;
mod spectral_history;
mod spectrum;
mod spectrum_worker;
mod stereo_field;
mod store;
mod system;
mod table;
mod theme;
mod timeline;
mod waveform_detail;
#[cfg(all(windows, feature = "qualification"))]
mod waveform_qualification;
mod waveform_source;

use gpui_kit::{component::TitleBar, prelude::*, *};
use shell::*;

const APP_NAME: &str = "Dekzer";
const APP_ID: &str = "Dekzer.Player";

fn main() {
    let mut args = std::env::args_os().skip(1);
    let mut source = args.next();
    if source.as_deref() == Some(std::ffi::OsStr::new("--analysis")) {
        if let Err(error) = analysis_cli::run(args) {
            eprintln!("{error:#}");
            std::process::exit(1);
        }
        return;
    }
    if source.as_deref() == Some(std::ffi::OsStr::new("--render-waveform-cases")) {
        #[cfg(all(windows, feature = "qualification"))]
        std::process::exit(waveform_qualification::run(args));
        #[cfg(not(all(windows, feature = "qualification")))]
        std::process::exit(2);
    }
    if source.as_deref() == Some(std::ffi::OsStr::new("--qualify-silent")) {
        if !cfg!(feature = "qualification") || std::env::var_os("DEKZER_PROFILE_DIR").is_none() {
            std::process::exit(2);
        }
        audio::qualify_silently();
        source = args.next();
    }
    if source.as_deref() == Some(std::ffi::OsStr::new("--artwork-inventory")) {
        match artwork::inspect(args)
            .and_then(|manifest| Ok(serde_json::to_string_pretty(&manifest)?))
        {
            Ok(json) => println!("{json}"),
            Err(error) => {
                eprintln!("{error:#}");
                std::process::exit(2);
            }
        }
        return;
    }
    if source.as_deref() == Some(std::ffi::OsStr::new("--artwork-pictures")) {
        match artwork::picture::inspect(args)
            .and_then(|report| Ok(serde_json::to_string_pretty(&report)?))
        {
            Ok(json) => println!("{json}"),
            Err(error) => {
                eprintln!("{error:#}");
                std::process::exit(2);
            }
        }
        return;
    }
    if source.as_deref() == Some(std::ffi::OsStr::new("--artwork-gallery")) {
        match artwork::gallery::inspect(args).and_then(|g| Ok(serde_json::to_string_pretty(&g)?)) {
            Ok(json) => println!("{json}"),
            Err(error) => {
                eprintln!("{error:#}");
                std::process::exit(2);
            }
        }
        return;
    }
    if source.as_deref() == Some(std::ffi::OsStr::new("--artwork-rendition")) {
        match artwork::delivery::inspect(args) {
            Ok(report) => println!("{report}"),
            Err(error) => {
                eprintln!("{error:#}");
                std::process::exit(2);
            }
        }
        return;
    }
    if source.as_deref() == Some(std::ffi::OsStr::new("--artwork-edit")) {
        if let Err(error) = artwork::edit(args) {
            eprintln!("{error:#}");
            std::process::exit(2);
        }
        return;
    }
    diagnostics::start();
    #[cfg(all(windows, feature = "qualification"))]
    {
        waveform_qualification::start_presentation_trace();
        waveform_qualification::arm_target_failure();
    }
    let arg = source
        .map(std::path::PathBuf::from)
        .and_then(|p| std::path::absolute(p).ok());
    gpui_kit::application()
        .with_assets(assets::Assets)
        .run(move |cx| {
            cx.set_app_identity(APP_ID, APP_NAME);
            gpui_kit::init(cx);
            musical_analysis::AnalysisHost::install(cx);
            #[cfg(windows)]
            cx.set_reduce_motion(system::reduce_motion());
            diagnostics::observe_waveform_surfaces(cx);
            diagnostics::watch_foreground(cx);
            theme::install(theme::Appearance::Dark, cx);
            shell::bind_keys(cx);
            disclosure::bind_keys(cx);
            artwork::identity::bind_keys(cx);
            location::bind_keys(cx);
            panels::queue::bind_keys(cx);
            panels::preparation::bind_keys(cx);
            panels::listening::bind_keys(cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                    None,
                    size(px(1240.), px(780.)),
                    cx,
                ))),
                window_min_size: Some(size(px(720.), px(460.))),
                app_id: Some(APP_ID.into()),
                ..TitleBar::window_options()
            };
            gpui_kit::open_window(options, cx, move |window, cx| {
                window.set_window_title(APP_NAME);
                #[cfg(all(windows, feature = "qualification"))]
                waveform_qualification::exercise_device_recreation(window, cx);
                cx.new(|cx| Shell::new(arg, window, cx))
            })
            .expect("Could not open Dekzer");
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit()
                }
            })
            .detach();
            cx.activate(true);
        });
}
