//! The core's switches (from recomp_kit's `config`): this program reads them as `BW_<NAME>`
//! environment variables, as all of its switches (`BW_COUNT=<file>`, `BW_NO_MMX=1`,
//! `BW_FLAGS_ALL=1`, `BW_NO_INLINE=1`, `BW_DUMP=<hex>` ...), or as command-line options
//! `--name=value` (`--name` alone for 1).

use std::sync::atomic::{AtomicBool, Ordering};

/// The command-line option of a switch: `arg_name("TRACE_API")` = "--trace-api".
pub fn arg_name(name: &str) -> String {
    format!("--{}", name.to_ascii_lowercase().replace('_', "-"))
}

/// A switch's value: the environment variable `BW_<name>`, else the command-line option
/// `--name=value` (or `--name` alone for "1").
pub fn env(name: &str) -> Option<String> {
    if let Ok(v) = std::env::var(format!("BW_{name}")) {
        return Some(v);
    }
    arg(name)
}

/// A command-line option's value: `--name=value` (or `--name` alone for "1"). For whatever is
/// new: no environment variables any more.
pub fn arg(name: &str) -> Option<String> {
    let want = arg_name(name);
    std::env::args().skip(1).find_map(|a| match a.split_once('=') {
        Some((k, v)) if k == want => Some(v.to_string()),
        None if a == want => Some("1".to_string()),
        _ => None,
    })
}

/// The first command-line argument that is not an option (`--...`).
pub fn positional() -> Option<String> {
    std::env::args().skip(1).find(|a| !a.starts_with("--"))
}

/// Is the switch set to something other than "" and "0"?
pub fn env_on(name: &str) -> bool {
    env(name).is_some_and(|v| !v.is_empty() && v != "0")
}

static CPUID_MMX: AtomicBool = AtomicBool::new(true);

/// Whether CPUID reports MMX (edx bit 23). On by default: all of MMX is lifted (`lift/mmx.rs`),
/// and binkw32 and QMixer take their faster MMX paths. Off only to measure the difference.
pub fn set_cpuid_mmx(on: bool) {
    CPUID_MMX.store(on, Ordering::Relaxed);
}

/// Does CPUID report MMX? `BW_NO_MMX=1` turns it off for an A/B measurement.
pub fn cpuid_mmx() -> bool {
    CPUID_MMX.load(Ordering::Relaxed) && env("NO_MMX").is_none()
}
