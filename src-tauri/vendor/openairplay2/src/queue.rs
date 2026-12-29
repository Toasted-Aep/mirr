//! The sender's playback queue, read over a remote control session.
//!
//! A receiver may ask the sender to open such a session on the event channel,
//! the way a speaker does for other devices' remotes. From then on both sides
//! exchange MediaRemote messages: protobuf, each with its length in front,
//! wrapped in a `POST /command` plist and marked with a stream number. Ours go
//! out on the event channel; the sender's come in on the control connection.
//!
//! Field and type numbers are those of pyatv's `.proto` files; the way the
//! session is opened is that of shairport-sync's MediaRemote relay.

use std::collections::{HashMap, HashSet};
use std::io;
use std::time::Duration;

use log::debug;
use plist::{Dictionary, Value};
use tokio::sync::mpsc;
use tokio::time::{sleep, timeout, Instant};

use crate::events::{Event, EventSender};
use crate::remote::{binary, RemoteControl, RemoteLink};

/// The session type for MediaRemote.
const CLIENT_TYPE: &str = "1910A70F-DBC0-4242-AF95-115DB30604E1";
/// A sender refuses the session before its `RECORD`, and for a moment after.
const SETTLE: Duration = Duration::from_secs(4);
/// How often to ask for the session, each time after that wait.
const TRIES: u32 = 4;
/// How many upcoming tracks to ask for.
const LENGTH: usize = 20;
/// Covers are asked for this many at a time, in pixels of this size.
const COVERS: usize = 7;
const COVER_SIZE: u32 = 120;
/// A sender may ignore the size; anything larger than this is left out.
const MAX_COVER: usize = 1 << 19;
/// Changes come in bursts; one question after the burst is enough.
const QUIET: Duration = Duration::from_millis(400);
const REPLY_TIMEOUT: Duration = Duration::from_secs(3);

const SET_STATE: u64 = 4;
const DEVICE_INFO: u64 = 15;
const CLIENT_UPDATES_CONFIG: u64 = 16;
const PLAYBACK_QUEUE_REQUEST: u64 = 32;
const SET_NOW_PLAYING_CLIENT: u64 = 46;
const SET_NOW_PLAYING_PLAYER: u64 = 47;
const UPDATE_CONTENT_ITEM: u64 = 56;
const UPDATE_CONTENT_ITEM_ARTWORK: u64 = 57;
const SET_NOW_PLAYING: u64 = 12;
const SET_CONNECTION_STATE: u64 = 38;

/// One track of the sender's queue.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct QueueItem {
    /// The sender's identifier for this entry.
    pub id: String,
    /// Track title.
    pub title: String,
    /// Track artist.
    pub artist: String,
    /// Album title.
    pub album: String,
    /// Length, zero when unknown.
    pub duration: Duration,
    /// The cover.
    pub cover: Cover,
}

/// A track's cover, as far as the sender gave it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Cover {
    /// A small JPEG, PNG or WebP image. Empty when the sender sent none.
    pub data: Vec<u8>,
    /// Its address at the music service's own image host, or empty.
    pub url: String,
}

impl Cover {
    fn is_empty(&self) -> bool {
        self.data.is_empty() && self.url.is_empty()
    }

    fn fill(&mut self, other: &Cover) {
        if !other.data.is_empty() {
            self.data.clone_from(&other.data);
        }
        if !other.url.is_empty() {
            self.url.clone_from(&other.url);
        }
    }
}

/// What the sender said about itself in `SETUP`.
#[derive(Debug, Clone, Default)]
pub struct Sender {
    pub name: String,
    pub model: String,
    pub build: String,
    pub session: String,
    pub group: String,
    /// It takes remote control sessions from a receiver.
    pub relay: bool,
}

impl Sender {
    pub fn from_setup(setup: &Dictionary) -> Sender {
        let text = |key: &str| {
            let value = setup.get(key).and_then(Value::as_string).unwrap_or("");
            value.chars().take(120).collect::<String>()
        };
        Sender {
            name: text("name"),
            model: text("model"),
            build: text("osBuildVersion"),
            session: text("sessionCorrelationUUID"),
            group: text("groupUUID"),
            relay: setup
                .get("senderSupportsRelay")
                .and_then(Value::as_boolean)
                .unwrap_or(false),
        }
    }
}

