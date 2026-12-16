//! Generates the application icon and compiles the resource script
//! (icon, manifest, settings dialog, version info) into the executable.

use std::path::PathBuf;

fn main() {
    let manifest_dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let assets = strip_verbatim(manifest_dir.join("../../assets").canonicalize().expect("assets dir"));
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());

    let ico_path = out.join("app.ico");
    std::fs::write(&ico_path, icon_art::ico(&[16, 20, 24, 32, 40, 48, 64, 96, 128], icon_art::Style::Color)).unwrap();

    let esc = |p: &std::path::Path| p.display().to_string().replace('\\', "\\\\");
    let rc = format!(
        "#include <windows.h>\n\
         1 ICON \"{ico}\"\n\
         CREATEPROCESS_MANIFEST_RESOURCE_ID RT_MANIFEST \"{manifest}\"\n\
         #include \"{dialog}\"\n\
         {version_info}",
        ico = esc(&ico_path),
        manifest = esc(&assets.join("app.manifest")),
        dialog = esc(&assets.join("settings.rc")),
        version_info = version_info(),
    );
    let rc_path = out.join("app.rc");
    std::fs::write(&rc_path, rc).unwrap();

    println!("cargo:rerun-if-changed={}", assets.join("app.manifest").display());
    println!("cargo:rerun-if-changed={}", assets.join("settings.rc").display());
    println!("cargo:rerun-if-changed=../icon-art/src/lib.rs");
    embed_resource::compile(&rc_path, embed_resource::NONE).manifest_required().unwrap();
}

/// A VERSIONINFO resource from the crate version, shown in the file's
/// Properties → Details.
fn version_info() -> String {
    let version = std::env::var("CARGO_PKG_VERSION").unwrap();
    let mut n = version.split(['.', '-']).map(|p| p.parse::<u16>().unwrap_or(0));
    let (a, b, c) = (n.next().unwrap_or(0), n.next().unwrap_or(0), n.next().unwrap_or(0));
    format!(
        "1 VERSIONINFO\n\
         FILEVERSION {a},{b},{c},0\n\
         PRODUCTVERSION {a},{b},{c},0\n\
         FILEOS VOS_NT_WINDOWS32\n\
         FILETYPE VFT_APP\n\
         BEGIN\n\
         BLOCK \"StringFileInfo\"\n\
         BEGIN\n\
         BLOCK \"040904b0\"\n\
         BEGIN\n\
         VALUE \"FileDescription\", \"Whippersnapper\"\n\
         VALUE \"FileVersion\", \"{version}\"\n\
         VALUE \"InternalName\", \"whippersnapper\"\n\
         VALUE \"LegalCopyright\", \"MIT License\"\n\
         VALUE \"OriginalFilename\", \"whippersnapper.exe\"\n\
         VALUE \"ProductName\", \"Whippersnapper\"\n\
         VALUE \"ProductVersion\", \"{version}\"\n\
         END\n\
         END\n\
         BLOCK \"VarFileInfo\"\n\
         BEGIN\n\
         VALUE \"Translation\", 0x409, 1200\n\
         END\n\
         END\n"
    )
}

/// rc.exe cannot handle `\\?\` verbatim paths, which `canonicalize` returns.
fn strip_verbatim(p: PathBuf) -> PathBuf {
    let s = p.display().to_string();
    PathBuf::from(s.strip_prefix(r"\\?\").unwrap_or(&s))
}
