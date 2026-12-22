//! Wire protocol between the nvr daemon and the privileged KMS helper.
//!
//! The two processes talk over a `SOCK_SEQPACKET` socket pair that the daemon
//! hands to the helper as its stdin. The helper sends one startup message: a
//! [`Hello`], or the reason it cannot capture. After that every single byte the daemon sends is answered with one
//! frame message: the encoded [`Plane`] list, with the dma-buf file descriptors
//! attached as `SCM_RIGHTS`.

use std::io::{self, IoSlice, IoSliceMut};
use std::os::fd::{AsRawFd, BorrowedFd, FromRawFd, OwnedFd, RawFd};

use nix::sys::socket::{
    recvmsg, sendmsg, socketpair, AddressFamily, ControlMessage, ControlMessageOwned, MsgFlags,
    SockFlag, SockType,
};

/// Most planes a single frame message can describe.
pub const MAX_PLANES: usize = 8;
const MAX_FDS: usize = MAX_PLANES * 4;
const PLANE_WORDS: usize = 21;

/// Sent once by the helper after it has picked an output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hello {
    /// DRM device node the output belongs to, for example `/dev/dri/card1`.
    pub card: String,
    /// Connector name, for example `HDMI-A-1`.
    pub connector: String,
    pub width: u32,
    pub height: u32,
    pub refresh: u32,
}

/// Placement and layout of one KMS plane, without its file descriptors.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PlaneMeta {
    /// Number of dma-buf objects (and file descriptors) this plane uses.
    pub objects: u32,
    pub width: u32,
    pub height: u32,
    pub fourcc: u32,
    pub modifier: u64,
    pub pitches: [u32; 4],
    pub offsets: [u32; 4],
    /// Destination rectangle on the CRTC, in pixels.
    pub crtc_x: i32,
    pub crtc_y: i32,
    pub crtc_w: u32,
    pub crtc_h: u32,
    /// Source rectangle inside the framebuffer, in pixels.
    pub src_x: u32,
    pub src_y: u32,
    pub src_w: u32,
    pub src_h: u32,
}

/// One KMS plane together with the dma-buf descriptors backing it.
#[derive(Debug)]
pub struct Plane {
    pub meta: PlaneMeta,
    pub fds: Vec<OwnedFd>,
}

/// Invalid modifier marker, used when the driver does not report one.
pub const MODIFIER_INVALID: u64 = 0x00ff_ffff_ffff_ffff;

fn invalid(msg: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg.to_string())
}

const START_OK: u8 = 0;
const START_FAILED: u8 = 1;

/// Encodes the startup message: the output the helper picked, or the reason
/// it cannot capture.
pub fn encode_start(start: &Result<Hello, String>) -> Vec<u8> {
    match start {
        Ok(hello) => {
            let mut out = vec![START_OK];
            for word in [hello.width, hello.height, hello.refresh] {
                out.extend_from_slice(&word.to_le_bytes());
            }
            out.extend_from_slice(hello.card.as_bytes());
            out.push(b'\n');
            out.extend_from_slice(hello.connector.as_bytes());
            out
        }
        Err(reason) => {
            let mut out = vec![START_FAILED];
            out.extend_from_slice(reason.as_bytes());
            out
        }
    }
}

pub fn decode_start(bytes: &[u8]) -> io::Result<Result<Hello, String>> {
    match bytes.split_first() {
        Some((&START_FAILED, reason)) => Ok(Err(String::from_utf8_lossy(reason).into_owned())),
        Some((&START_OK, bytes)) if bytes.len() >= 12 => {
            let word = |i: usize| u32::from_le_bytes(bytes[i * 4..i * 4 + 4].try_into().unwrap());
            let text = std::str::from_utf8(&bytes[12..]).map_err(|_| invalid("startup message is not UTF-8"))?;
            let (card, connector) = text.split_once('\n').ok_or_else(|| invalid("malformed startup message"))?;
            Ok(Ok(Hello {
                card: card.to_string(),
                connector: connector.to_string(),
                width: word(0),
                height: word(1),
                refresh: word(2),
            }))
        }
        _ => Err(invalid("malformed startup message")),
    }
}

pub fn encode_frame(planes: &[PlaneMeta]) -> Vec<u8> {
    let mut out = Vec::with_capacity(8 + planes.len() * PLANE_WORDS * 8);
    out.extend_from_slice(&(planes.len() as u64).to_le_bytes());
    for p in planes {
        let words: [u64; PLANE_WORDS] = [
            p.objects as u64,
            p.width as u64,
            p.height as u64,
            p.fourcc as u64,
            p.modifier,
            p.pitches[0] as u64,
            p.pitches[1] as u64,
            p.pitches[2] as u64,
            p.pitches[3] as u64,
            p.offsets[0] as u64,
            p.offsets[1] as u64,
            p.offsets[2] as u64,
            p.offsets[3] as u64,
            p.crtc_x as i64 as u64,
            p.crtc_y as i64 as u64,
            p.crtc_w as u64,
            p.crtc_h as u64,
            p.src_x as u64,
            p.src_y as u64,
            p.src_w as u64,
            p.src_h as u64,
        ];
        for word in words {
            out.extend_from_slice(&word.to_le_bytes());
        }
    }
    out
}

