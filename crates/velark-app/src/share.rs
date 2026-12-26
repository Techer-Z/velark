//! The card for playing a LAN game, or sharing any program, over velark-share. The network
//! runs on a runtime of its own, the window only reads what it says and sends wishes.
use crate::{
    app::{AMBER, GREEN, QUIET, RED, main_button},
    engine::Wake,
};
use eframe::egui::{Button, RichText, TextEdit, Ui};
use std::{
    io,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};
use tokio::{
    runtime::Runtime,
    sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel},
    task::JoinHandle,
    time::{interval, timeout},
};
use velark_share::{Event, Guest, Host, HostConfig, Invite, JoinConfig, MAX_PORTS, PRESETS, Store};

/// How often the round trips are looked up.
const LOOK: Duration = Duration::from_millis(500);
/// How long closing the window may wait for goodbyes and the port on the router.
const PATIENCE: Duration = Duration::from_secs(6);
const HOUR: Duration = Duration::from_secs(3600);
const ONLY: &str = "Friends can reach only the ports you name here, nothing else on your computer.";

#[derive(Clone, Default, PartialEq)]
struct Friend {
    name: String,
    invite: String,
    /// Round trip and loss out of a million, while they are connected.
    path: Option<(Duration, u32)>,
}

#[derive(Clone, Default, PartialEq)]
struct HostView {
    running: bool,
    friends: Vec<Friend>,
    /// Something to know, such as that old invites no longer work.
    note: Option<String>,
    /// What the router said.
    router: Option<String>,
    /// Why it is over.
    failed: Option<String>,
}

#[derive(Clone, Default, PartialEq)]
enum State {
    #[default]
    Connecting,
    Connected,
    Lost,
    Removed,
    Failed(String),
}

#[derive(Clone, Default, PartialEq)]
struct GuestView {
    state: State,
    /// Where the game connects to.
    addresses: Vec<(&'static str, SocketAddr)>,
    round_trip: Option<Duration>,
    note: Option<String>,
}

/// What a running side shows, always the latest.
struct Board<T> {
    view: Mutex<T>,
    wake: Wake,
}
impl<T: Clone + PartialEq> Board<T> {
    fn read(&self) -> MutexGuard<'_, T> {
        self.view.lock().unwrap_or_else(PoisonError::into_inner)
    }
    /// Change it, and draw the window again if that made a difference.
    fn change(&self, change: impl FnOnce(&mut T)) {
        let mut view = self.read();
        let before = view.clone();
        change(&mut view);
        let news = *view != before;
        drop(view);
        if news {
            (self.wake)();
        }
    }
}

enum Wish {
    Invite(String),
    Remove(String),
}

/// One side at work. Dropping `wishes` ends it.
struct Running<T> {
    wishes: UnboundedSender<Wish>,
    board: Arc<Board<T>>,
    task: JoinHandle<()>,
}

pub struct Sharing {
    folder: PathBuf,
    wake: Wake,
    /// Made when first needed. Most people never open this card.
    runtime: Option<Runtime>,
    /// Where friends reach the share. Tests stay on loopback.
    pub listen: IpAddr,
    ports: String,
    tcp: bool,
    udp: bool,
    internet: bool,
    friend: String,
    host: Option<Running<HostView>>,
    pasted: String,
    guest: Option<Running<GuestView>>,
    /// How far the card around this is unfolded, from 0 to 1, as the window last saw it.
    pub unfolded: f32,
    /// What was copied last, to say so.
    copied: Option<(String, Instant)>,
    /// Goodbyes of what was stopped, to wait for before the program ends.
    ending: Vec<JoinHandle<()>>,
}

impl Sharing {
    pub fn new(folder: PathBuf, wake: Wake) -> Self {
        Self {
            folder,
            wake,
            runtime: None,
            listen: Ipv4Addr::UNSPECIFIED.into(),
            ports: String::new(),
            tcp: true,
            udp: false,
            internet: false,
            friend: String::new(),
            host: None,
            pasted: String::new(),
            guest: None,
            unfolded: 0.0,
            copied: None,
            ending: Vec::new(),
        }
    }

    pub fn show(&mut self, ui: &mut Ui) {
        ui.label(RichText::new("Share a game or program").strong());
        ui.label(RichText::new(ONLY).color(QUIET));
        if self.host.is_some() {
            self.hosting(ui);
        } else {
            self.host_form(ui);
        }
        ui.separator();
        ui.label(RichText::new("Join a friend's game").strong());
        if self.guest.is_some() {
            self.joined(ui);
        } else {
            self.join_form(ui);
        }
    }

