//! Browser execution transport. View state, worker protocol and job staleness
//! are decided by callers, not by this layer.
#[cfg(target_arch = "wasm32")]
mod worker;

#[cfg(target_arch = "wasm32")]
pub(crate) use worker::WorkerEndpoint;

#[derive(Clone, Copy)]
pub(crate) enum WorkerProgram {
    Structure,
    Trajectory,
    Symmetry,
    #[cfg(feature = "charge-density")]
    Density,
}

impl WorkerProgram {
    fn url(self) -> &'static str {
        match self {
            Self::Structure => "./xyz-worker.js",
            Self::Trajectory => "./trajectory-worker.js",
            Self::Symmetry => "./symmetry-worker.js",
            #[cfg(feature = "charge-density")]
            Self::Density => "./density-worker.js",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::WorkerProgram;

    #[test]
    fn all_programs_use_build_shipped_module_urls() {
        let build = include_str!("../../build.sh");
        for program in [
            WorkerProgram::Structure,
            WorkerProgram::Trajectory,
            WorkerProgram::Symmetry,
            #[cfg(feature = "charge-density")]
            WorkerProgram::Density,
        ] {
            let file = program.url().strip_prefix("./").unwrap();
            assert!(build.contains(&format!("web/{file}")));
        }
    }
}
