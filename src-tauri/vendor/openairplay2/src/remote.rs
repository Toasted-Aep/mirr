//! Transport commands back to the sender, over the session's event channel.
//!
//! The sender opens this TCP connection right after `SETUP` phase 1. Requests
//! on it run the other way round: the receiver asks, the sender answers. It
//! is encrypted like the control channel, with its own keys. A command is
//! `POST /command` with a binary plist naming one of MediaRemote's commands
//! by number.
//!
//! Commands are typed all the way to the plist. The only text among them is
//! the identifier of a queue entry, which came from the sender itself.

use std::io;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use log::{debug, warn};
use plist::{Dictionary, Uid, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, oneshot};
use tokio::time::Instant;

use crate::cipher::{event_channel_ciphers, Decryptor, Encryptor};
use crate::events::{Event, EventSender};

/// How long the sender gets to answer one command.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(2);
/// Ceiling on one message from the sender; answers are a few hundred bytes.
const MAX_MESSAGE: usize = 256 * 1024;

/// What the sender's player can be asked to do.
#[derive(Clone, PartialEq)]
pub enum RemoteCommand {
    /// Resume playback.
    Play,
    /// Pause playback.
    Pause,
    /// Skip to the next track.
    NextTrack,
    /// Go back: the sender decides between restarting and the previous track.
    PreviousTrack,
    /// Continue from this position in the current track.
    SeekTo(Duration),
    /// Go straight to an entry of the player's queue, by its
    /// [`QueueItem::id`](crate::QueueItem::id).
    PlayQueued(String),
}

impl std::fmt::Debug for RemoteCommand {
    /// For logs: a queue entry's identifier stays out of them.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RemoteCommand::Play => f.write_str("Play"),
            RemoteCommand::Pause => f.write_str("Pause"),
            RemoteCommand::NextTrack => f.write_str("NextTrack"),
            RemoteCommand::PreviousTrack => f.write_str("PreviousTrack"),
            RemoteCommand::SeekTo(position) => write!(f, "SeekTo({position:?})"),
            RemoteCommand::PlayQueued(_) => f.write_str("PlayQueued"),
        }
    }
}

impl RemoteCommand {
    /// MediaRemote's number for the command, as also listed in
    /// [`Event::SupportedCommands`].
    pub const fn number(&self) -> u32 {
        match self {
            RemoteCommand::Play => 0,
            RemoteCommand::Pause => 1,
            RemoteCommand::NextTrack => 4,
            RemoteCommand::PreviousTrack => 5,
            RemoteCommand::SeekTo(_) => 24,
            RemoteCommand::PlayQueued(_) => 131,
        }
    }

    fn body(&self, group: Option<&str>) -> Vec<u8> {
        let mut params = Dictionary::new();
        if let Some(group) = group {
            params.insert(
                "kMRMediaRemoteOptionDestinationDeviceUIDs".into(),
                Value::Data(archived_strings(&[group])),
            );
        }
        if let RemoteCommand::SeekTo(position) = self {
            params.insert(
                "kMRMediaRemoteOptionPlaybackPosition".into(),
                Value::Real(position.as_secs_f64()),
            );
        }
        if let RemoteCommand::PlayQueued(id) = self {
            params.insert(
                "kMRMediaRemoteOptionContentItemID".into(),
                id.as_str().into(),
            );
        }
        let mut dict = Dictionary::new();
        dict.insert("type".into(), "sendMediaRemoteCommand".into());
        dict.insert(
            "modernMediaRemoteCommand".into(),
            Value::Integer(self.number().into()),
        );
        if !params.is_empty() {
            dict.insert("params".into(), Value::Dictionary(params));
        }
        binary(Value::Dictionary(dict))
    }
}

/// One `POST /command` to the sender.
#[derive(Debug)]
enum Request {
    Command(RemoteCommand),
    /// A finished plist, for one of the session's remote control streams.
    Message { stream: Option<u32>, body: Vec<u8> },
}

