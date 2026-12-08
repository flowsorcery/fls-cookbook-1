use std::{env, fs, path::PathBuf};

/// Copy one committed, compiled chart into `OUT_DIR`, offline.
fn stage(out: &PathBuf, chart: &str) {
    let smc = PathBuf::from(format!("../../../smc/{chart}.smc"));
    let smct = PathBuf::from(format!("../../../smc/{chart}.smct"));
    println!("cargo:rerun-if-changed={}", smc.display());
    println!("cargo:rerun-if-changed={}", smct.display());
    println!("cargo:rerun-if-env-changed=FLS_API_KEY");
    let rust = fs::read_to_string(&smct).expect("read pre-compiled .smct");
    let path = out.join(format!("{chart}.rs"));
    fs::write(path, rust).expect("write generated module");
}

fn main() {
    let out = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR set by Cargo"));
    // The calculator the boards run, and the two regions of Recipe 18.2.
    stage(&out, "calculator");
    stage(&out, "parallel");
}
