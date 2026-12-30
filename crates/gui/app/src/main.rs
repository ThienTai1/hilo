//! Standalone GUI application entry point (`hilo-app`).
//!
//! The `hilo` CLI is still the primary entry point (`hilo --gui` or bare
//! `hilo` once GUI is the default); this binary composes the same window for
//! launching from a bundle or desktop shortcut.

use std::process::ExitCode;

use hilo_core::app::App;

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> hilo_core::error::Result<()> {
    let app = App::bootstrap(None, None, None)?;
    let session = app.new_session()?;
    hilo_app::run(app, session)
}
