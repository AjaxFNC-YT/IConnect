use super::rtp::{Order, RtpPacket, Sequence};

const START_CODE: [u8; 4] = [0, 0, 0, 1];
const NAL_VPS: u8 = 32;
const NAL_PPS: u8 = 34;
const NAL_AGGREGATION: u8 = 48;
const NAL_FRAGMENT: u8 = 49;

const SLICE_FOOTER: [u8; 14] = [0x04, 0xf0, 0x0a, 0xc0, 0x00, 0x00, 0x03, 0x00, 0x00, 0x04, 0xec, 0x0a, 0xb0, 0x03];

fn nal_type(nal: &[u8]) -> u8 {
    (nal[0] >> 1) & 0x3f
}

fn opens_keyframe(payload: &[u8]) -> bool {
    match payload {
        [b0, _, _, _, inner, ..] if (b0 >> 1) & 0x3f == NAL_AGGREGATION => (inner >> 1) & 0x3f == NAL_VPS,
        [b0, _, ..] => (b0 >> 1) & 0x3f == NAL_VPS,
        _ => false,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccessUnit {
    pub data: Vec<u8>,
    pub keyframe: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Output {
    None,
    Picture(AccessUnit),
    NeedKeyframe,
}

#[derive(Debug)]
pub struct Assembler {
    pub sequence: Sequence,
    picture: Vec<u8>,
    keyframe: bool,
    has_slice: bool,
    fragment: Vec<u8>,
    in_fragment: bool,
    timestamp: Option<u32>,
    damaged: bool,
    waiting_for_keyframe: bool,
    parameter_sets: [Option<Vec<u8>>; 3],
    picture_sets: [bool; 3],
}

impl Default for Assembler {
    fn default() -> Self {
        Self {
            sequence: Sequence::default(),
            picture: Vec::with_capacity(256 * 1024),
            keyframe: false,
            has_slice: false,
            fragment: Vec::with_capacity(256 * 1024),
            in_fragment: false,
            timestamp: None,
            damaged: false,
            waiting_for_keyframe: true,
            parameter_sets: [None, None, None],
            picture_sets: [false; 3],
        }
    }
}

impl Assembler {
    pub fn waiting_for_keyframe(&self) -> bool {
        self.waiting_for_keyframe
    }

    pub fn resync(&mut self) {
        self.waiting_for_keyframe = true;
    }

    pub fn push(&mut self, packet: &RtpPacket<'_>) -> Output {
        let order = self.sequence.observe(packet.sequence_number);
        if order == Order::Late {
            return Output::None;
        }

        let mut lost = false;
        if self.timestamp.is_some_and(|t| t != packet.timestamp) && !self.picture.is_empty() {
            self.reset_picture();
            self.waiting_for_keyframe = true;
            lost = true;
        }
        self.timestamp = Some(packet.timestamp);
        if order == Order::Gap {
            self.in_fragment = false;
            self.damaged |= !(self.picture.is_empty() && opens_keyframe(packet.payload));
        }
        self.payload(packet.payload);

        if packet.marker {
            match self.finish() {
                Output::None => {}
                output => return output,
            }
        }
        if lost { Output::NeedKeyframe } else { Output::None }
    }

    fn payload(&mut self, payload: &[u8]) {
        if payload.len() < 3 {
            return;
        }
        match nal_type(payload) {
            NAL_AGGREGATION => {
                let mut rest = &payload[2..];
                while let Some((size, tail)) = rest.split_first_chunk::<2>() {
                    let size = u16::from_be_bytes(*size) as usize;
                    let Some((nal, tail)) = tail.split_at_checked(size) else {
                        self.damaged = true;
                        break;
                    };
                    self.nal(nal);
                    rest = tail;
                }
            }
            NAL_FRAGMENT => {
                let (start, end, kind) = (payload[2] & 0x80 != 0, payload[2] & 0x40 != 0, payload[2] & 0x3f);
                if start {
                    self.fragment.clear();
                    self.fragment.push((payload[0] & 0x81) | (kind << 1));
                    self.fragment.push(payload[1]);
                    self.in_fragment = true;
                } else if !self.in_fragment {
                    self.damaged = true;
                    return;
                }
                self.fragment.extend_from_slice(&payload[3..]);
                if end {
                    self.in_fragment = false;
                    let nal = std::mem::take(&mut self.fragment);
                    self.nal(&nal);
                    self.fragment = nal;
                }
            }
            _ => self.nal(payload),
        }
    }

    fn nal(&mut self, nal: &[u8]) {
        if nal.len() < 2 {
            return;
        }
        let kind = nal_type(nal);
        let nal = match kind {
            0..=31 => nal.strip_suffix(&SLICE_FOOTER).unwrap_or(nal),
            _ => nal,
        };
        if (NAL_VPS..=NAL_PPS).contains(&kind) {
            let slot = (kind - NAL_VPS) as usize;
            self.parameter_sets[slot] = Some(nal.to_vec());
            self.picture_sets[slot] = true;
        }
        self.keyframe |= (16..=23).contains(&kind);
        self.has_slice |= kind <= 31;
        self.picture.extend_from_slice(&START_CODE);
        self.picture.extend_from_slice(nal);
    }

    fn finish(&mut self) -> Output {
        let output = if self.damaged || self.in_fragment {
            self.waiting_for_keyframe = true;
            Output::NeedKeyframe
        } else if !self.has_slice {
            Output::None
        } else if self.waiting_for_keyframe && !self.keyframe {
            Output::NeedKeyframe
        } else {
            self.waiting_for_keyframe = false;
            Output::Picture(AccessUnit { data: self.take_picture(), keyframe: self.keyframe })
        };
        self.reset_picture();
        output
    }

    fn take_picture(&mut self) -> Vec<u8> {
        let mut data = Vec::with_capacity(self.picture.len() + 256);
        if self.keyframe {
            for (set, present) in self.parameter_sets.iter().zip(self.picture_sets) {
                if let (Some(set), false) = (set, present) {
                    data.extend_from_slice(&START_CODE);
                    data.extend_from_slice(set);
                }
            }
        }
        data.extend_from_slice(&self.picture);
        data
    }

    fn reset_picture(&mut self) {
        self.picture.clear();
        self.keyframe = false;
        self.has_slice = false;
        self.in_fragment = false;
        self.damaged = false;
        self.picture_sets = [false; 3];
    }
}

pub struct Packetizer {
    seq: u16,
    ssrc: u32,
}

impl Packetizer {
    pub fn new(ssrc: u32) -> Self {
        Self { seq: 65_500, ssrc }
    }

    pub fn packetize(&mut self, picture: &[u8], timestamp: u32) -> Vec<Vec<u8>> {
        const MAX_PAYLOAD: usize = 1200;
        let nals = split_annex_b(picture);
        let mut out = Vec::new();
        for (i, nal) in nals.iter().enumerate() {
            let last_nal = i + 1 == nals.len();
            if nal.len() <= MAX_PAYLOAD {
                out.push(self.datagram(&[nal], timestamp, last_nal));
                continue;
            }
            let header = [(nal[0] & 0x81) | (NAL_FRAGMENT << 1), nal[1]];
            let chunks: Vec<&[u8]> = nal[2..].chunks(MAX_PAYLOAD).collect();
            for (j, chunk) in chunks.iter().enumerate() {
                let (start, end) = (j == 0, j + 1 == chunks.len());
                let fu = [nal_type(nal) | (start as u8) << 7 | (end as u8) << 6];
                out.push(self.datagram(&[&header, &fu, chunk], timestamp, last_nal && end));
            }
        }
        out
    }

    fn datagram(&mut self, parts: &[&[u8]], timestamp: u32, marker: bool) -> Vec<u8> {
        let mut d = vec![0x80, 100 | (marker as u8) << 7];
        d.extend(self.seq.to_be_bytes());
        d.extend(timestamp.to_be_bytes());
        d.extend(self.ssrc.to_be_bytes());
        parts.iter().for_each(|p| d.extend_from_slice(p));
        self.seq = self.seq.wrapping_add(1);
        d
    }
}

pub fn split_annex_b(data: &[u8]) -> Vec<&[u8]> {
    let mut starts = Vec::new();
    let mut i = 0;
    while i + 3 <= data.len() {
        if data[i..i + 3] == [0, 0, 1] {
            starts.push((i, i + 3));
            i += 3;
        } else {
            i += 1;
        }
    }
    let mut out = Vec::new();
    for (n, &(_, begin)) in starts.iter().enumerate() {
        let mut end = starts.get(n + 1).map_or(data.len(), |s| s.0);
        while end > begin && data[end - 1] == 0 {
            end -= 1;
        }
        if end - begin >= 2 {
            out.push(&data[begin..end]);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nal(kind: u8, len: usize) -> Vec<u8> {
        let mut n = vec![kind << 1, 1];
        n.extend((0..len).map(|i| (i % 251) as u8 + 1));
        n
    }

    fn annex_b(nals: &[Vec<u8>]) -> Vec<u8> {
        nals.iter().flat_map(|n| START_CODE.iter().chain(n).copied().collect::<Vec<_>>()).collect()
    }

    fn feed(a: &mut Assembler, datagrams: &[Vec<u8>]) -> Vec<Output> {
        datagrams.iter().map(|d| a.push(&RtpPacket::parse(d).unwrap())).filter(|o| *o != Output::None).collect()
    }

    fn keyframe() -> Vec<u8> {
        annex_b(&[nal(32, 20), nal(33, 30), nal(34, 8), nal(19, 5000), nal(19, 3000)])
    }

    #[test]
    fn pictures_survive_the_round_trip_including_wraparound() {
        let (mut p, mut a) = (Packetizer::new(1), Assembler::default());
        let first = feed(&mut a, &p.packetize(&keyframe(), 0));
        assert_eq!(first, [Output::Picture(AccessUnit { data: keyframe(), keyframe: true })]);
        for i in 1..60 {
            let delta = annex_b(&[nal(1, 4000)]);
            let got = feed(&mut a, &p.packetize(&delta, i * 400));
            assert_eq!(got, [Output::Picture(AccessUnit { data: delta, keyframe: false })]);
        }
    }

    #[test]
    fn a_lost_packet_holds_pictures_back_until_a_keyframe() {
        let (mut p, mut a) = (Packetizer::new(1), Assembler::default());
        feed(&mut a, &p.packetize(&keyframe(), 0));
        let mut damaged = p.packetize(&annex_b(&[nal(1, 5000)]), 400);
        damaged.remove(1);
        assert_eq!(feed(&mut a, &damaged), [Output::NeedKeyframe]);
        assert!(a.waiting_for_keyframe());
        let next = p.packetize(&annex_b(&[nal(1, 50)]), 800);
        assert_eq!(feed(&mut a, &next), [Output::NeedKeyframe]);
        assert!(matches!(feed(&mut a, &p.packetize(&keyframe(), 1200))[..], [Output::Picture(_)]));
    }

    #[test]
    fn losing_the_final_packet_is_noticed_and_does_not_spoil_a_following_keyframe() {
        let (mut p, mut a) = (Packetizer::new(1), Assembler::default());
        feed(&mut a, &p.packetize(&keyframe(), 0));
        let mut cut = p.packetize(&annex_b(&[nal(1, 5000)]), 400);
        cut.pop();
        assert_eq!(feed(&mut a, &cut), []);
        assert_eq!(feed(&mut a, &p.packetize(&annex_b(&[nal(1, 50)]), 800)), [Output::NeedKeyframe]);
        assert!(matches!(feed(&mut a, &p.packetize(&keyframe(), 1200))[..], [Output::Picture(_)]));
    }

    #[test]
    fn a_loss_spanning_two_pictures_damages_both() {
        let (mut p, mut a) = (Packetizer::new(1), Assembler::default());
        feed(&mut a, &p.packetize(&keyframe(), 0));
        p.packetize(&annex_b(&[nal(1, 50)]), 400);
        let mut key = p.packetize(&annex_b(&[nal(19, 100), nal(19, 100)]), 800);
        key.remove(0);
        assert_eq!(feed(&mut a, &key), [Output::NeedKeyframe]);
    }

    #[test]
    fn a_keyframe_right_after_a_loss_is_used() {
        let (mut p, mut a) = (Packetizer::new(1), Assembler::default());
        feed(&mut a, &p.packetize(&keyframe(), 0));
        p.packetize(&annex_b(&[nal(1, 50)]), 400);
        assert!(matches!(feed(&mut a, &p.packetize(&keyframe(), 800))[..], [Output::Picture(_)]));
    }

    #[test]
    fn missing_parameter_sets_are_restored_on_keyframes() {
        let (mut p, mut a) = (Packetizer::new(1), Assembler::default());
        feed(&mut a, &p.packetize(&keyframe(), 0));
        let bare = annex_b(&[nal(19, 100)]);
        let got = feed(&mut a, &p.packetize(&bare, 400));
        let expected = annex_b(&[nal(32, 20), nal(33, 30), nal(34, 8), nal(19, 100)]);
        assert_eq!(got, [Output::Picture(AccessUnit { data: expected, keyframe: true })]);
    }

    #[test]
    fn apples_slice_footer_is_removed() {
        let (mut p, mut a) = (Packetizer::new(1), Assembler::default());
        let clean = nal(19, 100);
        let dirty = [clean.clone(), SLICE_FOOTER.to_vec()].concat();
        let got = feed(&mut a, &p.packetize(&annex_b(&[dirty]), 0));
        assert_eq!(got, [Output::Picture(AccessUnit { data: annex_b(&[clean]), keyframe: true })]);
    }

    #[test]
    fn garbage_never_panics() {
        let mut a = Assembler::default();
        let mut x = 0x1234_5678u32;
        for n in 0..5000u32 {
            let bytes: Vec<u8> = (0..(n % 90))
                .map(|_| {
                    x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    (x >> 24) as u8
                })
                .collect();
            if let Some(p) = RtpPacket::parse(&bytes) {
                a.push(&p);
            }
        }
    }
}
