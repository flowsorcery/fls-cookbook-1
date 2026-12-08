use std::{env, fs, path::PathBuf};

fn main() {
    let smc = PathBuf::from("../../../smc/ch05-traffic-light.smc");
    let smct = PathBuf::from("../../../smc/ch05-traffic-light.smct");
    println!("cargo:rerun-if-changed={}", smc.display());
    println!("cargo:rerun-if-changed={}", smct.display());
    println!("cargo:rerun-if-env-changed=FLS_API_KEY");
    let rust = fs::read_to_string(&smct).expect("read pre-compiled .smct");
    let out = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR set by Cargo")).join("machine.rs");
    fs::write(out, rust).expect("write generated machine.rs");
}