/// A message of a stream, as it arrives from the sender. On stream 0, which no
/// sender uses, an empty one says that the host's session began anew.
pub type Incoming = (u32, Vec<u8>);

/// Describes the receiver as in `GET /info`, as part of this group.
pub type About = std::sync::Arc<dyn Fn(&str) -> Dictionary + Send + Sync>;

/// Keep the host informed about the sender's queue until the session ends.
/// Runs from the sender's `RECORD` on.
pub async fn follow(
    link: RemoteLink,
    sender: Sender,
    receiver_name: String,
    incoming: mpsc::Receiver<Incoming>,
    events: EventSender,
) {
    for stream in 1..=TRIES {
        sleep(SETTLE).await;
        let Some(remote) = link.handle() else {
            continue;
        };
        let session = Session {
            remote: &remote,
            stream,
            player: None,
        };
        match session.open(&sender, &receiver_name).await {
            Ok(code @ 200..=299) => {
                debug!("queue session -> {code}");
                return session.run(incoming, &events).await;
            }
            answer => debug!("queue session -> {answer:?}"),
        }
    }
}

struct Session<'a> {
    remote: &'a RemoteControl,
    stream: u32,
    /// The player that is playing. An app can have several, some of them
    /// empty, so a question has to name the right one.
    player: Option<Vec<u8>>,
}

