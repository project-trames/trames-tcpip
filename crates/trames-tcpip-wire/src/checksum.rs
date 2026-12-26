//! Internet checksum over arbitrary scatter/gather boundaries.
use crate::{Error, Result};
use core::net::IpAddr;
#[derive(Default)]
pub struct Sum {
    acc: u64,
    odd: bool,
}
impl Sum {
    pub fn add(&mut self, mut data: &[u8]) {
        if data.is_empty() {
            return;
        }
        if self.odd {
            self.acc += data[0] as u64;
            data = &data[1..]
        }
        let (chunks, tail) = data.as_chunks::<2>();
        for p in chunks {
            self.acc += u16::from_be_bytes([p[0], p[1]]) as u64;
        }
        self.odd = !tail.is_empty();
        if self.odd {
            self.acc += (tail[0] as u64) << 8;
        }
        self.acc = (self.acc & 0xffff_ffff) + (self.acc >> 32);
    }
    pub fn finish(mut self) -> u16 {
        while self.acc > 65535 {
            self.acc = (self.acc & 65535) + (self.acc >> 16);
        }
        !(self.acc as u16)
    }
}
pub fn internet(b: &[u8]) -> u16 {
    let mut s = Sum::default();
    s.add(b);
    s.finish()
}
/// RFC 1624 equation 3. All words are represented in host order.
pub fn replace(check: u16, old: u16, new: u16) -> u16 {
    Sum {
        acc: (!check as u64) + (!old as u64) + (new as u64),
        odd: false,
    }
    .finish()
}
pub fn transport(src: IpAddr, dst: IpAddr, proto: u8, b: &[u8]) -> Result<u16> {
    let mut s = Sum::default();
    match (src, dst) {
        (IpAddr::V4(a), IpAddr::V4(z)) => {
            let len = u16::try_from(b.len()).map_err(|_| Error::TooLarge)?;
            s.add(&a.octets());
            s.add(&z.octets());
            s.add(&[0, proto]);
            s.add(&len.to_be_bytes());
        }
        (IpAddr::V6(a), IpAddr::V6(z)) => {
            let len = u32::try_from(b.len()).map_err(|_| Error::TooLarge)?;
            s.add(&a.octets());
            s.add(&z.octets());
            s.add(&len.to_be_bytes());
            s.add(&[0, 0, 0, proto]);
        }
        _ => return Err(Error::Invalid),
    }
    s.add(b);
    Ok(s.finish())
}
