//! The icon and version that Windows shows. GPUI embeds the manifest.
use std::{env, error::Error, fs, path::Path};

fn main() -> Result<(), Box<dyn Error>> {
    println!("cargo:rerun-if-env-changed=SKYHAND_VERSION");
    println!("cargo:rerun-if-changed=../../packaging/windows/skyhand.ico");
    if env::var("CARGO_CFG_TARGET_OS")? != "windows" {
        return Ok(());
    }
    let version = env::var("SKYHAND_VERSION").or_else(|_| env::var("CARGO_PKG_VERSION"))?;
    let numbers = version
        .split('-')
        .next()
        .unwrap_or("0.0.0")
        .replace('.', ",");
    let root = env::var("CARGO_MANIFEST_DIR")?.replace('\\', "/");
    // Resource compilers quote macro values differently, so write them out.
    let resource = format!(
        r#"1 ICON "{root}/../../packaging/windows/skyhand.ico"
1 VERSIONINFO
FILEVERSION {numbers},0
PRODUCTVERSION {numbers},0
FILEOS 0x40004
FILETYPE 0x1
BEGIN
    BLOCK "StringFileInfo"
    BEGIN
        BLOCK "040904b0"
        BEGIN
            VALUE "CompanyName", "Nexttek"
            VALUE "FileDescription", "Skyhand"
            VALUE "ProductName", "Skyhand by Nexttek"
            VALUE "ProductVersion", "{version}"
            VALUE "FileVersion", "{version}"
            VALUE "LegalCopyright", "MIT License"
        END
    END
    BLOCK "VarFileInfo"
    BEGIN
        VALUE "Translation", 0x409, 1200
    END
END
"#
    );
    let path = Path::new(&env::var("OUT_DIR")?).join("skyhand.rc");
    fs::write(&path, resource)?;
    embed_resource::compile(&path, embed_resource::NONE).manifest_required()?;
    Ok(())
}
