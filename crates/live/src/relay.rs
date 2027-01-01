//! Stands between FFmpeg and the service.
//!
//! FFmpeg can only be given a stream key on its command line, where every program on the
//! computer can read it. So it gets one that is worth nothing, and the real one is put in here,
//! on the way out. This also shows what the service answers.

use std::io::{self, ErrorKind, Read, Write};
use std::net::{TcpListener, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use rustls::pki_types::ServerName;
use rustls::{ClientConfig, ClientConnection, RootCertStore};
use touchstone_secrets::Secret;

use crate::service::Address;
use crate::swap::{Swap, contains};

const PATIENCE: Duration = Duration::from_secs(10);
/// Without anything moving for this long, the connection is gone.
const SILENCE: Duration = Duration::from_secs(15);
/// How often to try before giving up on a service that never took the stream.
const TRIES: u32 = 4;
/// How much the system may hold back before it says that the connection is busy.
const SYSTEM_HOLDS: usize = 256 * 1024;
/// No more than this waits here. FFmpeg then notices that the connection is slow.
const FULL: usize = 1024 * 1024;
/// With this much waiting, the connection is too slow.
const SLOW: usize = 256 * 1024;
/// The key has to fit in a message with at most one cut in it.
const LONGEST_KEY: usize = 120;
const LAST_WORDS: Duration = Duration::from_secs(3);
/// FFmpeg sends a message in one go. If the rest of a key is not here after this long, it was
/// not a key.
const WHOLE_MESSAGE: Duration = Duration::from_millis(200);
const SHORTEST_KEY: usize = 8;
/// A key shorter than this could turn up in the video by chance, so look for it only in the
/// first messages.
const RARE: usize = 16;

#[derive(Debug, Clone, PartialEq)]
pub enum Phase {
    Connecting,
    /// The service said that it takes the stream.
    Live,
    /// It was live, and is trying to get back.
    Lost(String),
    /// It will not work.
    Refused(String),
}

/// What went out so far.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Traffic {
    pub bytes: u64,
    /// How long more was ready than the connection took.
    pub slow: Duration,
}

pub struct Relay {
    address: Address,
    port: u16,
    stand_in: String,
    shared: Arc<Shared>,
    thread: JoinHandle<()>,
}

struct Shared {
    phase: Mutex<Phase>,
    stop: AtomicBool,
    traffic: Mutex<Traffic>,
}

impl Relay {
    pub fn start(address: Address, key: &Secret) -> io::Result<Self> {
        let length = key.reveal().len();
        if !(SHORTEST_KEY..=LONGEST_KEY).contains(&length) {
            return Err(io::Error::other("the stream key does not look like one"));
        }
        let stand_in = std::iter::repeat_with(fastrand::alphanumeric);
        Self::start_as(address, key, stand_in.take(length).collect())
    }

