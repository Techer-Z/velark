//! Hosting, entering and finding rooms, with the devices of this computer. What a program
//! with a window and one for the terminal have in common.
use crate::{
    chat::{Failure, News, Tell, Visit, Voices, Wish, join, listen, serve},
    device,
    door::{self, Door, NoDoor, Way},
    invite::{self, Invite},
    nearby::{self, Known, Room},
    reach,
};
use std::{
    collections::HashMap,
    future::Future,
    net::{Ipv4Addr, SocketAddr},
    path::Path,
    pin::pin,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::{
    net::UdpSocket,
    sync::mpsc::{self, Receiver},
    task::JoinHandle,
    time::sleep,
};
use velark_kit::{Node, PublicKey, key_to_text, stored_identity};
use velark_portmap::{Error, Event, Mapping};

/// How long `find` waits for answers.
const SEARCH: Duration = Duration::from_millis(1500);
/// How long the router keeps the port if we crash. Renewed while we run.
const LEASE: Duration = Duration::from_secs(20 * 60);
/// Some routers let us in at once. Only if not, the user has to do something.
const BEFORE_KNOCKING: Duration = Duration::from_secs(3);

/// Parts of the names of the devices to use, or nothing for the usual ones.
#[derive(Debug, Clone, Default)]
pub struct Devices {
    pub mic: Option<String>,
    pub speakers: Option<String>,
    /// Send what the microphone hears as it is, without cleaning it.
    pub raw: bool,
    /// Send only while a key is held: see `Wish::Talk`.
    pub push_to_talk: bool,
    /// How loud to play people from the start, by name: see `Visit::volumes`.
    pub volumes: HashMap<String, f32>,
}

/// A room of our own.
pub struct Opening<'a> {
    pub addr: SocketAddr,
    /// Where the key of the room is kept, so that an invite works again tomorrow.
    pub key_file: &'a Path,
    /// Ask the router to let friends elsewhere in.
    pub internet: bool,
    /// Under which name others in this network find it. `Some(None)` makes one up.
    pub nearby: Option<Option<&'a str>>,
}

/// Why the router would not do it, and what the user can do.
fn why_not(error: &Error, port: u16) -> String {
    let advice = match error {
        Error::NotPublic(_) => {
            "Your provider or a second router stands in between. Ask the provider for a public \
             address, forward the port on both routers, or let a friend host the room."
        }
        Error::NoRouter => {
            "Turn on UPnP, NAT-PMP or PCP in the router's settings, or forward the port there \
             by hand."
        }
        Error::OnlyPermanent => {
            "That would stay open after a crash, so nothing was changed. Forward the port in \
             the router's settings by hand."
        }
        _ => "Forward the port in the router's settings by hand.",
    };
    format!(
        "* not reachable from the internet: {error}.\n  {advice}\n  The port is UDP {port}. \
         The room works in your own network."
    )
}

fn note(tell: &Tell, text: impl Into<String>) {
    tell(News::Note(text.into()));
}

fn invite(addrs: Vec<SocketAddr>, key: &PublicKey, anywhere: bool) -> News {
    let invite = Invite {
        addrs,
        key: *key,
        door: None,
    }
    .to_text();
    News::Invite { invite, anywhere }
}

/// `own` come first, for friends who are at home with us.
fn invite_for_all(own: &[SocketAddr], at: SocketAddr, key: &PublicKey) -> News {
    let mut addrs = own.to_vec();
    addrs.truncate(invite::MOST - 1);
    addrs.push(at);
    invite(addrs, key, true)
}

/// For friends elsewhere who have to be let in one by one.
fn invite_to_door(own: &[SocketAddr], at: SocketAddr, key: &PublicKey) -> News {
    let invite = Invite {
        addrs: own.to_vec(),
        key: *key,
        door: Some(at),
    };
    News::Door {
        invite: invite.to_text(),
    }
}

