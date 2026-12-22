use std::path::PathBuf;

fn numeric_version(version: &str) -> String {
    let mut parts: Vec<u32> = version
        .split('.')
        .map(|part| {
            let digits: String = part.chars().take_while(char::is_ascii_digit).collect();
            digits.parse::<u32>().unwrap_or(0)
        })
        .collect();
    parts.truncate(4);
    while parts.len() < 4 {
        parts.push(0);
    }
    parts
        .into_iter()
        .map(|part| part.to_string())
        .collect::<Vec<_>>()
        .join(",")
}

fn main() {
    println!("cargo:rerun-if-changed=../../assets/clawseed.ico");
    println!("cargo:rerun-if-env-changed=CARGO_PKG_VERSION");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let manifest_dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let icon_path = manifest_dir
        .join("../../assets/clawseed.ico")
        .canonicalize()
        .expect("ClawSeed Windows icon not found");
    let icon_rc_path = icon_path.to_string_lossy().replace('\\', "\\\\");
    let version = std::env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.0.0".into());
    let version4 = numeric_version(&version);
    let rc = format!(
        r#"1 ICON "{icon_rc_path}"

1 VERSIONINFO
FILEVERSION {version4}
PRODUCTVERSION {version4}
FILEOS 0x40004
FILETYPE 0x1
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904B0"
    BEGIN
      VALUE "CompanyName", "ClawSeed"
      VALUE "FileDescription", "ClawSeed ACP Agent"
      VALUE "FileVersion", "{version}"
      VALUE "InternalName", "clawseed"
      VALUE "OriginalFilename", "clawseed.exe"
      VALUE "ProductName", "ClawSeed"
      VALUE "ProductVersion", "{version}"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x409, 1200
  END
END
"#
    );

    let out_dir = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let rc_path = out_dir.join("clawseed.rc");
    std::fs::write(&rc_path, rc).expect("failed to write generated Windows resource");
    embed_resource::compile(&rc_path, embed_resource::NONE)
        .manifest_optional()
        .expect("failed to embed Windows icon resource");
}