    fn start_as(address: Address, key: &Secret, stand_in: String) -> io::Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        listener.set_nonblocking(true)?;
        let port = listener.local_addr()?.port();
        let shared = Arc::new(Shared {
            phase: Mutex::new(Phase::Connecting),
            stop: AtomicBool::new(false),
            traffic: Mutex::default(),
        });
        let (theirs, to, key, from) = (
            shared.clone(),
            address.clone(),
            key.clone(),
            stand_in.clone(),
        );
        let thread = thread::spawn(move || {
            let mut failed = 0;
            let mut was_live = false;
            while !theirs.stop.load(Ordering::Relaxed) {
                let Ok((ffmpeg, _)) = listener.accept() else {
                    thread::sleep(Duration::from_millis(20));
                    continue;
                };
                let result = carry(ffmpeg, &to, Swap::new(&from, key.reveal()), &theirs);
                if theirs.stop.load(Ordering::Relaxed) {
                    return;
                }
                was_live |= theirs.phase() == Phase::Live;
                failed += 1;
                let reason = match result {
                    Ok(()) => "the connection was closed".into(),
                    Err(error) => error.to_string(),
                };
                match was_live {
                    true => theirs.set(Phase::Lost(reason)),
                    false if failed >= TRIES => return theirs.set(Phase::Refused(reason)),
                    false => {}
                }
            }
        });
        Ok(Self {
            address,
            port,
            stand_in,
            shared,
            thread,
        })
    }

    pub fn phase(&self) -> Phase {
        self.shared.phase()
    }

    pub fn traffic(&self) -> Traffic {
        *self.shared.traffic.lock().unwrap()
    }

    /// The end of FFmpeg's command line.
    pub fn ffmpeg_args(&self) -> Vec<String> {
        let escape = |text: &str| {
            text.replace('\\', "\\\\")
                .replace(':', "\\:")
                .replace('=', "\\=")
        };
        // The service should see its own address, not the one in here.
        let options = format!(
            "rtmp_app={}:rtmp_playpath={}:rtmp_tcurl={}:rtmp_live=live",
            escape(&self.address.app),
            self.stand_in,
            escape(&self.address.url())
        );
        [
            "-f",
            "fifo",
            "-fifo_format",
            "flv",
            // A bad connection leaves gaps in the stream, and never holds up anything here.
            "-queue_size",
            "600",
            "-drop_pkts_on_overflow",
            "1",
            "-attempt_recovery",
            "1",
            "-recover_any_error",
            "1",
            "-recovery_wait_time",
            "2",
            "-restart_with_keyframe",
            "1",
            "-format_opts",
            &options,
            &format!("rtmp://127.0.0.1:{}/x", self.port),
        ]
        .map(String::from)
        .into()
    }

    pub fn stop(self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        let _ = self.thread.join();
    }
}

impl Shared {
    fn phase(&self) -> Phase {
        self.phase.lock().unwrap().clone()
    }

    fn set(&self, phase: Phase) {
        *self.phase.lock().unwrap() = phase;
    }
}

/// A connection that may be encrypted.
struct Line {
    socket: TcpStream,
    tls: Option<Box<ClientConnection>>,
}

impl Line {
    fn open(address: &Address) -> io::Result<Self> {
        let target = (address.host.as_str(), address.port);
        let mut result = Err(io::Error::other("the server was not found"));
        for place in target.to_socket_addrs()? {
            result = TcpStream::connect_timeout(&place, PATIENCE);
            if result.is_ok() {
                break;
            }
        }
        let socket = result?;
        socket.set_nodelay(true)?;
        // The system would hide a slow connection for many seconds.
        socket2::SockRef::from(&socket).set_send_buffer_size(SYSTEM_HOLDS)?;
        socket.set_nonblocking(true)?;
        let tls = match address.secure {
            false => None,
            true => {
                let roots = trusted();
                #[expect(deprecated, reason = "the other one needs more tools to build")]
                let ring = Arc::new(rustls::crypto::ring::default_provider());
                let config = ClientConfig::builder_with_provider(ring)
                    .with_safe_default_protocol_versions()
                    .map_err(io::Error::other)?
                    .with_root_certificates(roots)
                    .with_no_client_auth();
                let name = ServerName::try_from(address.host.clone()).map_err(io::Error::other)?;
                let tls =
                    ClientConnection::new(Arc::new(config), name).map_err(io::Error::other)?;
                Some(Box::new(tls))
            }
        };
        Ok(Self { socket, tls })
    }

    /// Sends some of `bytes` and returns whether anything moved.
    fn send(&mut self, bytes: &mut Vec<u8>) -> io::Result<bool> {
        let Some(tls) = &mut self.tls else {
            return send(&mut self.socket, bytes);
        };
        let taken = match tls.is_handshaking() {
            true => 0,
            false => tls.writer().write(bytes)?,
        };
        bytes.drain(..taken);
        let mut moved = taken > 0;
        while tls.wants_write() {
            match tls.write_tls(&mut self.socket) {
                Ok(0) => return Err(ErrorKind::ConnectionReset.into()),
                Ok(_) => moved = true,
                Err(error) if error.kind() == ErrorKind::WouldBlock => break,
                Err(error) => return Err(error),
            }
        }
        Ok(moved)
    }

