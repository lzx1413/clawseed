fn main() {
    println!("cargo:rerun-if-changed=clawseed.rc");
    println!("cargo:rerun-if-changed=../../assets/clawseed.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        embed_resource::compile("clawseed.rc", embed_resource::NONE)
            .manifest_optional()
            .expect("failed to embed Windows icon resource");
    }
}