impl Session<'_> {
    async fn open(&self, sender: &Sender, receiver: &str) -> io::Result<u16> {
        let mut create = Dictionary::new();
        // The misspelling is the protocol's own.
        create.insert("type".into(), "remoteConrolSessionCreate".into());
        create.insert("streamID".into(), Value::Integer(self.stream.into()));
        create.insert("clientTypeUUID".into(), CLIENT_TYPE.into());
        create.insert("clientUUID".into(), new_uuid().into());
        let code = self
            .remote
            .post(None, binary(Value::Dictionary(create)))
            .await?;
        if !(200..300).contains(&code) {
            return Ok(code);
        }
        let connected = Message::default().number(1, 2);
        // Artwork, now playing, volume, keyboard, outputs.
        let updates = (1..=5).fold(Message::default(), |m, field| {
            m.number(field, u64::from(field <= 2))
        });
        for (kind, field, body) in [
            (DEVICE_INFO, 20, speaker_info(sender, receiver)),
            (SET_CONNECTION_STATE, 42, connected),
            (CLIENT_UPDATES_CONFIG, 21, updates),
        ] {
            let code = self.send(kind, field, body, &new_uuid()).await?;
            if !(200..300).contains(&code) {
                return Ok(code);
            }
        }
        Ok(200)
    }

    async fn send(&self, kind: u64, field: u32, body: Message, id: &str) -> io::Result<u16> {
        let message = Message::default()
            .number(1, kind)
            .text(2, id)
            .bytes(field, &body.0)
            .text(85, &new_uuid());
        let mut data = Vec::new();
        varint(&mut data, message.0.len() as u64);
        data.extend_from_slice(&message.0);
        let mut params = Dictionary::new();
        params.insert("data".into(), Value::Data(data));
        let mut outer = Dictionary::new();
        outer.insert("params".into(), Value::Dictionary(params));
        self.remote
            .post(Some(self.stream), binary(Value::Dictionary(outer)))
            .await
    }

    /// Ask, and return the name the answer will carry.
    async fn ask(&self, question: &Question) -> io::Result<String> {
        let id = new_uuid();
        let range = |from: usize, length: usize| {
            Message::default()
                .number(1, from as u64)
                .number(2, length as u64)
        };
        let mut request = match question {
            // From the current track on, as the sender counts it in anyway.
            Question::Next => range(0, LENGTH + 1),
            Question::Titles(_) => Message::default(),
            Question::Covers(from) => range(*from, COVERS),
        }
        .number(3, 1);
        if let Question::Covers(_) = question {
            request = request
                .double(4, COVER_SIZE.into())
                .double(5, COVER_SIZE.into());
        }
        request = request.text(11, &id);
        if let Question::Titles(ids) = question {
            request = ids.iter().fold(request, |m, id| m.text(12, id));
        }
        if let Question::Covers(_) = question {
            request = request.number(13, 1);
        }
        if let Some(player) = &self.player {
            request = request.bytes(14, player);
        }
        self.send(PLAYBACK_QUEUE_REQUEST, 37, request, &id).await?;
        Ok(id)
    }

    async fn run(mut self, mut incoming: mpsc::Receiver<Incoming>, events: &EventSender) {
        let mut list = List::default();
        let mut asked: Option<(String, Question)> = None;
        // When to ask for the queue, and when to give up on an answer.
        let mut due: Option<Instant> = None;
        let mut deadline: Option<Instant> = None;
        loop {
            // One question at a time, and the queue itself before the rest.
            if asked.is_none() && due.is_none() {
                if let Some(question) = list.missing() {
                    match self.ask(&question).await {
                        Ok(id) => asked = Some((id, question)),
                        Err(e) if e.kind() == io::ErrorKind::TimedOut => {}
                        Err(_) => return,
                    }
                    deadline = Some(Instant::now() + REPLY_TIMEOUT);
                }
            }
            let wake = [due, deadline].into_iter().flatten().min();
            let wait = wake.map_or(Duration::from_secs(3600), |t| {
                t.saturating_duration_since(Instant::now())
            });
            let data = match timeout(wait, incoming.recv()).await {
                Ok(Some((stream, data))) if stream == self.stream => data,
                Ok(Some((0, _))) => {
                    list.shown = None;
                    due = Some(Instant::now() + QUIET);
                    continue;
                }
                Ok(Some(_)) => continue,
                Ok(None) => return,
                Err(_) if due.is_some_and(|t| t <= Instant::now()) => {
                    due = None;
                    if self.player.is_none() {
                        continue;
                    }
                    match self.ask(&Question::Next).await {
                        Ok(id) => asked = Some((id, Question::Next)),
                        Err(e) if e.kind() == io::ErrorKind::TimedOut => {}
                        Err(_) => return,
                    }
                    deadline = Some(Instant::now() + REPLY_TIMEOUT);
                    continue;
                }
                Err(_) => {
                    if deadline.is_some_and(|t| t <= Instant::now()) {
                        deadline = None;
                        asked = None;
                    }
                    continue;
                }
            };
            for message in split(&data) {
                match number(message, 1).unwrap_or(0) {
                    SET_NOW_PLAYING_PLAYER => {
                        let Some(player) = bytes(message, 51).and_then(|b| bytes(b, 1)) else {
                            continue;
                        };
                        if self.player.as_deref().map(player_of) != Some(player_of(player)) {
                            self.player = Some(player.to_vec());
                            // Another app's queue; this one may have none.
                            list.next.clear();
                            list.publish(events);
                        }
                        due = Some(Instant::now() + QUIET);
                    }
                    SET_NOW_PLAYING_CLIENT | SET_NOW_PLAYING => due = Some(Instant::now() + QUIET),
                    UPDATE_CONTENT_ITEM => {
                        list.learn(items(bytes(message, 60).unwrap_or_default(), 1));
                        list.publish(events);
                    }
                    UPDATE_CONTENT_ITEM_ARTWORK => {
                        list.learn(items(bytes(message, 61).unwrap_or_default(), 1));
                        list.publish(events);
                    }
                    SET_STATE => {
                        let state = bytes(message, 9).unwrap_or_default();
                        let queue = bytes(state, 3);
                        let about = queue.map(|q| text(q, 4)).unwrap_or_default();
                        let ours =
                            asked.take_if(|(id, _)| *id == about || *id == text(message, 2));
                        let answer = queue.map(|q| items(q, 2)).unwrap_or_default();
                        if let Some((_, question)) = ours {
                            deadline = None;
                            if let Question::Next = question {
                                // It starts with the current track.
                                list.replace(answer.into_iter().skip(1).collect());
                            } else {
                                list.learn(answer);
                            }
                            list.publish(events);
                            continue;
                        }
                        if !about.is_empty() {
                            // The answer to a question that was given up.
                            list.learn(answer);
                            list.publish(events);
                            continue;
                        }
                        let player = bytes(state, 9);
                        let known = self.player.as_deref().map(player_of);
                        // Until the sender names the player that is playing,
                        // one that takes such questions.
                        let able = bytes(state, 8).and_then(|c| number(c, 1)) == Some(1);
                        if known.is_none() && able {
                            self.player = player.map(<[u8]>::to_vec);
                            due = Some(Instant::now() + QUIET);
                        } else if known.is_some() && known == player.map(player_of) {
                            due = Some(Instant::now() + QUIET);
                        }
                    }
                    _ => {}
                }
            }
        }
    }
}

