fn main() {
    println!("cargo:rerun-if-changed=../../docs/lazer2stable.ico");
    #[cfg(windows)]
    {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("../../docs/lazer2stable.ico");
        if let Err(err) = res.compile() {
            panic!("Failed to compile Windows icon resource: {err}");
        }
    }
}