    /// Returns nothing if there is nothing yet, and an error at the end.
    fn receive(&mut self, buffer: &mut [u8]) -> io::Result<Option<usize>> {
        let Some(tls) = &mut self.tls else {
            return receive(&mut self.socket, buffer);
        };
        if tls.wants_read() {
            match tls.read_tls(&mut self.socket) {
                Ok(0) => return Err(hung_up()),
                Ok(_) => {
                    tls.process_new_packets().map_err(io::Error::other)?;
                }
                Err(error) if error.kind() == ErrorKind::WouldBlock => {}
                Err(error) => return Err(error),
            }
        }
        match tls.reader().read(buffer) {
            Ok(0) => Err(hung_up()),
            Ok(count) => Ok(Some(count)),
            Err(error) if error.kind() == ErrorKind::WouldBlock => Ok(None),
            Err(error) => Err(error),
        }
    }
}

fn trusted() -> RootCertStore {
    #[allow(unused_mut)]
    let mut roots = RootCertStore {
        roots: webpki_roots::TLS_SERVER_ROOTS.into(),
    };
    #[cfg(test)]
    roots.add(tests::certificate().0.clone()).unwrap();
    roots
}

fn hung_up() -> io::Error {
    io::Error::new(ErrorKind::ConnectionAborted, "the service hung up")
}

fn send(socket: &mut TcpStream, bytes: &mut Vec<u8>) -> io::Result<bool> {
    if bytes.is_empty() {
        return Ok(false);
    }
    match socket.write(bytes) {
        Ok(count) => {
            bytes.drain(..count);
            Ok(count > 0)
        }
        Err(error) if error.kind() == ErrorKind::WouldBlock => Ok(false),
        Err(error) => Err(error),
    }
}

fn receive(socket: &mut TcpStream, buffer: &mut [u8]) -> io::Result<Option<usize>> {
    match socket.read(buffer) {
        Ok(0) => Err(hung_up()),
        Ok(count) => Ok(Some(count)),
        Err(error) if error.kind() == ErrorKind::WouldBlock => Ok(None),
        Err(error) => Err(error),
    }
}

