//! Frozen workloads predate the mixer option. An empty list meant reference audio.
use retroflux_sdk::{Content, CoreError, Load};
use retroflux_test_host::workload::{self, Limits, Route};

pub(super) const OPTIONS: &[(&str, &str)] = &[("retroflux_nes_audio", "reference")];

pub fn load(rom: &[u8]) -> Load<'_> {
    Load::content(Content::Bytes(rom)).options(OPTIONS)
}

pub fn read(input: impl std::io::Read, limits: Limits) -> Result<Vec<Route>, CoreError> {
    let expected = OPTIONS
        .iter()
        .map(|(key, value)| format!("{key}={value}"))
        .collect::<Vec<_>>();
    let mut routes = workload::read_with_options(input, env!("CARGO_PKG_NAME"), limits, |route| {
        route.candidate_options.is_empty() || route.candidate_options == expected
    })?;
    // Reports must show the effective override even for legacy exports.
    for route in &mut routes {
        if route.candidate_options.is_empty() {
            route.candidate_options.clone_from(&expected);
        }
    }
    Ok(routes)
}