    fn host_form(&mut self, ui: &mut Ui) {
        ui.horizontal_wrapped(|ui| {
            for preset in &PRESETS {
                if ui.button(preset.name).clicked() {
                    let ports = preset.tcp.iter().chain(preset.udp);
                    let ports: Vec<_> = ports.map(u16::to_string).collect();
                    self.ports = ports.join(", ");
                    self.tcp = !preset.tcp.is_empty();
                    self.udp = !preset.udp.is_empty();
                }
            }
        });
        ui.horizontal(|ui| {
            let label = ui.label("Ports");
            let edit = TextEdit::singleline(&mut self.ports).hint_text("such as 25565");
            ui.add(edit.desired_width(160.0)).labelled_by(label.id);
            ui.checkbox(&mut self.tcp, "TCP");
            ui.checkbox(&mut self.udp, "UDP");
        });
        ui.checkbox(
            &mut self.internet,
            "Friends outside my home can join this game",
        )
        .on_hover_text("Asks your router to forward a port, until you stop sharing.");
        let ports = ports(&self.ports);
        if let Err(why) = &ports
            && !self.ports.trim().is_empty()
        {
            ui.colored_label(AMBER, *why);
        }
        let ready = ports.is_ok() && (self.tcp || self.udp);
        if main_button(ui, ready, "Start sharing")
            && let Ok(ports) = ports
        {
            self.share(&ports);
        }
    }

    fn share(&mut self, ports: &[u16]) {
        let local = ports
            .iter()
            .map(|&p| SocketAddr::from((Ipv4Addr::LOCALHOST, p)));
        let tcp = if self.tcp {
            local.clone().collect()
        } else {
            Vec::new()
        };
        let udp = if self.udp {
            local.collect()
        } else {
            Vec::new()
        };
        let ask = Ask {
            folder: self.folder.clone(),
            listen: self.listen,
            tcp,
            udp,
            internet: self.internet,
        };
        self.host = self.start(HostView::default(), |wishes, board| async move {
            if let Err(e) = hosting(ask, wishes, &board).await {
                board.change(|v| v.failed = Some(e.to_string()));
            }
            board.change(|v| v.running = false);
        });
    }

