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
        // `manifest_required`, not `optional`: if the manifest silently fails
        // to embed, the harnesses go back to dying in the loader with no test
        // ever running. Better to fail the build with the reason.
        embed_resource::compile_for_tests("tests.rc", embed_resource::NONE)
            .manifest_required()
            .expect("embed the Common Controls v6 manifest into the test binaries");
    }
}
