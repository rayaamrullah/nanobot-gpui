fn main() {
    println!("cargo:rerun-if-changed=assets/nanobot.ico");
    embed_resource::compile("assets/nanobot.rc", embed_resource::NONE).manifest_optional().unwrap();
}
