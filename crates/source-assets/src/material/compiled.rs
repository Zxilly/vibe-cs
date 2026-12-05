//! Reading compiled resources from a map's packages: whole, or for a texture
//! only as far as its decoder asks.
use crate::{Result, SourceAssetError, VpkArchive, vtex::TextureBytes};

/// The compiled form of a source resource name such as a material or texture
/// path, from the first package that holds it. Pass the map package before the
/// game package.
pub(crate) fn read_compiled_resource(packages: &[&VpkArchive], name: &str) -> Result<Vec<u8>> {
    let (package, compiled, _) = find_compiled(packages, name)?;
    package.read(&compiled)
}

/// `decode` run on the compiled form of the texture `name`, which is read only
/// as far as it is decoded. Only a texture read whole is checked against the
/// package's CRC. One read in part that cannot be decoded is checked whole
/// after all, so that damage fails the build as a package fault rather than
/// leaving a hole that would be cached.
pub(crate) fn decode_compiled_texture<T>(
    packages: &[&VpkArchive],
    name: &str,
    decode: impl FnOnce(&mut CompiledTexture<'_>) -> Result<T>,
) -> Result<T> {
    let (package, path, total) = find_compiled(packages, name)?;
    let mut texture = CompiledTexture {
        package,
        path,
        total,
        bytes: Vec::new(),
    };
    match decode(&mut texture) {
        Err(error) if !error.is_package_fault() && texture.bytes.len() < total => {
            package.read(&texture.path)?;
            Err(error)
        }
        decoded => decoded,
    }
}

/// The first package that holds the compiled form of `name`, its entry path
/// and its size.
fn find_compiled<'a>(
    packages: &[&'a VpkArchive],
    name: &str,
) -> Result<(&'a VpkArchive, String, usize)> {
    let compiled = format!("{name}_c");
    for package in packages {
        if let Some(entry) = package.entry(&compiled)? {
            let total = usize::try_from(entry.total_size())
                .map_err(|_| SourceAssetError::ArithmeticOverflow("entry allocation"))?;
            return Ok((package, compiled, total));
        }
    }
    Err(SourceAssetError::EntryNotFound(compiled))
}

/// A compiled texture in a package, read from its start as a decoder asks.
pub(crate) struct CompiledTexture<'a> {
    package: &'a VpkArchive,
    path: String,
    total: usize,
    /// The start of the texture read so far.
    bytes: Vec<u8>,
}

/// Read at once: the header with its blocks, and with it often the whole of a
/// small texture.
const TEXTURE_HEAD: usize = 64 * 1024;

impl TextureBytes for &mut CompiledTexture<'_> {
    fn total(&self) -> usize {
        self.total
    }

    fn prefix(&mut self, length: usize) -> Result<&[u8]> {
        if length > self.bytes.len() {
            let end = length.max(TEXTURE_HEAD.min(self.total));
            // A texture used whole is read whole, and so checked against the
            // package's CRC.
            if end == self.total {
                self.bytes = self.package.read(&self.path)?;
            } else {
                let more = self.package.read_part(&self.path, self.bytes.len()..end)?;
                self.bytes.extend(more);
            }
        }
        Ok(&self.bytes)
    }
}
