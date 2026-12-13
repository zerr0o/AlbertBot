//! Intègre l'icône à l'exécutable (ressource n° 1 : celle que gpui donne à ses fenêtres).
fn main() {
    println!("cargo:rerun-if-changed=assets/albertbot.rc");
    println!("cargo:rerun-if-changed=assets/albertbot.ico");
    embed_resource::compile("assets/albertbot.rc", embed_resource::NONE).manifest_optional().unwrap();
    // Un seul exe CPU/GPU : CUDA chargé à la demande, voir src/cuda.rs.
    if std::env::var_os("CARGO_FEATURE_CUDA").is_some() && std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        // Seule dépendance NVIDIA dynamique du build Windows x64 (cudart statique).
        println!("cargo:rustc-link-arg=/DELAYLOAD:cublas64_13.dll");
        println!("cargo:rustc-link-arg=delayimp.lib");
    }
}