    /// Run one side on the runtime.
    fn start<T: Clone + PartialEq + Send + 'static, F>(
        &mut self,
        view: T,
        side: impl FnOnce(UnboundedReceiver<Wish>, Arc<Board<T>>) -> F,
    ) -> Option<Running<T>>
    where
        F: Future<Output = ()> + Send + 'static,
    {
        if self.runtime.is_none() {
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build();
            self.runtime = runtime.ok();
        }
        let board = Arc::new(Board {
            view: Mutex::new(view),
            wake: self.wake.clone(),
        });
        let (wishes, inbox) = unbounded_channel();
        let task = self.runtime.as_ref()?.spawn(side(inbox, board.clone()));
        Some(Running {
            wishes,
            board,
            task,
        })
    }

    fn hosting(&mut self, ui: &mut Ui) {
        let Some(host) = &self.host else { return };
        let view = host.board.read().clone();
        let mut stop = false;
        if let Some(failed) = &view.failed {
            ui.colored_label(RED, format!("Sharing did not work: {failed}"));
            stop = ui.button("Try again").clicked();
        } else if !view.running {
            ui.spinner();
        } else {
            ui.colored_label(GREEN, "Sharing. Send each friend their own invite.");
            for text in [&view.note, &view.router].into_iter().flatten() {
                ui.colored_label(AMBER, text);
            }
            for friend in &view.friends {
                ui.horizontal_wrapped(|ui| {
                    let state = match friend.path {
                        Some((round_trip, loss)) => format!(
                            "{}: connected, {} ms, {:.1} % lost",
                            friend.name,
                            round_trip.as_millis(),
                            f64::from(loss) / 10_000.0
                        ),
                        None => format!("{}: not connected", friend.name),
                    };
                    ui.label(state);
                    let copy = format!("Copy invite for {}", friend.name);
                    if ui.button(copy).clicked() {
                        ui.ctx().copy_text(friend.invite.clone());
                        self.copied = Some((friend.name.clone(), Instant::now()));
                    }
                    if ui.button(format!("Remove {}", friend.name)).clicked() {
                        let _ = host.wishes.send(Wish::Remove(friend.name.clone()));
                    }
                });
            }
            if let Some((name, at)) = &self.copied
                && at.elapsed() < Duration::from_secs(2)
            {
                ui.label(RichText::new(format!("Copied the invite for {name}.")).color(QUIET));
                ui.ctx().request_repaint_after(Duration::from_millis(500));
            }
            ui.horizontal(|ui| {
                let label = ui.label("Friend's name");
                let edit = TextEdit::singleline(&mut self.friend).desired_width(140.0);
                ui.add(edit).labelled_by(label.id);
                let name = self.friend.trim();
                let good = velark_share::store::good_name(name);
                let button = ui.add_enabled(good, Button::new("Make invite"));
                if button.clicked() {
                    let _ = host.wishes.send(Wish::Invite(name.into()));
                    self.friend.clear();
                }
            });
            stop = ui.button("Stop sharing").clicked();
        }
        if stop && let Some(host) = self.host.take() {
            self.ending.push(host.task);
        }
    }

    fn join_form(&mut self, ui: &mut Ui) {
        let label = ui.label("Invite from your friend");
        let edit = TextEdit::singleline(&mut self.pasted).desired_width(f32::INFINITY);
        ui.add(edit).labelled_by(label.id);
        let ready = !self.pasted.trim().is_empty();
        if main_button(ui, ready, "Connect") {
            let invite = Invite::from_text(&self.pasted);
            self.guest = self.start(GuestView::default(), |wishes, board| async move {
                let left = match invite {
                    Ok(invite) => guest(invite, wishes, &board).await,
                    Err(e) => Err(io::Error::other(e)),
                };
                if let Err(e) = left {
                    board.change(|v| v.state = State::Failed(e.to_string()));
                }
            });
        }
    }

    fn joined(&mut self, ui: &mut Ui) {
        let Some(guest) = &self.guest else { return };
        let view = guest.board.read().clone();
        let connected = view.state == State::Connected;
        match &view.state {
            State::Connecting => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Connecting...");
                });
            }
            State::Connected => {
                let ms = view
                    .round_trip
                    .map(|t| format!(", {} ms away", t.as_millis()));
                let text = format!("Connected{}.", ms.unwrap_or_default());
                ui.colored_label(GREEN, text);
                ui.label("In the game, choose Direct Connect and type this address:");
            }
            State::Lost => {
                ui.colored_label(AMBER, "Lost your friend's computer. Trying again...");
            }
            State::Removed => {
                ui.colored_label(RED, "Your friend removed you. Ask for a new invite.");
            }
            State::Failed(why) => {
                ui.colored_label(RED, format!("Could not connect: {why}"));
            }
        }
        if connected || view.state == State::Lost {
            for (kind, at) in &view.addresses {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(at.to_string()).strong());
                    ui.label(RichText::new(*kind).color(QUIET));
                    if ui.button(format!("Copy {kind} address {at}")).clicked() {
                        ui.ctx().copy_text(at.to_string());
                    }
                });
            }
            if let Some(note) = &view.note {
                ui.colored_label(AMBER, note);
            }
        }
        let over = matches!(view.state, State::Removed | State::Failed(_));
        let button = if over { "Close" } else { "Disconnect" };
        if ui.button(button).clicked()
            && let Some(guest) = self.guest.take()
        {
            self.ending.push(guest.task);
        }
    }
}

impl Drop for Sharing {
    fn drop(&mut self) {
        // Ending the wishes makes both sides say goodbye.
        let host = self.host.take().map(|h| h.task);
        let guest = self.guest.take().map(|g| g.task);
        let ending = std::mem::take(&mut self.ending);
        if let Some(runtime) = &self.runtime {
            let all = ending.into_iter().chain(host).chain(guest);
            runtime.block_on(async {
                let _ = timeout(PATIENCE, async {
                    for task in all {
                        let _ = task.await;
                    }
                })
                .await;
            });
        }
    }
}

/// Up to `MAX_PORTS` numbers, apart by commas or spaces.
fn ports(text: &str) -> Result<Vec<u16>, &'static str> {
    let words = text.split(|c: char| c == ',' || c.is_whitespace());
    let mut all = Vec::new();
    for word in words.filter(|w| !w.is_empty()) {
        match word.parse() {
            Ok(port) if port != 0 && !all.contains(&port) => all.push(port),
            _ => return Err("A port is a number from 1 to 65535, each named once."),
        }
    }
    match all.len() {
        0 => Err("Name the port of the game."),
        n if n > MAX_PORTS => Err("A share holds at most 4 ports."),
        _ => Ok(all),
    }
}