/// Take the codes of friends out of the wishes, also if one is typed as if to say it.
fn take_codes(
    mut wishes: Receiver<Wish>,
    knocks: mpsc::Sender<SocketAddr>,
    tell: Tell,
) -> Receiver<Wish> {
    let (others, rest) = mpsc::channel(8);
    tokio::spawn(async move {
        while let Some(wish) = wishes.recv().await {
            let code = match &wish {
                Wish::LetIn(text) => Some(invite::read_code(text)),
                Wish::Say(text) if !text.trim().contains(char::is_whitespace) => {
                    invite::read_code(text).map(Some)
                }
                _ => None,
            };
            let Some(code) = code else {
                if others.send(wish).await.is_err() {
                    break;
                }
                continue;
            };
            let text = match code.filter(|at| door::can_be_a_friend(*at)) {
                None => "* that is not a whole code. Ask your friend to copy it again",
                Some(at) if knocks.send(at).await.is_ok() => {
                    "* letting them in. That takes a few seconds"
                }
                Some(_) => "* that code is not needed, or this room is not open to the internet",
            };
            note(&tell, text);
        }
    });
    rest
}

/// Run `work` with a door for friends elsewhere, since the router did not forward the port
/// for the reason `why`.
async fn with_door(
    port: u16,
    own: &[SocketAddr],
    key: PublicKey,
    why: &Error,
    knocks: Receiver<SocketAddr>,
    tell: &Tell,
) -> NoDoor {
    note(
        tell,
        format!(
            "* your router did not forward the port ({why}). Trying another way: asking \
             public servers which address you have ..."
        ),
    );
    let door = match Door::open(port.saturating_add(1)).await {
        Ok(door) => door,
        Err(e) => return e,
    };
    tell(invite_to_door(own, door.public, &key));
    let room = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let moved = |at| tell(invite_to_door(own, at, &key));
    door.host(room, knocks, moved).await;
    NoDoor::Silent
}

/// Run `work` with `port` forwarded on the router. It starts at once, and the forward goes
/// when it ends or on Ctrl+C. If there can be none, `work` runs without it.
async fn with_internet(
    port: u16,
    own: &[SocketAddr],
    key: PublicKey,
    knocks: Option<Receiver<SocketAddr>>,
    tell: Tell,
    work: impl Future<Output = Result<(), Failure>>,
) -> Result<(), Failure> {
    let (mut stop, mut work) = (pin!(tokio::signal::ctrl_c()), pin!(work));
    note(&tell, "* asking your router to forward the port ...");
    let mut opening = pin!(velark_portmap::open(port, port, LEASE));
    let (opened, done) = tokio::select! {
        opened = &mut opening => (opened, None),
        // Let it finish, so that what it makes can be removed.
        done = &mut work => (opening.await, Some(done)),
        _ = &mut stop => (opening.await, Some(Ok(()))),
    };
    let mut mapping = match (opened, done) {
        (Ok(mapping), None) => mapping,
        (Ok(mapping), Some(done)) => {
            removed(mapping, &tell).await;
            return done;
        }
        (Err(_), Some(done)) => return done,
        (Err(e), None) => {
            let other_way = async {
                if let Some(knocks) = knocks {
                    let no = with_door(port, own, key, &e, knocks, &tell).await;
                    note(&tell, format!("* that did not work either: {no}."));
                }
                note(&tell, why_not(&e, port));
                std::future::pending::<()>().await;
            };
            // Having listened for Ctrl+C once, it no longer ends the program by itself.
            return tokio::select! {
                done = work => done,
                _ = &mut stop => Ok(()),
                () = other_way => Ok(()),
            };
        }
    };
    // Nobody needs a code now.
    drop(knocks);
    note(
        &tell,
        format!(
            "* your router forwards UDP port {} to this computer, by {}",
            mapping.external().port(),
            mapping.protocol()
        ),
    );
    tell(invite_for_all(own, mapping.external(), &key));
    note(
        &tell,
        "* whoever has that invite can enter. Leaving closes the port again.",
    );
    let done = loop {
        tokio::select! {
            done = &mut work => break done,
            _ = &mut stop => break Ok(()),
            Some(event) = mapping.next_event() => match event {
                Event::Changed(at) | Event::Recovered(at) => tell(invite_for_all(own, at, &key)),
                Event::Failed(e) => note(&tell, format!(
                    "* the router did not renew the port: {e}. Trying again."
                )),
            },
        }
    };
    removed(mapping, &tell).await;
    done
}

