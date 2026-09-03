fn main() {
    tauri_build::build();

    // `tauri_build` embeds a Windows application manifest, but attaches it
    // with `cargo:rustc-link-arg-bins` — so `devloop.exe` gets it and the test
    // harnesses do not. Those harnesses link the same library, dialog code
    // included, and `rfd` imports `TaskDialogIndirect`, which exists only in
    // Common Controls v6. Without a manifest the loader bound them to v5 and
    // the process died before reaching `main`: STATUS_ENTRYPOINT_NOT_FOUND,
    // exit code 0xc0000139, with every test compiled but none run.
    //
    // Embedding the same dependency for test targets fixes the harnesses and
    // leaves the app binary's own manifest untouched.
    #[cfg(windows)]
    {
        println!("cargo:rerun-if-changed=tests.rc");
        println!("cargo:rerun-if-changed=tests-manifest.xml");
        // Reported, never fatal. This affects test binaries only, and the
        // release build runs the same script: a failure here must not be able
        // to stop the installer being produced. It did not resolve the loader
        // abort on its own, so it is kept as a necessary-but-insufficient
        // part of the fix rather than treated as the cure.
        if let Err(e) =
            embed_resource::compile_for_tests("tests.rc", embed_resource::NONE).manifest_optional()
        {
            println!("cargo:warning=test manifest not embedded: {e:?}");
        }
    }
}