struct Ask {
    folder: PathBuf,
    listen: IpAddr,
    tcp: Vec<SocketAddr>,
    udp: Vec<SocketAddr>,
    internet: bool,
}

async fn hosting(
    ask: Ask,
    mut wishes: UnboundedReceiver<Wish>,
    board: &Board<HostView>,
) -> io::Result<()> {
    let store = Store::open(&ask.folder)?;
    let mut config = HostConfig::new(store.identity()?);
    (config.tcp, config.udp) = (ask.tcp, ask.udp);
    config.invites = store.guests()?.iter().map(|g| g.secret).collect();
    let kept = store.port();
    config.listen = (ask.listen, kept.unwrap_or(0)).into();
    let mut note = None;
    let mut host = match Host::start(config.clone()).await {
        Err(e) if e.kind() == io::ErrorKind::AddrInUse && kept.is_some() => {
            note = Some(
                "The usual port is taken, so invites from before do not work now. Send \
                 them again, or close the other program and start over."
                    .to_owned(),
            );
            config.listen.set_port(0);
            Host::start(config).await?
        }
        started => started?,
    };
    let port = host.local_addr().port();
    // Keep the usual port if it was only taken for now.
    if note.is_none() {
        store.set_port(port)?;
    }
    board.change(|v| {
        v.running = true;
        v.note = note;
        v.router = ask.internet.then(|| "Asking your router ...".into());
    });
    let mut opening = Box::pin(async {
        match ask.internet {
            true => velark_portmap::open(port, port, HOUR).await,
            false => std::future::pending().await,
        }
    });
    let mut mapping: Option<velark_portmap::Mapping> = None;
    let mut waiting = true;
    let mut look = interval(LOOK);
    loop {
        tokio::select! {
            wish = wishes.recv() => match wish {
                None => break,
                Some(Wish::Invite(name)) => match store.add(&name) {
                    Ok(friend) => host.allow(friend.secret).await?,
                    Err(e) => board.change(|v| v.note = Some(e.to_string())),
                },
                Some(Wish::Remove(name)) => {
                    if let Some(gone) = store.remove(&name)? {
                        host.revoke(gone.secret).await?;
                    }
                }
            },
            got = &mut opening, if waiting => {
                waiting = false;
                let said = match got {
                    Ok(got) => {
                        host.set_public(got.external());
                        mapping = Some(got);
                        "Your router lets friends in from outside.".into()
                    }
                    Err(e) => format!(
                        "Your router did not open a port ({e}). Only friends in your own \
                         network can join."
                    ),
                };
                board.change(|v| v.router = Some(said));
            }
            event = async { mapping.as_mut()?.next_event().await }, if mapping.is_some() => {
                use velark_portmap::Event as Router;
                if let Some(Router::Changed(at) | Router::Recovered(at)) = event {
                    host.set_public(at);
                    let said = "Your address changed. Send the invites again.";
                    board.change(|v| v.router = Some(said.into()));
                }
            }
            // What the list shows comes from the look below.
            event = host.next_event() => if event.is_none() {
                return Err(io::Error::other("it stopped unexpectedly"));
            },
            _ = look.tick() => {}
        }
        let stats = host.stats().await?;
        let friends = store.guests()?.into_iter().map(|g| {
            let key = g.key();
            let path = stats.paths.iter().find(|p| p.invite == key);
            Friend {
                invite: host.invite_for(g.secret).to_text(),
                name: g.name,
                // Whole milliseconds, so that the window is not drawn for nothing.
                path: path.map(|p| {
                    let ms = p.rtt.unwrap_or_default().as_millis() as u64;
                    (Duration::from_millis(ms), p.loss_ppm)
                }),
            }
        });
        board.change(|v| v.friends = friends.collect());
    }
    host.stop().await;
    if waiting && ask.internet {
        // Let it finish, so that what it makes can be removed.
        mapping = timeout(PATIENCE, opening).await.ok().and_then(Result::ok);
    }
    if let Some(mapping) = mapping {
        let _ = mapping.close().await;
    }
    Ok(())
}

