fn main() {
    #[cfg(windows)]
    winresource::WindowsResource::new()
        .set_icon("data/icons/application-rnote.ico")
        .compile()
        .expect("embedding the application icon failed");
    // ONNX Runtime links to it, but only the CPU is used and not every Windows has it.
    #[cfg(all(windows, target_env = "msvc"))]
    {
        println!("cargo::rustc-link-arg=/DELAYLOAD:DirectML.dll");
        println!("cargo::rustc-link-lib=delayimp");
    }
}
