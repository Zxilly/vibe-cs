//! The vector icons of the game's own HUD: weapons, equipment and the marks a
//! kill notice carries. They are read from the installed game and never shipped.

use std::collections::BTreeMap;

use crate::{Cs2AssetStore, Resource, Result, SourceAssetError, VpkArchive};

/// Package folders and the group each is published under.
const GROUPS: [(&str, &str); 2] = [
    ("panorama/images/icons/equipment/", "equipment"),
    ("panorama/images/hud/deathnotice/", "deathnotice"),
];
const EXTENSION: &str = ".vsvg_c";
/// A checksum and the number of image entries precede the document.
const HEADER_LENGTH: usize = 6;

impl Cs2AssetStore {
    /// Every HUD icon of the installed game as SVG text, keyed `group/name`.
    pub fn hud_icons(&self) -> Result<BTreeMap<String, String>> {
        let package = self.package().ok_or_else(|| {
            SourceAssetError::Cs2ContentNotFound(self.content_root().join("pak01_dir.vpk"))
        })?;
        read_hud_icons(package)
    }
}

fn read_hud_icons(package: &VpkArchive) -> Result<BTreeMap<String, String>> {
    let mut icons = BTreeMap::new();
    for entry in package.entries() {
        let path = entry.path();
        let Some((group, name)) = GROUPS.iter().find_map(|(folder, group)| {
            let name = path.strip_prefix(folder)?.strip_suffix(EXTENSION)?;
            Some((group, name))
        }) else {
            continue;
        };
        icons.insert(
            format!("{group}/{name}"),
            vector_document(&package.read(path)?)?,
        );
    }
    Ok(icons)
}

/// The SVG text of a compiled vector graphic.
fn vector_document(bytes: &[u8]) -> Result<String> {
    let data = Resource::parse(bytes)?.required(*b"DATA")?.data;
    let invalid = |message: &str| SourceAssetError::InvalidResource {
        offset: 0,
        message: message.to_owned(),
    };
    let Some((header, document)) = data.split_at_checked(HEADER_LENGTH) else {
        return Err(invalid("vector graphic is shorter than its header"));
    };
    if header[4..] != [0, 0] {
        return Err(invalid("vector graphic lists embedded images"));
    }
    String::from_utf8(document.to_vec()).map_err(|_| invalid("vector graphic is not UTF-8"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{TestEntry, TestLocation, write_vpk};

    const SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 2 1"/>"#;

    fn compiled(document: &[u8], images: u16) -> Vec<u8> {
        let mut data = 0_u32.to_le_bytes().to_vec();
        data.extend_from_slice(&images.to_le_bytes());
        data.extend_from_slice(document);
        // Header (size, versions, directory offset and count), one directory
        // entry, then the block.
        let size = u32::try_from(16 + 12 + data.len()).unwrap();
        let mut bytes = size.to_le_bytes().to_vec();
        bytes.extend_from_slice(&12_u16.to_le_bytes());
        bytes.extend_from_slice(&2_u16.to_le_bytes());
        bytes.extend_from_slice(&8_u32.to_le_bytes());
        bytes.extend_from_slice(&1_u32.to_le_bytes());
        bytes.extend_from_slice(b"DATA");
        bytes.extend_from_slice(&8_u32.to_le_bytes());
        bytes.extend_from_slice(&u32::try_from(data.len()).unwrap().to_le_bytes());
        bytes.extend_from_slice(&data);
        bytes
    }

    #[test]
    fn reads_both_icon_folders_and_nothing_else() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("pak01_dir.vpk");
        let icon = compiled(SVG.as_bytes(), 0);
        let entries = [
            "panorama/images/icons/equipment/knife_m9_bayonet.vsvg_c",
            "panorama/images/hud/deathnotice/icon_headshot.vsvg_c",
            "panorama/images/icons/ui/settings.vsvg_c",
        ]
        .map(|name| TestEntry::new(name, b"", &icon, TestLocation::External(0)));
        write_vpk(&path, &entries);

        let package = VpkArchive::open(&path).unwrap();
        let icons = read_hud_icons(&package).unwrap();
        // The game's archives are not kept open against its updater.
        assert_eq!(package.open_files(), 0);

        assert_eq!(
            icons.keys().map(String::as_str).collect::<Vec<_>>(),
            ["deathnotice/icon_headshot", "equipment/knife_m9_bayonet"]
        );
        assert_eq!(icons["equipment/knife_m9_bayonet"], SVG);
    }

    #[test]
    fn rejects_graphics_it_cannot_read() {
        assert!(vector_document(&compiled(SVG.as_bytes(), 1)).is_err());
        assert!(vector_document(&compiled(&[0xff, 0xfe], 0)).is_err());
    }
}