/// The tracks that come next, and what is known about them.
#[derive(Default)]
struct List {
    next: Vec<QueueItem>,
    /// What the host was told last. None is as good as an empty list.
    shown: Option<Vec<QueueItem>>,
    /// The entries whose title or cover was asked for already: each is asked
    /// for once, as a sender may have none.
    titles: HashSet<String>,
    covers: HashMap<String, Cover>,
}

impl List {
    /// A new queue. Entries keep the covers they had.
    fn replace(&mut self, next: Vec<QueueItem>) {
        self.next = next;
        self.titles.retain(|id| self.next.iter().any(|i| i.id == *id));
        self.covers.retain(|id, _| self.next.iter().any(|i| i.id == *id));
        for item in &mut self.next {
            if let Some(cover) = self.covers.get(&item.id) {
                item.cover.fill(cover);
            }
        }
    }

    /// Take in more about the entries there are.
    fn learn(&mut self, about: Vec<QueueItem>) {
        for update in about {
            for item in self.next.iter_mut().filter(|i| i.id == update.id) {
                if !update.title.is_empty() {
                    item.title.clone_from(&update.title);
                    item.artist.clone_from(&update.artist);
                    item.album.clone_from(&update.album);
                    item.duration = update.duration;
                }
                item.cover.fill(&update.cover);
                if let Some(cover) = self.covers.get_mut(&item.id) {
                    cover.fill(&update.cover);
                }
            }
        }
    }

    /// The next thing to ask about, if anything is missing.
    fn missing(&mut self) -> Option<Question> {
        let untitled: Vec<String> = self
            .next
            .iter()
            .filter(|i| i.title.is_empty() && !self.titles.contains(&i.id))
            .map(|i| i.id.clone())
            .collect();
        if !untitled.is_empty() {
            self.titles.extend(untitled.iter().cloned());
            return Some(Question::Titles(untitled));
        }
        let first = self
            .next
            .iter()
            .position(|i| i.cover.data.is_empty() && !self.covers.contains_key(&i.id))?;
        for item in self.next.iter().skip(first).take(COVERS) {
            self.covers
                .entry(item.id.clone())
                .or_insert_with(|| item.cover.clone());
        }
        Some(Question::Covers(first + 1))
    }

    /// Tell the host, if this isn't what it already shows.
    fn publish(&mut self, events: &EventSender) {
        let titled: Vec<_> = self
            .next
            .iter()
            .filter(|i| !i.title.is_empty())
            .cloned()
            .collect();
        if self.shown.as_deref().unwrap_or_default() != titled {
            debug!(
                "queue: {} next, {} with a cover",
                titled.len(),
                titled.iter().filter(|i| !i.cover.is_empty()).count()
            );
            let _ = events.send(Event::UpNext(titled.clone()));
            self.shown = Some(titled);
        }
    }
}

#[derive(Debug)]
enum Question {
    Next,
    /// The titles of these entries.
    Titles(Vec<String>),
    /// The covers of the entries from this place on.
    Covers(usize),
}

/// The app and the player a player path names.
fn player_of(path: &[u8]) -> (String, String) {
    let app = bytes(path, 2).unwrap_or_default();
    let player = bytes(path, 3).unwrap_or_default();
    (text(app, 2), text(player, 1))
}

