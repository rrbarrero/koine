//! Where the e2e suites find the dev stack. `make test-e2e` uses
//! `koine-dev` on port 18443; `scripts/koine-check` sets
//! `KOINE_E2E_PROJECT`, `KOINE_E2E_PORT` and `KOINE_E2E_SUBNET` for a stack
//! of its own, and the compose dev file reads the same variables.

use std::fmt::Write;

fn var(name: &str) -> Option<String> {
    println!("cargo:rerun-if-env-changed={name}");
    std::env::var(name).ok().filter(|v| !v.is_empty())
}

fn main() {
    let project = var("KOINE_E2E_PROJECT").unwrap_or_else(|| "koine-dev".into());
    assert!(
        project.len() <= 40
            && project.starts_with(|c: char| c.is_ascii_lowercase())
            && project
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-'),
        "KOINE_E2E_PROJECT must be lowercase letters, digits and dashes, starting with a letter"
    );
    let port: u16 = var("KOINE_E2E_PORT")
        .map(|p| p.parse().expect("KOINE_E2E_PORT must be a port number"))
        .unwrap_or(18443);
    let mut out = String::new();
    writeln!(out, "/// koined's API in the dev stack.").unwrap();
    writeln!(
        out,
        "#[allow(dead_code)] const API: &str = \"https://localhost:{port}\";"
    )
    .unwrap();
    writeln!(out, "/// The broker, through the stack's proxy.").unwrap();
    writeln!(
        out,
        "#[allow(dead_code)] const BROKER: &str = \"wss://localhost:{port}/mqtt\";"
    )
    .unwrap();
    writeln!(out, "/// The stack's port on this host.").unwrap();
    writeln!(out, "#[allow(dead_code)] const BROKER_PORT: u16 = {port};").unwrap();
    writeln!(out, "/// The compose project, which names its containers.").unwrap();
    writeln!(
        out,
        "#[allow(dead_code)] const PROJECT: &str = \"{project}\";"
    )
    .unwrap();
    writeln!(out, "/// Container of koined in the dev stack.").unwrap();
    writeln!(
        out,
        "#[allow(dead_code)] const KOINED_CONTAINER: &str = \"{project}-koined-1\";"
    )
    .unwrap();
    let dest = std::path::Path::new(&std::env::var("OUT_DIR").unwrap()).join("stack.rs");
    std::fs::write(dest, out).unwrap();
}
