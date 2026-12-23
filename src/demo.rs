use std::time::{Duration, Instant};

use tokio::sync::{mpsc::UnboundedReceiver, watch};

use crate::{
    device::{input::Input, stream::DecoderThread},
    media::{
        hevc::{Assembler, Output, Packetizer, split_annex_b},
        rtp::RtpPacket,
    },
    session::Status,
};

pub fn play(
    clip: &[u8],
    decoder: &DecoderThread,
    mut inbox: UnboundedReceiver<Input>,
    closed: &watch::Receiver<bool>,
    status: impl Fn(Status),
) {
    let pictures = pictures(clip);
    if pictures.is_empty() {
        status(Status::Retrying("that file has no HEVC video in it".into()));
        return;
    }
    status(Status::Live);
    let mut packetizer = Packetizer::new(1);
    let mut assembler = Assembler::default();
    let mut due = Instant::now();
    for (number, picture) in pictures.iter().cycle().enumerate() {
        if *closed.borrow() {
            return;
        }
        for datagram in packetizer.packetize(picture, number as u32 * 1500) {
            let Some(packet) = RtpPacket::parse(&datagram) else { continue };
            if let Output::Picture(unit) = assembler.push(&packet) {
                decoder.push(unit);
            }
        }
        while let Ok(input) = inbox.try_recv() {
            tracing::info!("{input:?}");
        }
        due += Duration::from_micros(16_667);
        std::thread::sleep(due.saturating_duration_since(Instant::now()));
    }
}

fn pictures(clip: &[u8]) -> Vec<Vec<u8>> {
    let mut pictures: Vec<Vec<u8>> = Vec::new();
    let mut has_slice = true;
    for nal in split_annex_b(clip) {
        let slice = (nal[0] >> 1) & 0x3f <= 31;
        let begins = if slice { nal.get(2).is_some_and(|b| b & 0x80 != 0) } else { true };
        if begins && has_slice {
            pictures.push(Vec::new());
            has_slice = false;
        }
        has_slice |= slice;
        if let Some(picture) = pictures.last_mut() {
            picture.extend_from_slice(&[0, 0, 0, 1]);
            picture.extend_from_slice(nal);
        }
    }
    pictures
}