async fn removed(mapping: Mapping, tell: &Tell) {
    let text = match mapping.close().await {
        Ok(()) => "* the port on your router is closed again".into(),
        Err(e) => format!(
            "* could not close the port on your router: {e}. It closes by itself in {} \
             minutes at most.",
            LEASE.as_secs() / 60
        ),
    };
    note(tell, text);
}

/// Answer `find` until the task is aborted. The room works without, so failing only warns.
async fn show_nearby(
    port: u16,
    key: PublicKey,
    name: Option<&str>,
    tell: &Tell,
) -> Option<JoinHandle<()>> {
    let code = nearby::code(&key);
    // Not the name of the computer, which often is that of its owner. Part of the code keeps
    // two such rooms apart.
    let name = name.map_or_else(|| format!("room-{}", &code[..4]), str::to_owned);
    match UdpSocket::bind(("0.0.0.0", nearby::PORT)).await {
        Ok(socket) => {
            tell(News::Findable {
                name: name.clone(),
                code,
            });
            Some(tokio::spawn(nearby::answer(socket, port, key, name)))
        }
        Err(e) => {
            note(
                tell,
                format!(
                    "* `find` will not show this room: {e}. Is another room open on this \
                     computer?"
                ),
            );
            None
        }
    }
}

/// Stops the task when the room ends, however it ends.
pub(crate) struct Until(pub(crate) Option<JoinHandle<()>>);
impl Drop for Until {
    fn drop(&mut self) {
        if let Some(task) = &self.0 {
            task.abort();
        }
    }
}

/// Open a room and run `work` in it, which gets the server, its key and its address here.
async fn with_room<W: Future<Output = Result<(), Failure>>>(
    opening: Opening<'_>,
    knocks: Option<Receiver<SocketAddr>>,
    tell: Tell,
    work: impl FnOnce(Node, PublicKey, SocketAddr) -> W,
) -> Result<(), Failure> {
    let Opening {
        addr,
        key_file,
        internet,
        nearby,
    } = opening;
    if (internet || nearby.is_some()) && addr.ip().is_loopback() {
        return Err("--internet and --nearby need an address that others can reach".into());
    }
    let identity = stored_identity(key_file).map_err(|e| format!("{}: {e}", key_file.display()))?;
    let key = identity.public();
    let node = listen(addr, identity).await?;
    let here = node.local_addr();
    let ips = match addr.ip() {
        ip if ip.is_unspecified() => reach::own_addresses(ip.is_ipv6()),
        ip => vec![ip],
    };
    let port = here.port();
    let own: Vec<_> = ips.iter().map(|&ip| SocketAddr::new(ip, port)).collect();
    if own.is_empty() {
        tell(News::NoNetwork {
            port,
            key: key_to_text(&key),
        });
    } else {
        tell(invite(own.clone(), &key, false));
    }
    let _shown = Until(match nearby {
        Some(name) => show_nearby(port, key, name, &tell).await,
        None => None,
    });
    let work = work(node, key, here);
    if internet {
        with_internet(port, &own, key, knocks, tell, work).await
    } else {
        work.await
    }
}