/// A handle for sending commands to the connected sender. Cheap to clone;
/// it stops working when the session's event channel closes.
#[derive(Debug, Clone)]
pub struct RemoteControl {
    calls: mpsc::Sender<Call>,
}

#[derive(Debug)]
struct Call {
    request: Request,
    answer: oneshot::Sender<io::Result<u16>>,
}

impl RemoteControl {
    /// Send one command and return the status code the sender answered with.
    /// A 2xx means it took the command, not that its app acted on it.
    pub async fn send(&self, command: RemoteCommand) -> io::Result<u16> {
        self.call(Request::Command(command)).await
    }

    pub(crate) async fn post(&self, stream: Option<u32>, body: Vec<u8>) -> io::Result<u16> {
        self.call(Request::Message { stream, body }).await
    }

    async fn call(&self, request: Request) -> io::Result<u16> {
        let (answer, reply) = oneshot::channel();
        self.calls
            .send(Call { request, answer })
            .await
            .map_err(|_| closed())?;
        reply.await.map_err(|_| closed())?
    }

    /// True once the event channel is gone.
    pub fn is_closed(&self) -> bool {
        self.calls.is_closed()
    }
}

impl PartialEq for RemoteControl {
    fn eq(&self, other: &Self) -> bool {
        self.calls.same_channel(&other.calls)
    }
}

/// Tells the host about the handle, but only while a session is active: the
/// event channel usually connects before the stream exists.
#[derive(Clone)]
pub struct RemoteLink {
    events: EventSender,
    state: Arc<Mutex<(bool, Option<RemoteControl>)>>,
}

impl RemoteLink {
    pub fn new(events: EventSender) -> RemoteLink {
        RemoteLink {
            events,
            state: Arc::default(),
        }
    }

    pub fn session(&self, active: bool) {
        let mut state = self.state.lock().unwrap();
        state.0 = active;
        if let (true, Some(remote)) = (active, &state.1) {
            let _ = self.events.send(Event::Remote(remote.clone()));
        }
    }

    fn opened(&self, remote: RemoteControl) {
        let mut state = self.state.lock().unwrap();
        if state.0 {
            let _ = self.events.send(Event::Remote(remote.clone()));
        }
        state.1 = Some(remote);
    }

    /// The open handle, whether or not a stream has started.
    pub fn handle(&self) -> Option<RemoteControl> {
        self.state.lock().unwrap().1.clone()
    }

    fn closed(&self) {
        let mut state = self.state.lock().unwrap();
        if let (true, Some(remote)) = (state.0, state.1.take()) {
            let _ = self.events.send(Event::Remote(remote));
        }
    }
}

/// Accept the sender's event channel and carry commands over it. Without a
/// pairing secret, or once the encryption breaks, it is only drained: the
/// open connection is what keeps the AirPlay session healthy.
pub async fn event_channel(
    listener: TcpListener,
    secret: Option<Vec<u8>>,
    group: Option<String>,
    link: RemoteLink,
) {
    let Ok((stream, peer)) = listener.accept().await else {
        return;
    };
    debug!("event channel connected from {peer}");
    stream.set_nodelay(true).ok();
    let Some(secret) = secret else {
        return drain(stream).await;
    };
    let (enc, dec) = event_channel_ciphers(&secret);
    let mut channel = Channel {
        stream,
        enc,
        dec,
        group,
        cipher: Vec::new(),
        plain: Vec::new(),
        cseq: 0,
        late: 0,
    };
    let (calls, mut queue) = mpsc::channel::<Call>(8);
    link.opened(RemoteControl { calls });
    let end = loop {
        tokio::select! {
            call = queue.recv() => {
                // The link keeps a sender alive, so this is always Some.
                let Some(call) = call else { return };
                let result = channel.ask(&call.request).await;
                let fatal = match &result {
                    Err(e) if e.kind() != io::ErrorKind::TimedOut => Some(e.to_string()),
                    _ => None,
                };
                if let Request::Command(command) = &call.request {
                    debug!("event channel: {command:?} -> {result:?}");
                }
                let _ = call.answer.send(result);
                if let Some(e) = fatal { break e }
            }
            read = channel.read() => {
                if let Err(e) = read { break e.to_string() }
                while let Ok(Some(status)) = channel.next_message() {
                    if status.is_some() {
                        channel.late = channel.late.saturating_sub(1);
                    }
                }
            }
        }
    };
    warn!("event channel: no more commands ({end})");
    drop(queue);
    link.closed();
    drain(channel.stream).await;
}

