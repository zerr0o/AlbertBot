//! Intègre l'icône à l'exécutable (ressource n° 1 : celle que gpui donne à ses fenêtres).
fn main() {
    println!("cargo:rerun-if-changed=assets/albertbot.rc");
    println!("cargo:rerun-if-changed=assets/albertbot.ico");
    embed_resource::compile("assets/albertbot.rc", embed_resource::NONE).manifest_optional().unwrap();
}