/// Open a room and talk in it as `name`.
pub async fn host(
    opening: Opening<'_>,
    name: &str,
    devices: &Devices,
    wishes: Receiver<Wish>,
    tell: Tell,
) -> Result<(), Failure> {
    let news = tell.clone();
    let (knocks, knocked) = mpsc::channel(8);
    let wishes = take_codes(wishes, knocks, tell.clone());
    with_room(
        opening,
        Some(knocked),
        tell,
        async move |node, key, here| {
            // The client tells who comes and goes.
            let _room = Until(Some(tokio::spawn(async move {
                let _ = serve(node, Arc::new(|_| {})).await;
            })));
            let here = [SocketAddr::from(([127, 0, 0, 1], here.port()))];
            let visit = Visit {
                addrs: &here,
                door: None,
                key,
                name,
                raw: devices.raw,
                push_to_talk: devices.push_to_talk,
                volumes: devices.volumes.clone(),
            };
            talk(visit, devices, wishes, news, || {}).await
        },
    )
    .await
}

/// Only the room, for a computer on which nobody talks.
pub async fn run(opening: Opening<'_>, tell: Tell) -> Result<(), Failure> {
    let news = tell.clone();
    let say = Arc::new(move |line| news(News::Note(line)));
    with_room(opening, None, tell, |node, _, _| serve(node, say)).await
}

/// The rooms in this network that want to be found.
pub async fn find() -> Result<Vec<Room>, Failure> {
    let socket = UdpSocket::bind("0.0.0.0:0").await?;
    socket.set_broadcast(true)?;
    let targets = nearby::broadcast_targets(&reach::own_addresses(false));
    Ok(nearby::find(&socket, &targets, SEARCH).await?)
}

/// The rooms that `known_file` remembers from earlier visits.
pub fn known(known_file: &Path) -> Result<Known, Failure> {
    Ok(nearby::recall(known_file).map_err(|e| format!("{}: {e}", known_file.display()))?)
}

/// Enter a room that `find` found, and remember its key once it has proven it. Whether it is
/// the right one has to be settled before, see `nearby::vouched`: the microphone goes on.
pub async fn enter_nearby(
    room: &Room,
    known_file: &Path,
    name: &str,
    devices: &Devices,
    wishes: Receiver<Wish>,
    tell: Tell,
) -> Result<(), Failure> {
    let visit = Visit {
        addrs: &room.addrs,
        door: None,
        key: room.key,
        name,
        raw: devices.raw,
        push_to_talk: devices.push_to_talk,
        volumes: devices.volumes.clone(),
    };
    let news = tell.clone();
    let entered = || {
        if let Err(e) = nearby::remember(known_file, &room.name, &room.key) {
            note(
                &news,
                format!("* could not remember the key of this room: {e}"),
            );
        }
    };
    talk(visit, devices, wishes, tell, entered).await
}

/// Enter the room of this invite.
pub async fn enter(
    invite: &Invite,
    name: &str,
    devices: &Devices,
    wishes: Receiver<Wish>,
    tell: Tell,
) -> Result<(), Failure> {
    let outside = Arc::new(AtomicBool::new(true));
    let knock: Tell = {
        let (outside, tell) = (outside.clone(), tell.clone());
        Arc::new(move |news| {
            if outside.load(Ordering::Relaxed) {
                tell(news);
            }
        })
    };
    let (mut way, mut why) = (None, None);
    if let Some(room) = invite.door {
        note(
            &tell,
            "* asking public servers which address you have, so that your friend can let you in ...",
        );
        let moved = knock.clone();
        let moved = move |at| moved(News::Knock(invite::code(at)));
        match Way::to(room, moved).await {
            Ok(open) => way = Some(open),
            Err(e) => why = Some(e),
        }
    }
    let _telling = Until(way.as_ref().map(|way| {
        let code = invite::code(way.public);
        tokio::spawn(async move {
            sleep(BEFORE_KNOCKING).await;
            knock(News::Knock(code));
        })
    }));
    let visit = Visit {
        addrs: &invite.addrs,
        door: way.as_ref().map(|way| way.dial),
        key: invite.key,
        name,
        raw: devices.raw,
        push_to_talk: devices.push_to_talk,
        volumes: devices.volumes.clone(),
    };
    let entered = || outside.store(false, Ordering::Relaxed);
    let done = talk(visit, devices, wishes, tell, entered).await;
    match (done, why) {
        (Err(e), Some(why)) => Err(format!(
            "{e}\nYour friend cannot let you in from elsewhere either: {why}. Try another \
             network, or open the room yourself."
        )
        .into()),
        (done, _) => done,
    }
}

