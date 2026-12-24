fn main() {
    // libglvnd dispatches these to whichever GPU driver is installed.
    println!("cargo:rustc-link-lib=EGL");
    println!("cargo:rustc-link-lib=OpenGL");
}
