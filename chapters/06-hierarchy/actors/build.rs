use std::{env, fs, path::PathBuf};

fn main() {
    let out = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR set by Cargo"));
    for (chart, module) in [("ch06-modes", "modes"), ("ch06-countdown", "countdown")] {
        let smc = PathBuf::from(format!("../../../smc/{chart}.smc"));
        let smct = PathBuf::from(format!("../../../smc/{chart}.smct"));
        println!("cargo:rerun-if-changed={}", smc.display());
        println!("cargo:rerun-if-changed={}", smct.display());
        let rust = fs::read_to_string(&smct).expect("read pre-compiled .smct");
        let path = out.join(format!("{module}.rs"));
        fs::write(path, rust).expect("write generated module");
    }
    println!("cargo:rerun-if-env-changed=FLS_API_KEY");
}
