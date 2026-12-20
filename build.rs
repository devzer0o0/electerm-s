fn main() {
    println!("cargo:rerun-if-changed=src/authentication.m");
    cc::Build::new()
        .file("src/authentication.m")
        .flag("-fobjc-arc")
        .flag("-fblocks")
        .compile("authentication");
    println!("cargo:rustc-link-lib=framework=LocalAuthentication");
    println!("cargo:rustc-link-lib=framework=Foundation");
}