/// The content items in this field of a message.
fn items(message: &[u8], field: u32) -> Vec<QueueItem> {
    fields(message)
        .filter(|f| f.0 == field)
        .filter_map(|f| f.1.bytes())
        .map(|item| {
            let about = bytes(item, 2).unwrap_or_default();
            QueueItem {
                id: text(item, 1),
                title: text(about, 1),
                artist: text(about, 7),
                album: text(about, 6),
                duration: double(about, 14)
                    .and_then(|s| Duration::try_from_secs_f64(s).ok())
                    .unwrap_or_default(),
                cover: Cover {
                    data: image(bytes(item, 3).unwrap_or_default()),
                    url: [80, 70]
                        .into_iter()
                        .find_map(|field| cover_url(&text(about, field)))
                        .unwrap_or_default(),
                },
            }
        })
        .collect()
}

/// An image a host can be expected to show, or nothing.
fn image(data: &[u8]) -> Vec<u8> {
    let known = [&b"\xff\xd8\xff"[..], b"\x89PNG", b"RIFF"];
    if data.len() <= MAX_COVER && known.iter().any(|k| data.starts_with(k)) {
        data.to_vec()
    } else {
        Vec::new()
    }
}

/// A cover's address, from the template or address in its metadata. Only at
/// Apple's image host: the sender's apps can put anything in there.
fn cover_url(template: &str) -> Option<String> {
    let size = COVER_SIZE.to_string();
    let url = template
        .replace("{w}", &size)
        .replace("{h}", &size)
        .replace("{c}", "bb")
        .replace("{f}", "jpg");
    let (host, path) = url.strip_prefix("https://")?.split_once('/')?;
    let plain = |s: &str, extra: &str| {
        s.chars()
            .all(|c| c.is_ascii_alphanumeric() || extra.contains(c))
    };
    (host.ends_with(".mzstatic.com") && plain(host, ".-") && plain(path, "/._-%+=,~"))
        .then_some(url)
}

/// The framed messages in a `/command` body, if it carries any.
pub fn payload(body: &[u8]) -> Option<Vec<u8>> {
    let message = Value::from_reader(io::Cursor::new(body)).ok()?;
    let params = message.as_dictionary()?.get("params")?.as_dictionary()?;
    params.get("data")?.as_data().map(<[u8]>::to_vec)
}

// What the sender is told about us. The speaker's form is the one an AirPort
// Express uses, whose field values shairport-sync documents.

fn speaker_info(sender: &Sender, receiver: &str) -> Message {
    let kind = ["iPad", "Mac"]
        .into_iter()
        .find(|k| sender.model.starts_with(k))
        .unwrap_or("iPhone");
    let class = match kind {
        "iPad" => 3,
        "Mac" => 9,
        _ => 1,
    };
    let ours = Message::default()
        .text(2, receiver)
        .text(3, "Mirr")
        .number(21, u64::MAX)
        .text(26, &sender.group)
        .text(39, "Mirr")
        .text(42, &sender.group);
    Message::default()
        .text(1, &new_uuid())
        .text(2, &sender.name)
        .text(3, kind)
        .text(4, &sender.build)
        .text(5, "com.apple.mediaremoted")
        .number(7, 1)
        .number(8, 139)
        .number(9, 1)
        .number(10, 1)
        .text(12, "com.apple.Music")
        .number(13, 1)
        .number(14, 1)
        .number(17, 3)
        .number(21, class)
        .number(22, 1)
        .number(24, 1)
        .text(26, &sender.group)
        .bytes(28, &ours.0)
        .number(29, 1)
        .number(30, 0)
        .text(31, "com.apple.podcasts")
        .text(32, &sender.session)
        .number(37, 0)
        .number(38, 1)
        .text(39, &sender.model)
        .number(40, 0)
        .text(42, &sender.group)
        .text(43, "com.apple.iBooks")
        .number(45, 1)
        .number(46, 1)
        .number(47, 2)
        .number(49, 1)
        .number(51, 0)
        .number(55, 1)
        .number(58, 1)
}

fn new_uuid() -> String {
    uuid::Uuid::new_v4().to_string().to_uppercase()
}

