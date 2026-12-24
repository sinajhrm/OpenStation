//! Runs of Python extensions in the window (M8-4a2-1): `ext.run` and
//! `ext.reload` start and wait for extension processes, so the window never
//! runs them on its own thread. The engine plans them here (its refusals
//! first), a background task with progress and Cancel in the status bar
//! drives the extension, and what the extension asks of the station is
//! answered on the window's thread every frame, on the live station
//! ([`crate::ext::host::Bridge`]).
//!
//! The command's parts run here and not through the engine's `run`, so its
//! log lines are written here (`api::log_call` when it starts,
//! `api::log_failure` when it is refused or fails at its end, each once).
//! The task is named after the command alone, never after the line typed.

use super::OpenStationApp;
use crate::api::{self, ApiError, Call, Outcome};
use crate::i18n::{WorkText as W, fill, tw};

impl OpenStationApp {
    /// `ext.run` or `ext.reload` in the window: refused at once as the
    /// engine refuses it, else started in the background (`None`: the
    /// Command line shows it when it ends).
    pub(super) fn ext_call_in_window(&mut self, call: &Call) -> Result<Option<Outcome>, ApiError> {
        api::log_call(call);
        let job = match api::ext_plan(&mut self.automation, &self.settings, call) {
            Ok(j) => j,
            Err(e) => {
                api::log_failure(call, &e);
                return Err(e);
            }
        };
        let name = api::find(&call.name).map_or("ext.run", |s| s.name);
        let label = fill(tw(W::ExtRunTask), &[name]);
        let call = call.clone();
        // The commands queued after it wait for it: a script's next line may
        // use what the extension made.
        self.spawn_task(label, true, move |progress| {
            let result = job.run(&progress);
            Box::new(move |app: &mut OpenStationApp| app.ext_call_done(&call, &result))
        });
        Ok(None)
    }

    /// A run of an extension in the background ended.
    fn ext_call_done(&mut self, call: &Call, result: &Result<Outcome, ApiError>) {
        if let Err(e) = result {
            api::log_failure(call, e);
            self.console_failed();
        }
        self.after_call(call, result);
    }

    /// Answer what running extensions ask of the station (each frame while
    /// a task runs), and let the views follow what they changed.
    pub(super) fn serve_ext_bridge(&mut self) {
        let Some(host) = self.automation.ext.clone() else {
            return;
        };
        let served = host.bridge().serve(&mut self.automation);
        if served.edits
            && let Some(cell) = self.automation.state.cell.as_ref()
        {
            self.cell_ui.after_edit(&cell.build);
        }
    }
}