struct Channel {
    stream: TcpStream,
    enc: Encryptor,
    dec: Decryptor,
    group: Option<String>,
    /// Received but not yet decrypted / not yet parsed.
    cipher: Vec<u8>,
    plain: Vec<u8>,
    cseq: u64,
    /// Answers still owed to commands that timed out. Answers come in order,
    /// so this many are skipped before one belongs to a newer command.
    late: usize,
}

impl Channel {
    async fn ask(&mut self, request: &Request) -> io::Result<u16> {
        let (stream, body) = match request {
            Request::Command(command) => (None, command.body(self.group.as_deref())),
            Request::Message { stream, body } => (*stream, body.clone()),
        };
        let stream = stream.map_or(String::new(), |n| format!("X-Apple-StreamID: {n}\r\n"));
        self.cseq += 1;
        let mut request = format!(
            "POST /command RTSP/1.0\r\nCSeq: {}\r\n{stream}Content-Type: {}\r\nContent-Length: {}\r\n\r\n",
            self.cseq,
            crate::server::INFO_CONTENT_TYPE,
            body.len()
        )
        .into_bytes();
        request.extend_from_slice(&body);
        let framed = self.enc.encrypt(&request);
        let deadline = Instant::now() + ANSWER_TIMEOUT;
        // A half-written block would desynchronise the cipher: not a timeout
        // to recover from, so it is reported as a broken channel.
        tokio::time::timeout_at(deadline, self.stream.write_all(&framed))
            .await
            .map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "command not sent"))??;
        loop {
            while let Some(status) = self.next_message()? {
                match status {
                    Some(_) if self.late > 0 => self.late -= 1,
                    Some(code) => return Ok(code),
                    None => {}
                }
            }
            match tokio::time::timeout_at(deadline, self.read()).await {
                Ok(read) => read?,
                Err(_) => {
                    self.late += 1;
                    return Err(io::Error::new(io::ErrorKind::TimedOut, "no answer"));
                }
            }
        }
    }

    /// Read and decrypt whatever has arrived. Cancel-safe.
    async fn read(&mut self) -> io::Result<()> {
        if self.stream.read_buf(&mut self.cipher).await? == 0 {
            return Err(closed());
        }
        let (plain, used) = self
            .dec
            .decrypt_available(&self.cipher)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "cannot decrypt"))?;
        self.cipher.drain(..used);
        self.plain.extend_from_slice(&plain);
        if self.cipher.len() + self.plain.len() > MAX_MESSAGE {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "too much data"));
        }
        Ok(())
    }

    /// Take one complete message off the front. The inner value is its status
    /// code, or `None` when it isn't a response.
    fn next_message(&mut self) -> io::Result<Option<Option<u16>>> {
        let Some(head) = self.plain.windows(4).position(|w| w == b"\r\n\r\n") else {
            return Ok(None);
        };
        let text = String::from_utf8_lossy(&self.plain[..head]).into_owned();
        let mut lines = text.split("\r\n");
        let first = lines.next().unwrap_or("");
        let length = lines
            .filter_map(|l| l.split_once(':'))
            .find(|(k, _)| k.trim().eq_ignore_ascii_case("Content-Length"))
            .map_or(Ok(0), |(_, v)| v.trim().parse::<usize>())
            .ok()
            .filter(|n| *n <= MAX_MESSAGE)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "bad Content-Length"))?;
        let end = head + 4 + length;
        if self.plain.len() < end {
            return Ok(None);
        }
        let is_response = first.starts_with("RTSP/") || first.starts_with("HTTP/");
        self.plain.drain(..end);
        Ok(Some(
            is_response
                .then(|| first.split(' ').nth(1)?.parse().ok())
                .flatten(),
        ))
    }
}

