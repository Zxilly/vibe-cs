use super::{Encoded, Result};
use serde_json::{Value, json};
use std::{fs, path::Path};

const TARGET_BYTES: usize = 512 * 1024;

// Keep every image independently decodable. An image larger than the target
// gets its own request, and offsets are byte offsets within that request.
pub(super) fn pack(output: &Path, files: Vec<Encoded>) -> Result<Value> {
    fs::create_dir_all(output)?;
    let mut views = Vec::with_capacity(files.len());
    let mut files = files.into_iter().peekable();
    let mut bytes = Vec::with_capacity(TARGET_BYTES);
    let mut packs = 0;
    let mut total = 0;
    while let Some(first) = files.next() {
        let start = views.len();
        bytes.clear();
        let mut append = |file: Encoded| {
            views.push(json!({
                "texture": file.id,
                "offset": bytes.len(),
                "length": file.data.len(),
                "width": file.width,
                "height": file.height,
                "mimeType": if file.webp { "image/webp" } else { "image/png" },
            }));
            bytes.extend_from_slice(&file.data);
            bytes.len()
        };
        let mut size = append(first);
        while let Some(file) = files.next_if(|next| size + next.data.len() <= TARGET_BYTES) {
            size = append(file);
        }
        let uri = format!("hd-{:08x}.glbuf", crc32fast::hash(&bytes));
        let path = output.join(&uri);
        if path.try_exists()? {
            if fs::read(&path)? != bytes {
                return Err(format!("HD texture pack name collision at {}", path.display()).into());
            }
        } else {
            fs::write(path, &bytes)?;
        }
        for view in &mut views[start..] {
            view["uri"] = json!(uri);
        }
        packs += 1;
        total += size;
    }
    println!(
        "{} HD textures in {packs} packs, {total} bytes",
        views.len()
    );
    Ok(Value::Array(views))
}

#[cfg(test)]
mod tests {
    use super::super::{Kind, Quality};
    use super::*;
    use vibe_cs_source_assets::{Encoding, NativeMip, NativeTexture};

    #[test]
    fn only_upgrade_shipped_mips() {
        let mut texture = NativeTexture {
            encoding: Encoding::Rgba8,
            linear: false,
            mips: [2048, 1024, 512, 256, 128]
                .map(|height| NativeMip {
                    width: height / 2,
                    height,
                    data: Vec::new(),
                })
                .into(),
        };
        for (kind, base, hd) in [
            (Kind::Color, 256, 1024),
            (Kind::Normal, 128, 512),
            (Kind::Channel(3), 128, 512),
        ] {
            assert_eq!(
                Quality::Base.mip(&texture, kind).unwrap().unwrap().height,
                base
            );
            assert_eq!(Quality::Hd.mip(&texture, kind).unwrap().unwrap().height, hd);
        }
        texture.mips.truncate(1);
        assert!(
            Quality::Hd
                .mip(&texture, Kind::Channel(0))
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn packs_preserve_texture_ids_and_do_not_split_images() {
        let temp = tempfile::tempdir().unwrap();
        let images = || {
            vec![
                Encoded {
                    id: 0,
                    width: 512,
                    height: 512,
                    webp: true,
                    data: vec![1; TARGET_BYTES - 2],
                },
                Encoded {
                    id: 2,
                    width: 128,
                    height: 256,
                    webp: false,
                    data: vec![2; 2],
                },
                Encoded {
                    id: 3,
                    width: 1024,
                    height: 1024,
                    webp: true,
                    data: vec![3; TARGET_BYTES + 1],
                },
            ]
        };
        let views = pack(temp.path(), images()).unwrap();
        assert_eq!(views[0]["uri"], views[1]["uri"]);
        assert_ne!(views[2]["uri"], views[1]["uri"]);
        assert_eq!(views, pack(temp.path(), images()).unwrap());
        for (index, image) in images().iter().enumerate() {
            let view = &views[index];
            assert_eq!(view["texture"], image.id);
            assert_eq!(view["length"], image.data.len());
            let bytes = fs::read(temp.path().join(view["uri"].as_str().unwrap())).unwrap();
            let start = usize::try_from(view["offset"].as_u64().unwrap()).unwrap();
            assert_eq!(&bytes[start..start + image.data.len()], &image.data);
        }
    }
}
