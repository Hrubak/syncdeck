//! Picks the engine per job: SharePoint destinations go to the Graph engine, everything
//! else (local disks, UNC shares) to robocopy. The run manager only sees `SyncEngine`.

use std::sync::Arc;

use super::{EngineOutcome, EngineRequest, EventSink, SyncEngine};
use crate::model::{JobDraft, RunKind};

pub struct EngineRouter {
    pub default: Arc<dyn SyncEngine>,
    pub sharepoint: Arc<dyn SyncEngine>,
}

impl EngineRouter {
    pub fn pick(&self, job: &JobDraft) -> &dyn SyncEngine {
        if job.is_sharepoint() {
            self.sharepoint.as_ref()
        } else {
            self.default.as_ref()
        }
    }
}

impl SyncEngine for EngineRouter {
    fn name(&self) -> &'static str {
        "router"
    }
    fn command_line(&self, job: &JobDraft, kind: RunKind) -> String {
        self.pick(job).command_line(job, kind)
    }
    fn run(&self, req: &EngineRequest, sink: &mut dyn EventSink) -> EngineOutcome {
        self.pick(&req.job).run(req, sink)
    }
    fn reports_file_progress(&self, job: &JobDraft) -> bool {
        self.pick(job).reports_file_progress(job)
    }
}
