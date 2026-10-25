fn main() {
    slint_build::compile_with_config(
        "ui/launcher.slint",
        slint_build::CompilerConfiguration::new().with_style("fluent".into()),
    )
    .expect("failed to compile Slint UI");
    let rc = write_resources().expect("failed to write resources");
    embed_resource::compile(&rc, embed_resource::NONE)
        .manifest_required()
        .expect("failed to embed resources");
    println!("cargo:rerun-if-changed=res");
}

/// The icon, the manifest and a VERSIONINFO block (shown in the exe's Properties, Task
/// Manager and SmartScreen), all stamped with the version from Cargo.toml.
fn write_resources() -> std::io::Result<std::path::PathBuf> {
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let res = std::path::PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("res");
    let version = std::env::var("CARGO_PKG_VERSION").unwrap();
    let mut parts: Vec<u16> = version.split(['-', '+']).next().unwrap_or("0").split('.').map(|p| p.parse().unwrap_or(0)).collect();
    parts.resize(4, 0);
    let (dotted, commas) = (
        parts.iter().map(u16::to_string).collect::<Vec<_>>().join("."),
        parts.iter().map(u16::to_string).collect::<Vec<_>>().join(","),
    );

    let manifest = std::fs::read_to_string(res.join("app.manifest"))?
        .replace(r#"name="Smowauncher" version="0.0.0.0""#, &format!(r#"name="Smowauncher" version="{dotted}""#));
    std::fs::write(out.join("app.manifest"), manifest)?;

    // rc.exe reads backslashes in strings as escapes; forward slashes work as path separators.
    let icon = res.join("app.ico").to_string_lossy().replace('\\', "/");
    let manifest = out.join("app.manifest").to_string_lossy().replace('\\', "/");
    let rc = format!(
        r#"#define RT_MANIFEST 24
1 ICON "{icon}"
1 RT_MANIFEST "{manifest}"

1 VERSIONINFO
FILEVERSION {commas}
PRODUCTVERSION {commas}
FILEOS 0x40004
FILETYPE 0x1
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904B0"
    BEGIN
      VALUE "FileDescription", "Smowauncher"
      VALUE "FileVersion", "{version}"
      VALUE "InternalName", "smowauncher"
      VALUE "OriginalFilename", "smowauncher.exe"
      VALUE "ProductName", "Smowauncher"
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
    let path = out.join("app.rc");
    std::fs::write(&path, rc)?;
    Ok(path)
}