/// Decodes a frame message and pairs every plane with its file descriptors.
pub fn decode_frame(bytes: &[u8], fds: Vec<OwnedFd>) -> io::Result<Vec<Plane>> {
    if bytes.len() < 8 {
        return Err(invalid("short frame message"));
    }
    let word = |i: usize| u64::from_le_bytes(bytes[i * 8..i * 8 + 8].try_into().unwrap());
    let count = word(0) as usize;
    if count > MAX_PLANES || bytes.len() != 8 + count * PLANE_WORDS * 8 {
        return Err(invalid("malformed frame message"));
    }
    let mut fds = fds.into_iter();
    let mut planes = Vec::with_capacity(count);
    for i in 0..count {
        let w = |j: usize| word(1 + i * PLANE_WORDS + j);
        let meta = PlaneMeta {
            objects: w(0) as u32,
            width: w(1) as u32,
            height: w(2) as u32,
            fourcc: w(3) as u32,
            modifier: w(4),
            pitches: [w(5) as u32, w(6) as u32, w(7) as u32, w(8) as u32],
            offsets: [w(9) as u32, w(10) as u32, w(11) as u32, w(12) as u32],
            crtc_x: w(13) as i64 as i32,
            crtc_y: w(14) as i64 as i32,
            crtc_w: w(15) as u32,
            crtc_h: w(16) as u32,
            src_x: w(17) as u32,
            src_y: w(18) as u32,
            src_w: w(19) as u32,
            src_h: w(20) as u32,
        };
        if meta.objects == 0 || meta.objects > 4 {
            return Err(invalid("plane with invalid object count"));
        }
        let plane_fds: Vec<OwnedFd> = fds.by_ref().take(meta.objects as usize).collect();
        if plane_fds.len() != meta.objects as usize {
            return Err(invalid("frame message is missing file descriptors"));
        }
        planes.push(Plane { meta, fds: plane_fds });
    }
    Ok(planes)
}

/// Creates the socket pair the daemon and the helper talk over.
pub fn channel() -> io::Result<(OwnedFd, OwnedFd)> {
    Ok(socketpair(
        AddressFamily::Unix,
        SockType::SeqPacket,
        None,
        SockFlag::SOCK_CLOEXEC,
    )?)
}

/// Sends one message, attaching `fds` as `SCM_RIGHTS`.
pub fn send(socket: BorrowedFd, bytes: &[u8], fds: &[RawFd]) -> io::Result<()> {
    let iov = [IoSlice::new(bytes)];
    let rights = [ControlMessage::ScmRights(fds)];
    let cmsgs: &[ControlMessage] = if fds.is_empty() { &[] } else { &rights };
    sendmsg::<()>(socket.as_raw_fd(), &iov, cmsgs, MsgFlags::MSG_NOSIGNAL, None)?;
    Ok(())
}

/// Receives one message. Returns the payload length and any attached file
/// descriptors. A length of zero means the peer closed the socket.
pub fn recv(socket: BorrowedFd, buf: &mut [u8]) -> io::Result<(usize, Vec<OwnedFd>)> {
    let mut cmsg_space = nix::cmsg_space!([RawFd; MAX_FDS]);
    let mut iov = [IoSliceMut::new(buf)];
    let msg = recvmsg::<()>(
        socket.as_raw_fd(),
        &mut iov,
        Some(&mut cmsg_space),
        MsgFlags::MSG_CMSG_CLOEXEC,
    )?;
    let mut fds = Vec::new();
    for cmsg in msg.cmsgs()? {
        if let ControlMessageOwned::ScmRights(raw) = cmsg {
            // SAFETY: the kernel just installed these descriptors for us and
            // nothing else owns them.
            fds.extend(raw.into_iter().map(|fd| unsafe { OwnedFd::from_raw_fd(fd) }));
        }
    }
    Ok((msg.bytes, fds))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::fd::AsFd;

    #[test]
    fn hello_round_trips() {
        let hello = Hello {
            card: "/dev/dri/card2".into(),
            connector: "HDMI-A-3".into(),
            width: 2560,
            height: 1440,
            refresh: 144,
        };
        assert_eq!(decode_start(&encode_start(&Ok(hello.clone()))).unwrap(), Ok(hello));
    }

    #[test]
    fn start_failure_carries_its_reason() {
        let failure = Err("missing CAP_SYS_ADMIN".to_string());
        assert_eq!(decode_start(&encode_start(&failure)).unwrap(), failure);
        assert!(decode_start(&[]).is_err());
        assert!(decode_start(&[0, 1, 2]).is_err());
    }

    #[test]
    fn frame_round_trips_over_socket_with_fds() {
        let meta = PlaneMeta {
            objects: 2,
            width: 64,
            height: 64,
            fourcc: 0x3432_5258,
            modifier: MODIFIER_INVALID,
            pitches: [256, 128, 0, 0],
            offsets: [0, 16384, 0, 0],
            crtc_x: -10,
            crtc_y: 20,
            crtc_w: 64,
            crtc_h: 64,
            src_x: 0,
            src_y: 0,
            src_w: 64,
            src_h: 64,
        };
        let (a, b) = channel().unwrap();
        let file = std::fs::File::open("/dev/null").unwrap();
        send(a.as_fd(), &encode_frame(&[meta]), &[file.as_raw_fd(), file.as_raw_fd()]).unwrap();
        let mut buf = [0u8; 4096];
        let (len, fds) = recv(b.as_fd(), &mut buf).unwrap();
        let planes = decode_frame(&buf[..len], fds).unwrap();
        assert_eq!(planes.len(), 1);
        assert_eq!(planes[0].meta, meta);
        assert_eq!(planes[0].fds.len(), 2);
    }

    #[test]
    fn frame_with_missing_fds_is_rejected() {
        let meta = PlaneMeta { objects: 1, ..Default::default() };
        assert!(decode_frame(&encode_frame(&[meta]), Vec::new()).is_err());
    }
}
