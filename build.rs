use std::env;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=assets/app.rc");
    println!("cargo:rerun-if-changed=assets/icon.ico");

    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os != "windows" {
        return;
    }

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR not set"));
    let res_obj = out_dir.join("unitybp_res.o");

    let status = Command::new("windres")
        .args(["assets/app.rc", "-O", "coff", "-o"])
        .arg(&res_obj)
        .status();

    match status {
        Ok(st) if st.success() => {
            println!("cargo:rustc-link-arg={}", res_obj.display());
        }
        Ok(st) => {
            println!("cargo:warning=windres exited with {st}; exe icon skipped");
        }
        Err(e) => {
            println!("cargo:warning=windres not available ({e}); exe icon skipped");
        }
    }
}
