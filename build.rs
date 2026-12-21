fn main() {
    #[cfg(windows)]
    {
        println!("cargo:rerun-if-changed=assets/better-files.rc");
        println!("cargo:rerun-if-changed=assets/better-files.ico");
        embed_resource::compile_for(
            "assets/better-files.rc",
            ["better-files"],
            embed_resource::NONE,
        )
        .manifest_required()
        .expect("compile Better Files window and taskbar icon");
    }
}