async fn drain(mut stream: TcpStream) {
    let mut buf = [0u8; 4096];
    while matches!(stream.read(&mut buf).await, Ok(n) if n > 0) {}
}

/// The commands the sender's current player offers, from an
/// `updateMRSupportedCommands` body. `None` if this isn't one, or lists
/// nothing readable.
pub fn supported_commands(body: &[u8]) -> Option<Vec<u32>> {
    let message = Value::from_reader(io::Cursor::new(body)).ok()?;
    let message = message.as_dictionary()?;
    if message.get("type")?.as_string()? != "updateMRSupportedCommands" {
        return None;
    }
    let list = message.get("params").or_else(|| message.get("value"))?;
    let mut found = Vec::new();
    collect(list, 0, &mut found);
    if found.is_empty() {
        return None;
    }
    let mut enabled: Vec<u32> = found.iter().filter(|c| c.1).map(|c| c.0).collect();
    enabled.sort_unstable();
    enabled.dedup();
    Some(enabled)
}

/// The entries sit in nested arrays and dictionaries, some of them serialised
/// as plists of their own; walk them all for command entries.
fn collect(value: &Value, depth: u8, found: &mut Vec<(u32, bool)>) {
    if depth > 6 || found.len() > 512 {
        return;
    }
    match value {
        Value::Array(items) => items.iter().for_each(|v| collect(v, depth + 1, found)),
        Value::Data(bytes) => {
            if let Ok(inner) = Value::from_reader(io::Cursor::new(bytes)) {
                collect(&inner, depth + 1, found);
            }
        }
        Value::Dictionary(dict) => {
            let number = dict
                .get("kCommandInfoCommandKey")
                .and_then(Value::as_unsigned_integer)
                .and_then(|n| u32::try_from(n).ok());
            match number {
                Some(number) => {
                    let enabled = dict.get("kCommandInfoEnabledKey").is_none_or(|v| {
                        v.as_boolean()
                            .unwrap_or_else(|| v.as_unsigned_integer() != Some(0))
                    });
                    found.push((number, enabled));
                }
                None => dict.values().for_each(|v| collect(v, depth + 1, found)),
            }
        }
        _ => {}
    }
}

/// An `NSKeyedArchiver` archive of a mutable array of strings, the form the
/// sender expects its device list in.
fn archived_strings(strings: &[&str]) -> Vec<u8> {
    let class = strings.len() as u64 + 2;
    let mut array = Dictionary::new();
    array.insert(
        "NS.objects".into(),
        Value::Array((2..class).map(|i| Value::Uid(Uid::new(i))).collect()),
    );
    array.insert("$class".into(), Value::Uid(Uid::new(class)));
    let names = ["NSMutableArray", "NSArray", "NSObject"];
    let mut class = Dictionary::new();
    class.insert("$classname".into(), names[0].into());
    class.insert(
        "$classes".into(),
        Value::Array(names.iter().map(|n| (*n).into()).collect()),
    );
    let mut objects: Vec<Value> = vec!["$null".into(), Value::Dictionary(array)];
    objects.extend(strings.iter().map(|s| Value::from(*s)));
    objects.push(Value::Dictionary(class));
    let mut top = Dictionary::new();
    top.insert("root".into(), Value::Uid(Uid::new(1)));
    let mut archive = Dictionary::new();
    archive.insert("$version".into(), Value::Integer(100_000u64.into()));
    archive.insert("$archiver".into(), "NSKeyedArchiver".into());
    archive.insert("$top".into(), Value::Dictionary(top));
    archive.insert("$objects".into(), Value::Array(objects));
    binary(Value::Dictionary(archive))
}

pub(crate) fn binary(value: Value) -> Vec<u8> {
    let mut buf = Vec::new();
    value
        .to_writer_binary(&mut buf)
        .expect("in-memory binary plist serialization cannot fail");
    buf
}

fn closed() -> io::Error {
    io::Error::new(
        io::ErrorKind::NotConnected,
        "the sender's event channel is closed",
    )
}