/// A protobuf message being written.
#[derive(Default)]
struct Message(Vec<u8>);

impl Message {
    fn number(mut self, field: u32, value: u64) -> Self {
        varint(&mut self.0, u64::from(field) << 3);
        varint(&mut self.0, value);
        self
    }

    fn bytes(mut self, field: u32, value: &[u8]) -> Self {
        varint(&mut self.0, u64::from(field) << 3 | 2);
        varint(&mut self.0, value.len() as u64);
        self.0.extend_from_slice(value);
        self
    }

    fn double(mut self, field: u32, value: f64) -> Self {
        varint(&mut self.0, u64::from(field) << 3 | 1);
        self.0.extend_from_slice(&value.to_le_bytes());
        self
    }

    /// Empty text is left out: an unknown value, not an empty one.
    fn text(self, field: u32, value: &str) -> Self {
        if value.is_empty() {
            return self;
        }
        self.bytes(field, value.as_bytes())
    }
}

fn varint(out: &mut Vec<u8>, mut value: u64) {
    while value > 0x7f {
        out.push(value as u8 | 0x80);
        value >>= 7;
    }
    out.push(value as u8);
}

#[derive(Clone, Copy)]
enum Field<'a> {
    Number(u64),
    Double(f64),
    Bytes(&'a [u8]),
    Other,
}

impl<'a> Field<'a> {
    fn bytes(self) -> Option<&'a [u8]> {
        match self {
            Field::Bytes(b) => Some(b),
            _ => None,
        }
    }
}

fn read_varint(data: &mut &[u8]) -> Option<u64> {
    let mut value = 0u64;
    for shift in (0..70).step_by(7) {
        let (&byte, rest) = data.split_first()?;
        *data = rest;
        value |= u64::from(byte & 0x7f).checked_shl(shift).unwrap_or(0);
        if byte & 0x80 == 0 {
            return Some(value);
        }
    }
    None
}

fn take<'a>(data: &mut &'a [u8], length: usize) -> Option<&'a [u8]> {
    let taken = data.get(..length)?;
    *data = &data[length..];
    Some(taken)
}

/// The fields of a message, up to the first thing that doesn't read as one.
fn fields(mut data: &[u8]) -> impl Iterator<Item = (u32, Field<'_>)> {
    std::iter::from_fn(move || {
        let tag = read_varint(&mut data)?;
        let value = match tag & 7 {
            0 => Field::Number(read_varint(&mut data)?),
            1 => Field::Double(f64::from_le_bytes(take(&mut data, 8)?.try_into().ok()?)),
            2 => {
                let length = usize::try_from(read_varint(&mut data)?).ok()?;
                Field::Bytes(take(&mut data, length)?)
            }
            5 => {
                take(&mut data, 4)?;
                Field::Other
            }
            _ => return None,
        };
        Some((u32::try_from(tag >> 3).ok()?, value))
    })
}

fn split(mut data: &[u8]) -> Vec<&[u8]> {
    // A lone message may come without its length; it then starts with its
    // type field, and no message is as short as that byte would say.
    if data.first() == Some(&0x08) {
        return vec![data];
    }
    let mut messages = Vec::new();
    while !data.is_empty() {
        let Some(message) = read_varint(&mut data)
            .and_then(|l| usize::try_from(l).ok())
            .and_then(|l| take(&mut data, l))
        else {
            break;
        };
        messages.push(message);
    }
    messages
}

fn number(data: &[u8], field: u32) -> Option<u64> {
    fields(data).find_map(|(f, v)| match v {
        Field::Number(n) if f == field => Some(n),
        _ => None,
    })
}

fn double(data: &[u8], field: u32) -> Option<f64> {
    fields(data).find_map(|(f, v)| match v {
        Field::Double(n) if f == field => Some(n),
        _ => None,
    })
}

fn bytes(data: &[u8], field: u32) -> Option<&[u8]> {
    fields(data).find_map(|(f, v)| if f == field { v.bytes() } else { None })
}

fn text(data: &[u8], field: u32) -> String {
    String::from_utf8_lossy(bytes(data, field).unwrap_or_default()).into_owned()
}
