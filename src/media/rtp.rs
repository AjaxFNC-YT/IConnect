use idevice::core_device::rtcp::{self, ReportBlock};

pub use idevice::core_device::RtpPacket;

pub fn is_rtcp(datagram: &[u8]) -> bool {
    datagram.len() >= 2 && (64..=95).contains(&(datagram[1] & 0x7f))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Order {
    Next,
    Gap,
    Late,
}

#[derive(Debug, Default)]
pub struct Sequence {
    highest: Option<u32>,
}

impl Sequence {
    pub fn observe(&mut self, seq: u16) -> Order {
        let Some(highest) = self.highest else {
            self.highest = Some(seq as u32);
            return Order::Next;
        };
        let ahead = seq.wrapping_sub(highest as u16);
        if ahead == 0 || ahead >= 0x8000 {
            return Order::Late;
        }
        self.highest = Some(highest.wrapping_add(ahead as u32));
        if ahead == 1 { Order::Next } else { Order::Gap }
    }

    pub fn extended(&self) -> u32 {
        self.highest.unwrap_or(0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Feedback {
    pub port: u16,
    pub our_ssrc: u32,
    pub phone_ssrc: u32,
}

impl Feedback {
    pub fn from_answer(answer: &plist::Value) -> Option<Self> {
        let config =
            answer.as_dictionary()?.get("connection")?.as_dictionary()?.get("streamConfig")?.as_dictionary()?;
        let number = |key: &str| {
            let value = config.get(key)?;
            value.as_unsigned_integer().or_else(|| value.as_signed_integer().map(|v| v as u64))
        };
        Some(Self {
            port: u16::try_from(number("SourcePort")?).ok().filter(|p| *p != 0)?,
            our_ssrc: number("RemoteSSRC")? as u32,
            phone_ssrc: number("LocalSSRC")? as u32,
        })
    }

    fn report(&self, sequence: &Sequence) -> [ReportBlock; 1] {
        [ReportBlock { source_ssrc: self.phone_ssrc, highest_seq: sequence.extended(), ..Default::default() }]
    }

    pub fn keepalive(&self, sequence: &Sequence) -> Vec<u8> {
        rtcp::build_liveness(self.our_ssrc, "", &self.report(sequence))
    }

    pub fn keyframe_request(&self, sequence: &Sequence) -> Vec<u8> {
        let mut packet = self.keepalive(sequence);
        packet.extend(rtcp::build_pli(self.our_ssrc, self.phone_ssrc));
        packet
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sequence_survives_wraparound() {
        let mut s = Sequence::default();
        assert_eq!(s.observe(65534), Order::Next);
        assert_eq!(s.observe(65535), Order::Next);
        assert_eq!(s.observe(0), Order::Next);
        assert_eq!(s.extended(), 65536);
        assert_eq!(s.observe(65535), Order::Late);
        assert_eq!(s.observe(0), Order::Late);
        assert_eq!(s.observe(3), Order::Gap);
        assert_eq!(s.extended(), 65539);
    }

    #[test]
    fn rtcp_is_told_apart_from_video() {
        assert!(is_rtcp(&[0x80, 200]));
        assert!(is_rtcp(&[0x81, 206]));
        assert!(!is_rtcp(&[0x80, 100]));
        assert!(!is_rtcp(&[0x80, 100 | 0x80]));
    }

    #[test]
    fn feedback_comes_from_the_phones_answer() {
        let mut config = plist::Dictionary::new();
        config.insert("SourcePort".into(), 50001.into());
        config.insert("RemoteSSRC".into(), 7.into());
        config.insert("LocalSSRC".into(), 9.into());
        let mut connection = plist::Dictionary::new();
        connection.insert("streamConfig".into(), config.into());
        let mut answer = plist::Dictionary::new();
        answer.insert("connection".into(), connection.into());
        let got = Feedback::from_answer(&answer.into()).unwrap();
        assert_eq!(got, Feedback { port: 50001, our_ssrc: 7, phone_ssrc: 9 });
        assert_eq!(got.keyframe_request(&Sequence::default()).len() % 4, 0);
    }
}
