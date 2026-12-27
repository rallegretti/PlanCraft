//! `cargo xtask ci`: every quality gate, run on this machine (there is no cloud CI).
//!
//! Formatting, clippy with warnings denied (including the never-crash lints), the whole test
//! suite, the scheduler speed gate in release mode, and `cargo deny` (licences, advisories,
//! banned crates, sources).
//!
//! The steps run one at a time, and the test suite runs with bounded parallelism
//! ([`TEST_THREADS`]): the checks exist to catch defects, not to pin every core for minutes on
//! end. `cargo` still compiles in parallel (that is its own `-j` default, sensible for a build);
//! a machine that throttles or trips under the default load can set `PLANCRAFT_CI_JOBS` to
//! lower the compiler jobs too, and `PLANCRAFT_CI_TEST_THREADS` to change the test threads.

use std::process::Command;

use anyhow::{Result, bail};

use crate::util::{self, run, step};

/// Threads each test binary runs on: half the cores, at least 4, at most 8. The workspace's test
/// binaries also run in parallel with each other, so the total stays well under "every core,
/// every test, at once".
fn test_threads() -> usize {
    std::env::var("PLANCRAFT_CI_TEST_THREADS").ok().and_then(|v| v.parse::<usize>().ok()).unwrap_or_else(|| (num_cpus() / 2).clamp(4, 8))
}

/// Cores the machine reports (1 when it cannot be told).
fn num_cpus() -> usize {
    std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1)
}

pub fn ci() -> Result<()> {
    let root = util::root();
    let threads = test_threads();
    let jobs = std::env::var("PLANCRAFT_CI_JOBS").ok().filter(|v| !v.trim().is_empty()).map(|v| format!("-j{}", v.trim()));
    let cargo = || {
        let mut c = Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()));
        c.current_dir(&root);
        c
    };
    // A cargo command that compiles: `-j` goes after the subcommand (`cargo test -j4`), and only
    // to the commands that build (`cargo fmt` and `cargo deny` refuse it).
    let building = |sub: &str| {
        let mut c = cargo();
        c.arg(sub);
        if let Some(j) = &jobs {
            c.arg(j);
        }
        c
    };
    step("format (cargo fmt --check)");
    run(cargo().args(["fmt", "--all", "--", "--check"]))?;
    step("clippy, warnings denied");
    run(building("clippy").args(["--workspace", "--all-targets", "--locked", "--", "-D", "warnings"]))?;
    step(format!("tests (bounded: {threads} threads per test binary)"));
    run(building("test").args(["--workspace", "--locked", "--", "--test-threads", &threads.to_string()]))?;
    step("scheduler speed gate (release)");
    run(building("test").args(["--release", "--locked", "-p", "plancraft-core", "--test", "speed", "--", "--test-threads", "1"]))?;
    step("cargo deny");
    if Command::new("cargo-deny").arg("--version").output().is_err() {
        bail!("cargo-deny is not installed; install it with: cargo install --locked cargo-deny");
    }
    run(cargo().args(["deny", "--locked", "check"]))?;
    eprintln!("\nAll checks passed.");
    Ok(())
}
