/// UxPlay's stand-in for Bonjour, which `announce.rs` carries inside Mirr.
fn build_quiet_dnssd() {
    println!("cargo:rerun-if-changed=src/quiet_dnssd.rs");
    if std::env::var("CARGO_CFG_WINDOWS").is_err() {
        return;
    }
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("dnssd.dll");
    let mut rustc = std::process::Command::new(std::env::var("RUSTC").unwrap());
    rustc.args(["--edition", "2021", "--crate-type", "cdylib", "--crate-name", "dnssd"]);
    rustc.args(["--target", &std::env::var("TARGET").unwrap(), "-C", "opt-level=s", "-C", "panic=abort"]);
    // no C runtime and nothing to set up: it only needs kernel32
    for arg in ["-NODEFAULTLIB", "-NOENTRY", "-DEBUG:NONE"] {
        rustc.arg("-C").arg(format!("link-arg={arg}"));
    }
    let done = rustc.arg("-o").arg(&out).arg("src/quiet_dnssd.rs").status().expect("rustc didn't start");
    assert!(done.success(), "src/quiet_dnssd.rs didn't compile");
}

fn main() {
    build_quiet_dnssd();
    // The frontend is embedded into the binary at compile time by
    // generate_context!. Without these, cargo has no idea that editing
    // src/*.css|html|js should invalidate the crate, so a rebuild after a
    // pure-frontend change is a silent cache hit that ships the OLD UI —
    // which looks exactly like "my fix did nothing".
    println!("cargo:rerun-if-changed=../src");
    for f in ["index.html", "styles.css", "app.js"] {
        println!("cargo:rerun-if-changed=../src/{f}");
    }
    tauri_build::build()
}