/// Carries one connection until either side ends it.
fn carry(mut ffmpeg: TcpStream, to: &Address, mut swap: Swap, shared: &Shared) -> io::Result<()> {
    ffmpeg.set_nonblocking(true)?;
    let mut service = Line::open(to)?;
    let mut buffer = vec![0; 64 * 1024];
    let (mut out, mut back) = (Vec::new(), Vec::new());
    // What the service said, until it took the stream.
    let mut answer: Vec<u8> = Vec::new();
    let mut is_live = false;
    let mut moved_at = Instant::now();
    let mut heard_at = Instant::now();
    let mut looked_at = Instant::now();
    let mut end = None;
    loop {
        if shared.stop.load(Ordering::Relaxed) {
            // The last of it may still go out, but not forever.
            let end = *end.get_or_insert_with(|| Instant::now() + LAST_WORDS);
            if out.is_empty() || Instant::now() > end {
                break;
            }
        }
        let mut moved = false;
        if out.len() < FULL {
            match receive(&mut ffmpeg, &mut buffer) {
                Ok(Some(count)) => {
                    out.extend(swap.pass(&buffer[..count]));
                    heard_at = Instant::now();
                    moved = true;
                }
                // It may be waiting for an answer to exactly what is being held.
                Ok(None) if heard_at.elapsed() > WHOLE_MESSAGE => out.extend(swap.let_go()),
                Ok(None) => {}
                // FFmpeg is done. Whatever is left still goes out.
                Err(_) if out.is_empty() => return Ok(()),
                Err(_) => {}
            }
        }
        let ready = out.len();
        moved |= service.send(&mut out)?;
        let since = looked_at.elapsed();
        looked_at = Instant::now();
        {
            let mut traffic = shared.traffic.lock().unwrap();
            traffic.bytes += (ready - out.len()) as u64;
            if out.len() > SLOW {
                traffic.slow += since;
            }
        }
        if let Some(count) = service.receive(&mut buffer)? {
            moved = true;
            back.extend(&buffer[..count]);
            if !is_live {
                answer.extend(&buffer[..count]);
                if contains(&answer, "NetStream.Publish.Start") {
                    is_live = true;
                    shared.set(Phase::Live);
                    if swap.is_short(RARE) {
                        swap.rest();
                    }
                } else if ["Publish.BadName", "Publish.Denied", "Connect.Rejected"]
                    .iter()
                    .any(|word| contains(&answer, word))
                {
                    return Err(io::Error::other("the service refused the stream key"));
                }
            }
        }
        moved |= send(&mut ffmpeg, &mut back)?;
        if moved {
            moved_at = Instant::now();
            continue;
        }
        if moved_at.elapsed() > SILENCE {
            return Err(io::Error::other("the service does not answer"));
        }
        thread::sleep(Duration::from_millis(2));
    }
    Ok(())
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::path::{Path, PathBuf};
    use std::process::Child;
    use std::sync::OnceLock;

    use rustls::pki_types::{CertificateDer, PrivateKeyDer};
    use rustls::{ServerConfig, ServerConnection, StreamOwned};
    use touchstone_capture::{AudioChunk, Frame};
    use touchstone_media::Encoder;

    use crate::{Broadcast, Quality, Service};

    const QUALITY: Quality = Quality {
        kbps: 1000,
        height: 180,
        fps: 30,
    };
    const KEY: &str = "live_real-key-0123456789";

    pub fn certificate() -> &'static (CertificateDer<'static>, Vec<u8>) {
        static MADE: OnceLock<(CertificateDer<'static>, Vec<u8>)> = OnceLock::new();
        MADE.get_or_init(|| {
            let made = rcgen::generate_simple_self_signed(["localhost".into()]).unwrap();
            (made.cert.der().clone(), made.signing_key.serialize_der())
        })
    }

    /// FFmpeg as the service, saving what it gets.
    fn service(port: u16, file: &Path) -> Child {
        let mut command = touchstone_media::ffmpeg();
        command.args([
            "-y",
            "-listen",
            "1",
            "-i",
            &format!("rtmp://127.0.0.1:{port}/live/{KEY}"),
        ]);
        command.args(["-c", "copy", "-f", "flv"]).arg(file);
        command.stdin(std::process::Stdio::null()).spawn().unwrap()
    }

    fn free_port() -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap().port()
    }

    /// Lets one connection after another through to the service, and keeps the beginning of
    /// what is sent.
    fn spy(is_secure: bool, to: u16) -> (u16, Arc<Mutex<Vec<u8>>>) {
        let (port, seen, _) = slow_spy(is_secure, to, None);
        (port, seen)
    }

    /// How much came in when.
    type Arrivals = Arc<Mutex<Vec<(Instant, usize)>>>;

    /// The same, but taking no more than this many bytes in a second.
    fn slow_spy(
        is_secure: bool,
        to: u16,
        limit: Option<usize>,
    ) -> (u16, Arc<Mutex<Vec<u8>>>, Arrivals) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        if limit.is_some() {
            let small = socket2::SockRef::from(&listener).set_recv_buffer_size(64 * 1024);
            small.unwrap();
        }
        let port = listener.local_addr().unwrap().port();
        let seen: Arc<Mutex<Vec<u8>>> = Arc::default();
        let log = seen.clone();
        let arrivals = Arrivals::default();
        let times = arrivals.clone();
        thread::spawn(move || {
            for socket in listener.incoming().flatten() {
                let Ok(mut inner) = TcpStream::connect(("127.0.0.1", to)) else {
                    continue;
                };
                let mut outer: Box<dyn ReadWrite> = match is_secure {
                    false => Box::new(socket.try_clone().unwrap()),
                    true => {
                        let (cert, key) = certificate();
                        let key = PrivateKeyDer::try_from(key.clone()).unwrap();
                        #[expect(deprecated)]
                        let ring = Arc::new(rustls::crypto::ring::default_provider());
                        let config = ServerConfig::builder_with_provider(ring)
                            .with_safe_default_protocol_versions()
                            .unwrap()
                            .with_no_client_auth()
                            .with_single_cert(vec![cert.clone()], key)
                            .unwrap();
                        let tls = ServerConnection::new(Arc::new(config)).unwrap();
                        Box::new(StreamOwned::new(tls, socket.try_clone().unwrap()))
                    }
                };
                let wait = Some(Duration::from_millis(3));
                socket.set_read_timeout(wait).unwrap();
                inner.set_read_timeout(wait).unwrap();
                let mut buffer = vec![0; 65536];
                loop {
                    let quiet = |error: &io::Error| {
                        matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut)
                    };
                    match outer.read(&mut buffer) {
                        Ok(0) => break,
                        Ok(count) => {
                            times.lock().unwrap().push((Instant::now(), count));
                            if let Some(limit) = limit {
                                thread::sleep(Duration::from_secs_f64(count as f64 / limit as f64));
                            }
                            let mut log = log.lock().unwrap();
                            if log.len() < 50_000 {
                                log.extend(&buffer[..count]);
                            }
                            if inner.write_all(&buffer[..count]).is_err() {
                                break;
                            }
                        }
                        Err(error) if quiet(&error) => {}
                        Err(_) => break,
                    }
                    match inner.read(&mut buffer) {
                        Ok(0) => break,
                        Ok(count) => {
                            if outer.write_all(&buffer[..count]).is_err() {
                                break;
                            }
                        }
                        Err(error) if quiet(&error) => {}
                        Err(_) => break,
                    }
                }
                let _ = socket.shutdown(std::net::Shutdown::Both);
            }
        });
        (port, seen, arrivals)
    }

    trait ReadWrite: Read + Write {}
    impl<T: Read + Write> ReadWrite for T {}

    fn start(url: String) -> (Broadcast, Arc<Frame>, Instant) {
        let picture = Arc::new(Frame {
            width: 320,
            height: 180,
            stride: 640,
            code: "YUYV".into(),
            hd_colors: false,
            data: [90, 128].repeat(320 * 180),
        });
        let started = Instant::now();
        let service = Service {
            name: "Test".into(),
            url,
        };
        let live = Broadcast::start(
            &service,
            &Secret::new(KEY),
            started,
            (&picture, 30.0),
            Some(48_000),
            &Encoder::X264,
            QUALITY,
        )
        .unwrap();
        (live, picture, started)
    }

    /// Feeds it in real time and collects each phase it goes through.
    fn feed(
        live: &Broadcast,
        picture: &Arc<Frame>,
        started: Instant,
        from: f64,
        to: f64,
    ) -> Vec<Phase> {
        let mut phases = Vec::new();
        for n in (from * 30.0) as u32..(to * 30.0) as u32 {
            let at = started + Duration::from_secs(1) * n / 30;
            thread::sleep(at.saturating_duration_since(Instant::now()));
            live.recording.push(picture.clone(), at);
            live.recording.push_sound(AudioChunk {
                captured: at,
                samples: vec![0.2; 3200].into(),
            });
            let phase = live.relay.phase();
            if phases.last() != Some(&phase) {
                phases.push(phase);
            }
        }
        phases
    }

    /// How many of the programs that send to us have this in their command line or their
    /// settings, and how many have the real key there.
    #[cfg(target_os = "linux")]
    fn who_can_read(stand_in: &str) -> (usize, usize) {
        let programs = std::fs::read_dir("/proc").unwrap().flatten();
        let texts: Vec<Vec<u8>> = programs
            .filter_map(|program| {
                let mut text = std::fs::read(program.path().join("cmdline")).ok()?;
                text.extend(std::fs::read(program.path().join("environ")).unwrap_or_default());
                Some(text)
            })
            .collect();
        let ours: Vec<_> = texts.iter().filter(|t| contains(t, stand_in)).collect();
        (ours.len(), ours.iter().filter(|t| contains(t, KEY)).count())
    }

    fn file(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("touchstone-live-{name}-{}.flv", std::process::id()))
    }

    /// FFmpeg says something and waits for the answer. Whatever that ends with has to arrive.
    #[test]
    fn a_message_that_ends_like_a_key_begins_still_arrives() {
        let service = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = Address {
            secure: false,
            host: "127.0.0.1".into(),
            port: service.local_addr().unwrap().port(),
            app: "live".into(),
        };
        let stand_in = "e-stand-in-for-the-key!!".to_string();
        let relay = Relay::start_as(address, &Secret::new(KEY), stand_in).unwrap();
        let mut ffmpeg = TcpStream::connect(("127.0.0.1", relay.port)).unwrap();
        let (mut service, _) = service.accept().unwrap();
        let wait = Some(Duration::from_secs(3));
        service.set_read_timeout(wait).unwrap();
        for message in [&b"publish live"[..], &b"publish live?e."[..]] {
            ffmpeg.write_all(message).unwrap();
            let mut got = vec![0; message.len()];
            service.read_exact(&mut got).unwrap();
            assert_eq!(got, message);
        }
        relay.stop();
    }

    #[test]
    fn the_service_gets_the_key_and_the_stream() {
        for is_secure in [false, true] {
            let (port, path) = (free_port(), file(if is_secure { "tls" } else { "plain" }));
            let mut server = service(port, &path);
            thread::sleep(Duration::from_millis(500));
            let (outside, seen) = spy(is_secure, port);
            let url = match is_secure {
                true => format!("rtmps://localhost:{outside}/live"),
                false => format!("rtmp://127.0.0.1:{outside}/live"),
            };
            let (live, picture, started) = start(url.clone());
            let stand_in = live.relay.stand_in.clone();
            #[cfg(target_os = "linux")]
            {
                // It takes a moment to start.
                let asked = Instant::now();
                while who_can_read(&stand_in).0 == 0 && asked.elapsed() < Duration::from_secs(3) {
                    thread::sleep(Duration::from_millis(5));
                }
                assert_eq!(who_can_read(&stand_in), (1, 0));
            }
            let phases = feed(&live, &picture, started, 0.0, 6.0);
            assert_eq!(phases, [Phase::Connecting, Phase::Live], "{is_secure}");
            let (recording, relay) = live.split();
            recording.stop(Instant::now()).unwrap();
            relay.stop();
            let _ = server.wait();
            let seen = seen.lock().unwrap();
            assert!(contains(&seen, KEY) && contains(&seen, &url));
            assert!(!contains(&seen, &stand_in));
            let length = touchstone_media::video_duration_ms(&path).unwrap();
            assert_eq!(touchstone_media::audio_tracks(&path).unwrap(), 1);
            std::fs::remove_file(&path).unwrap();
            assert!((3500..=6300).contains(&length), "{is_secure}: {length} ms");
        }
    }

    #[test]
    fn a_lost_connection_comes_back() {
        let (port, first, second) = (free_port(), file("first"), file("second"));
        let mut server = service(port, &first);
        thread::sleep(Duration::from_millis(500));
        let (outside, _) = spy(false, port);
        let (live, picture, started) = start(format!("rtmp://127.0.0.1:{outside}/live"));
        assert_eq!(
            feed(&live, &picture, started, 0.0, 4.0).last(),
            Some(&Phase::Live)
        );
        server.kill().unwrap();
        server.wait().unwrap();
        let phases = feed(&live, &picture, started, 4.0, 7.0);
        assert!(matches!(phases.last(), Some(Phase::Lost(_))), "{phases:?}");
        let mut server = service(port, &second);
        assert_eq!(
            feed(&live, &picture, started, 7.0, 14.0).last(),
            Some(&Phase::Live)
        );
        assert_eq!(live.recording.behind().lost, 0);
        let (recording, relay) = live.split();
        recording.stop(Instant::now()).unwrap();
        relay.stop();
        let _ = server.wait();
        assert!(touchstone_media::video_duration_ms(&second).unwrap() > 1500);
        std::fs::remove_file(&first).unwrap();
        std::fs::remove_file(&second).unwrap();
    }

    #[test]
    fn it_gives_up_on_a_service_that_is_not_there() {
        let (live, picture, started) = start(format!("rtmp://127.0.0.1:{}/live", free_port()));
        let phases = feed(&live, &picture, started, 0.0, 11.0);
        assert!(
            matches!(phases.last(), Some(Phase::Refused(_))),
            "{phases:?}"
        );
        let before = Instant::now();
        let (recording, relay) = live.split();
        let _ = recording.stop(Instant::now());
        relay.stop();
        assert!(before.elapsed() < Duration::from_secs(8));
    }

    /// The longest time in which nothing came in, and the most in a quarter of a second.
    fn evenness(arrivals: &Arrivals, from: Instant) -> (Duration, usize) {
        let arrivals = arrivals.lock().unwrap();
        let later: Vec<_> = arrivals.iter().filter(|(at, _)| *at > from).collect();
        let gaps = later.windows(2).map(|pair| pair[1].0 - pair[0].0);
        let quarter = Duration::from_millis(250);
        let most = later.iter().map(|(at, _)| {
            let near = later.iter().filter(|(b, _)| b >= at && *b < *at + quarter);
            near.map(|(_, count)| count).sum()
        });
        (gaps.max().unwrap(), most.max().unwrap())
    }

    #[test]
    fn it_goes_on_while_a_device_is_silent() {
        let (port, path) = (free_port(), file("gap"));
        let mut server = service(port, &path);
        thread::sleep(Duration::from_millis(500));
        let (outside, _, arrivals) = slow_spy(false, port, None);
        let (live, picture, started) = start(format!("rtmp://127.0.0.1:{outside}/live"));
        feed(&live, &picture, started, 0.0, 4.0);
        // Such as a console that changes its resolution.
        thread::sleep(Duration::from_secs(3));
        feed(&live, &picture, started, 7.0, 10.0);
        let (gap, most) = evenness(&arrivals, started + Duration::from_secs(3));
        println!("longest silence {gap:?}, most in a quarter of a second {most} bytes");
        let filled = live.recording.behind().filled;
        assert!((50..=80).contains(&filled), "{filled}");
        assert_eq!(live.relay.traffic().slow, Duration::ZERO);
        let (recording, relay) = live.split();
        recording.stop(Instant::now()).unwrap();
        relay.stop();
        let _ = server.wait();
        std::fs::remove_file(&path).unwrap();
        assert!(gap < Duration::from_millis(1300), "{gap:?}");
    }

    #[test]
    fn a_slow_connection_is_noticed() {
        let (port, path) = (free_port(), file("slow"));
        let mut server = service(port, &path);
        thread::sleep(Duration::from_millis(500));
        // Less than half of what the stream needs.
        let (outside, ..) = slow_spy(false, port, Some(50_000));
        let (live, picture, started) = start(format!("rtmp://127.0.0.1:{outside}/live"));
        feed(&live, &picture, started, 0.0, 25.0);
        let traffic = live.relay.traffic();
        println!("{traffic:?}");
        let (recording, relay) = live.split();
        let _ = recording.stop(Instant::now());
        relay.stop();
        server.kill().unwrap();
        let _ = server.wait();
        let _ = std::fs::remove_file(&path);
        assert!(traffic.slow > Duration::from_secs(2), "{traffic:?}");
    }
}
