use std::{env, fs, path::PathBuf};

/// Copy one committed, compiled chart into `OUT_DIR`, offline.
fn stage(out: &PathBuf, chart: &str, module: &str) {
    let smc = PathBuf::from(format!("../../../smc/{chart}.smc"));
    let smct = PathBuf::from(format!("../../../smc/{chart}.smct"));
    println!("cargo:rerun-if-changed={}", smc.display());
    println!("cargo:rerun-if-changed={}", smct.display());
    println!("cargo:rerun-if-env-changed=FLS_API_KEY");
    let rust = fs::read_to_string(&smct).expect("read pre-compiled .smct");
    fs::write(out.join(format!("{module}.rs")), rust).expect("write generated module");
}

fn main() {
    let out = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR set by Cargo"));
    // The supervisor, and the network machine Chapter 12 runs.
    stage(&out, "ch19-fullsystem", "machine");
    stage(&out, "ch12-network", "network");
}
