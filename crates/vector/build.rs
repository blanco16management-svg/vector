//! Icon and version details of Vector.exe, with the version from Cargo.toml.
fn main() {
    println!("cargo:rerun-if-changed=assets/app.rc");
    let (version, out) = (env!("CARGO_PKG_VERSION"), std::env::var("OUT_DIR").unwrap());
    let header = format!("#define VERSION_NUMBERS {},0\n#define VERSION_TEXT \"{version}\"\n", version.replace('.', ","));
    std::fs::write(std::path::Path::new(&out).join("version.h"), header).unwrap();
    embed_resource::compile("assets/app.rc", embed_resource::ParamsIncludeDirs([out])).manifest_optional().unwrap();
}