async fn guest(
    invite: Invite,
    mut wishes: UnboundedReceiver<Wish>,
    board: &Board<GuestView>,
) -> io::Result<()> {
    let mut note = None;
    let joining = async {
        match Guest::join(invite.clone(), JoinConfig::default()).await {
            Err(e) if e.kind() == io::ErrorKind::AddrInUse => {
                note = Some(
                    "The game's usual port is in use on this computer, so the address \
                     has another one."
                        .to_owned(),
                );
                let any = JoinConfig {
                    tcp_port: Some(0),
                    udp_port: Some(0),
                    ..JoinConfig::default()
                };
                Guest::join(invite.clone(), any).await
            }
            joined => joined,
        }
    };
    let mut guest = tokio::select! {
        joined = joining => joined?,
        // Given up before it was through.
        _ = wishes.recv() => return Ok(()),
    };
    let addresses = guest.tcp_addrs().iter().map(|&a| ("TCP", a));
    let addresses = addresses.chain(guest.udp_addrs().iter().map(|&a| ("UDP", a)));
    let addresses: Vec<_> = addresses.collect();
    board.change(|v| {
        v.state = State::Connected;
        v.addresses = addresses;
        v.note = note;
    });
    let mut look = interval(LOOK);
    loop {
        tokio::select! {
            // There are no wishes for a guest but to leave.
            _ = wishes.recv() => break,
            event = guest.next_event() => match event {
                Some(Event::Connected { .. }) => board.change(|v| v.state = State::Connected),
                Some(Event::Disconnected) => board.change(|v| v.state = State::Lost),
                Some(Event::Removed) => {
                    board.change(|v| v.state = State::Removed);
                    return Ok(());
                }
                Some(_) => {}
                None => return Err(io::Error::other("it stopped unexpectedly")),
            },
            _ = look.tick() => {
                let stats = guest.stats().await?;
                let rtt = stats.paths.first().and_then(|p| p.rtt);
                let ms = rtt.map(|t| Duration::from_millis(t.as_millis() as u64));
                board.change(|v| v.round_trip = ms);
            }
        }
    }
    guest.leave().await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::tests::fresh_folder;
    use egui_kittest::{Harness, kittest::Queryable};
    use std::{
        io::{Read, Write},
        net::{TcpListener, TcpStream, UdpSocket},
        thread::{self, sleep},
    };

    type Panel = Harness<'static, Sharing>;

    /// A panel on loopback. The router is never asked.
    fn panel(folder: PathBuf) -> Panel {
        let mut sharing = Sharing::new(folder, Arc::new(|| {}));
        sharing.listen = Ipv4Addr::LOCALHOST.into();
        Harness::builder()
            .with_size([600.0, 900.0])
            .allow_missing_glyphs()
            .build_ui_state(|ui, sharing: &mut Sharing| sharing.show(ui), sharing)
    }
    /// Draw both until something shows in the first.
    fn wait(panels: &mut [&mut Panel], what: &str) {
        for _ in 0..1000 {
            for panel in &mut *panels {
                panel.step();
            }
            if panels[0].query_all_by_label_contains(what).next().is_some() {
                return;
            }
            sleep(Duration::from_millis(10));
        }
        panic!("no {what:?} in the panel");
    }
    fn click(panel: &mut Panel, what: &str) {
        panel.get_by_label(what).click();
        panel.run_steps(2);
    }

    /// One port that echoes, for both kinds.
    fn service() -> u16 {
        let (listener, socket) = loop {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            if let Ok(socket) = UdpSocket::bind(listener.local_addr().unwrap()) {
                break (listener, socket);
            }
        };
        let port = listener.local_addr().unwrap().port();
        thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                thread::spawn(move || {
                    let mut reader = stream.try_clone().unwrap();
                    let _ = io::copy(&mut reader, &mut stream);
                });
            }
        });
        thread::spawn(move || {
            let mut buffer = [0; 2048];
            loop {
                if let Ok((n, from)) = socket.recv_from(&mut buffer) {
                    let _ = socket.send_to(&buffer[..n], from);
                }
            }
        });
        port
    }

    fn invite(host: &Panel) -> String {
        let host = host.state().host.as_ref().unwrap();
        host.board.read().friends[0].invite.clone()
    }

    /// Bytes through the share and back, by the addresses that the panel shows.
    fn traffic(guest: &Panel) {
        let joined = guest.state().guest.as_ref().unwrap();
        let addresses = joined.board.read().addresses.clone();
        for (kind, at) in addresses {
            let mut back = [0; 4];
            if kind == "TCP" {
                let mut stream = TcpStream::connect(at).unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(20)))
                    .unwrap();
                stream.write_all(b"ping").unwrap();
                stream.read_exact(&mut back).unwrap();
            } else {
                let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
                socket
                    .set_read_timeout(Some(Duration::from_secs(20)))
                    .unwrap();
                socket.send_to(b"ping", at).unwrap();
                socket.recv(&mut back).unwrap();
            }
            assert_eq!(&back, b"ping", "{kind}");
        }
    }

    #[test]
    fn two_panels_share_a_port_and_one_removes_the_other() {
        let port = service();
        let folder = fresh_folder("share-host");
        let (mut host, mut guest) = (panel(folder.clone()), panel(fresh_folder("share-guest")));
        host.run_steps(2);
        host.state_mut().ports = port.to_string();
        host.state_mut().udp = true;
        host.run_steps(2);
        click(&mut host, "Start sharing");
        wait(&mut [&mut host], "Stop sharing");
        host.state_mut().friend = "ben".into();
        host.run_steps(2);
        click(&mut host, "Make invite");
        wait(&mut [&mut host], "ben: not connected");
        click(&mut host, "Copy invite for ben");
        wait(&mut [&mut host], "Copied the invite for ben");

        guest.state_mut().pasted = invite(&host);
        guest.run_steps(2);
        click(&mut guest, "Connect");
        wait(&mut [&mut guest, &mut host], "Direct Connect");
        // The service holds the usual port here, since both are on one computer.
        wait(&mut [&mut guest], "usual port is in use");
        traffic(&guest);
        wait(&mut [&mut host, &mut guest], "ben: connected");

        click(&mut host, "Remove ben");
        wait(&mut [&mut guest, &mut host], "removed you");
        click(&mut guest, "Close");
        wait(&mut [&mut guest], "Invite from your friend");
        click(&mut host, "Stop sharing");
        wait(&mut [&mut host], "Start sharing");
    }

    #[test]
    fn an_invite_outlives_the_window_and_one_can_disconnect() {
        let port = service();
        let folder = fresh_folder("share-again");
        let share = |host: &mut Panel| {
            host.state_mut().ports = port.to_string();
            host.run_steps(2);
            click(host, "Start sharing");
        };
        let mut host = panel(folder.clone());
        share(&mut host);
        wait(&mut [&mut host], "Stop sharing");
        host.state_mut().friend = "ann".into();
        host.run_steps(2);
        click(&mut host, "Make invite");
        wait(&mut [&mut host], "ann: not connected");
        let first = invite(&host);
        drop(host);

        let mut host = panel(folder);
        share(&mut host);
        wait(&mut [&mut host], "ann: not connected");
        assert_eq!(invite(&host), first);
        let mut guest = panel(fresh_folder("share-other"));
        guest.state_mut().pasted = first;
        guest.run_steps(2);
        click(&mut guest, "Connect");
        wait(&mut [&mut guest, &mut host], "Direct Connect");
        traffic(&guest);
        click(&mut guest, "Disconnect");
        wait(&mut [&mut guest], "Invite from your friend");
        wait(&mut [&mut host, &mut guest], "ann: not connected");

        guest.state_mut().pasted = "vshare-not-really".into();
        guest.run_steps(2);
        click(&mut guest, "Connect");
        wait(&mut [&mut guest], "not complete or was mistyped");
    }

    /// In a small window the card is below the edge, and follows when it opens.
    #[test]
    fn the_card_in_the_app_unfolds_into_view() {
        let mut engine = crate::engine::Engine::new(fresh_folder("share-card")).unwrap();
        engine.addr = "127.0.0.1:0".parse().unwrap();
        let mut window = Harness::builder()
            .with_size([860.0, 620.0])
            .allow_missing_glyphs()
            .build_eframe(|cc| crate::app::App::new(&cc.egui_ctx, engine));
        window.run_steps(2);
        let title = "Play a LAN game or share a program";
        window.get_by_label(title).scroll_to_me();
        window.run_steps(60);
        window.get_by_label(title).click();
        window.run_steps(60);
        let start = window.get_by_label("Start sharing").rect();
        assert!(start.max.y <= 620.0, "{start}");
    }

    #[test]
    fn ports_are_read_and_bounded() {
        assert_eq!(ports("2456, 2457"), Ok(vec![2456, 2457]));
        for bad in ["", "0", "x", "70000", "1 1", "1 2 3 4 5"] {
            assert!(ports(bad).is_err(), "{bad:?}");
        }
    }
}
