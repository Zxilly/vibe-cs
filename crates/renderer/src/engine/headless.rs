use std::{
    fs::{self, File},
    io::{self, BufWriter, Write},
    path::Path,
    sync::mpsc,
    thread,
};

use super::NativeSceneEngine;

impl NativeSceneEngine {
    fn headless_packet(&mut self, width: u32, height: u32) -> Vec<u8> {
        let prev_sync = self.sync_cosmetic_loads;
        self.sync_cosmetic_loads = true;
        let packet = self.render_frame_packet(width, height, 0.016);
        self.sync_cosmetic_loads = prev_sync;
        packet
    }

    /// Renders a headless frame for the default viewport and writes it to a PNG file on disk.
    pub fn render_headless_png(&mut self, width: u32, height: u32, path: &Path) -> io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        write_png(path, &self.headless_packet(width, height))
    }

    /// Prepares and renders frames in order on the calling thread. Only completed RGBA
    /// packets cross threads. All numbered PNGs are finished before this returns.
    pub fn render_headless_png_sequence(
        &mut self,
        width: u32,
        height: u32,
        directory: &Path,
        frames: u32,
        mut prepare: impl FnMut(&mut Self, u32),
    ) -> io::Result<()> {
        let workers = thread::available_parallelism()
            .map_or(1, |n| n.get().saturating_sub(1).clamp(1, 8))
            .min(frames as usize);
        let packets = (0..frames).map(|index| {
            prepare(self, index);
            self.headless_packet(width, height)
        });
        write_sequence(directory, workers, packets)
    }
}

fn write_sequence(
    directory: &Path,
    workers: usize,
    packets: impl Iterator<Item = Vec<u8>>,
) -> io::Result<()> {
    fs::create_dir_all(directory)?;
    thread::scope(|scope| {
        let mut senders = Vec::with_capacity(workers);
        let mut writers = Vec::with_capacity(workers);
        for _ in 0..workers {
            // Rendezvous bounds memory to one packet per writer plus the rendering frame.
            let (tx, rx) = mpsc::sync_channel::<(usize, Vec<u8>)>(0);
            senders.push(tx);
            writers.push(thread::Builder::new().spawn_scoped(scope, move || {
                for (index, packet) in rx {
                    write_png(&directory.join(format!("{index:05}.png")), &packet)?;
                }
                io::Result::Ok(())
            })?);
        }
        for (sender, frame) in senders.iter().cycle().zip(packets.enumerate()) {
            if sender.send(frame).is_err() {
                break; // Join below returns the writer's original I/O error.
            }
        }
        drop(senders);
        for writer in writers {
            writer.join().expect("PNG writer panicked")?;
        }
        Ok(())
    })
}

fn write_png(path: &Path, packet: &[u8]) -> io::Result<()> {
    let width = u32::from_le_bytes(packet[..4].try_into().unwrap());
    let height = u32::from_le_bytes(packet[4..8].try_into().unwrap());
    let mut file = BufWriter::new(File::create(path)?);
    let mut encoder = png::Encoder::new(&mut file, width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().map_err(io::Error::other)?;
    writer
        .write_image_data(&packet[8..])
        .map_err(io::Error::other)?;
    writer.finish().map_err(io::Error::other)?;
    file.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packet(index: u8) -> Vec<u8> {
        let mut bytes = [2_u32.to_le_bytes(), 1_u32.to_le_bytes()].concat();
        bytes.extend_from_slice(&[index, 12, 34, 255, 56, 78, 90, index]);
        bytes
    }

    #[test]
    fn sequence_matches_single_frame_output_and_drains_before_return() {
        let dir = std::env::temp_dir().join(format!("vibe-png-sequence-{}", std::process::id()));
        write_sequence(&dir, 3, (0..11).map(packet)).unwrap();
        let reference = dir.join("single.png");
        for index in 0..11 {
            write_png(&reference, &packet(index)).unwrap();
            assert_eq!(
                fs::read(dir.join(format!("{index:05}.png"))).unwrap(),
                fs::read(&reference).unwrap()
            );
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn sequence_reports_writer_failure_and_stops_producing() {
        let dir = std::env::temp_dir().join(format!("vibe-png-error-{}", std::process::id()));
        let blocked = dir.join("00000.png");
        fs::create_dir_all(&blocked).unwrap();
        let expected = File::create(blocked).unwrap_err().kind();
        let mut frames = (0..11).map(packet);
        let error = write_sequence(&dir, 2, &mut frames).unwrap_err();
        assert_eq!(error.kind(), expected);
        assert_eq!(frames.next(), Some(packet(3)));
        fs::remove_dir_all(dir).unwrap();
    }
}