/// Join with the devices of this computer. Works without either of them. `entered` is called
/// once we are in.
async fn talk(
    visit: Visit<'_>,
    wanted: &Devices,
    wishes: Receiver<Wish>,
    tell: Tell,
    entered: impl FnOnce(),
) -> Result<(), Failure> {
    let voices = Voices::default();
    let mut open = vec![];
    let ready = || {
        entered();
        match device::play(voices.clone(), wanted.speakers.as_deref(), &tell) {
            Ok(stream) => open.push(stream),
            Err(e) => note(&tell, format!("* no speakers, you will hear nothing: {e}")),
        }
        let (frames, mic) = mpsc::channel(8);
        match device::record(frames, wanted.mic.as_deref(), &tell) {
            Ok(stream) => {
                open.push(stream);
                tell(News::Microphone(true));
                Some(mic)
            }
            Err(e) => {
                let text = format!("* no microphone, you can only listen and type: {e}");
                note(&tell, text);
                None
            }
        }
    };
    join(visit, voices.clone(), ready, wishes, tell.clone()).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_internet_invite_has_the_home_address_too() {
        let own = [1, 2, 3, 4].map(|n| SocketAddr::from(([192, 168, 0, n], 7000)));
        let public = "203.0.113.5:7000".parse().unwrap();
        let News::Invite { invite, anywhere } = invite_for_all(&own, public, &[9; 32]) else {
            panic!("no invite");
        };
        let invite = Invite::from_text(&invite).unwrap();
        assert!(anywhere);
        assert_eq!(invite.addrs, [own[0], own[1], own[2], public]);
    }

    #[tokio::test]
    async fn codes_go_to_the_door_and_everything_else_to_the_room() {
        let (typed, wishes) = mpsc::channel(8);
        let (knocks, mut knocked) = mpsc::channel(8);
        let (said, mut notes) = mpsc::unbounded_channel();
        let tell: Tell = Arc::new(move |news| drop(said.send(news.to_string())));
        let mut rest = take_codes(wishes, knocks, tell);
        let at: SocketAddr = "93.184.7.1:7001".parse().unwrap();
        let code = invite::code(at);

        // As the window sends it, and as it is typed in a terminal.
        for wish in [Wish::LetIn(code.clone()), Wish::Say(code.clone())] {
            typed.send(wish).await.unwrap();
            assert_eq!(knocked.recv().await, Some(at));
            assert!(notes.recv().await.unwrap().contains("letting them in"));
        }
        // Nobody can have the room send to somebody in our own network.
        for wrong in ["192.168.1.1:80", "127.0.0.1:7000"] {
            let wish = Wish::LetIn(invite::code(wrong.parse().unwrap()));
            typed.send(wish).await.unwrap();
            assert!(notes.recv().await.unwrap().contains("not a whole code"));
        }
        // Talking about a code is talking.
        for wish in [Wish::Say(format!("is it {code}?")), Wish::Mute] {
            typed.send(wish.clone()).await.unwrap();
            assert_eq!(rest.recv().await, Some(wish));
        }
        drop(knocked);
        typed.send(Wish::LetIn(code)).await.unwrap();
        assert!(notes.recv().await.unwrap().contains("not needed"));
        drop(typed);
        assert_eq!(
            rest.recv().await,
            None,
            "the room ends when the typing does"
        );
    }

    #[test]
    fn a_failure_says_what_to_do() {
        let carrier = why_not(&Error::NotPublic([100, 64, 0, 1].into()), 7000);
        assert!(carrier.contains("provider") && carrier.contains("100.64.0.1"));
        assert!(why_not(&Error::NoRouter, 7000).contains("Turn on UPnP"));
        assert!(why_not(&Error::Conflict, 7000).contains("UDP 7000"));
    }
}
